//! Liaison avec l'app Android : association, commandes et vidéo H.264, sur `/app`.
//!
//! Le protocole est décrit dans `docs/superpowers/plans/2026-12-23-app-android.md`.

use crate::pairing;
use crate::state::{AppState, ConnectedCamera};
use crate::video_decoder::{best_backend, Backend, Decoder};
use crate::yuv::Nv12;
use axum::extract::ws::{Message, WebSocket};
use core_protocol::{
    CameraCapabilities, CameraFacing, CameraInfo, CodecType, ControlCommand, DeviceInfo, Orientation,
    Resolution, StreamStats,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc as async_mpsc;

/// Délai pendant lequel un téléphone qui revient reprend la diffusion en cours.
const RESUME_WITHIN: Duration = Duration::from_secs(120);
/// Le téléphone donne des nouvelles toutes les 2 s : au-delà, la liaison est morte.
const SILENCE_LIMIT: Duration = Duration::from_secs(8);
/// Images envoyées sans rien recevoir du décodeur avant de le juger en panne.
const SILENT_DECODER_LIMIT: u64 = 45;

static CONNECTIONS: AtomicU64 = AtomicU64::new(1);

#[derive(Deserialize)]
struct Hello {
    phone_id: String,
    name: String,
    #[serde(default)]
    os: String,
    #[serde(default)]
    cameras: Vec<PhoneCamera>,
    code: Option<String>,
    token: Option<String>,
}

#[derive(Deserialize)]
struct PhoneCamera {
    id: String,
    name: String,
    front: bool,
    torch: bool,
    width: u32,
    height: u32,
    fps: u32,
}

#[derive(Debug, Clone, Deserialize)]
struct StreamInfo {
    width: u32,
    height: u32,
    camera_id: String,
    #[serde(default)]
    bt709: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum FromPhone {
    Hello(Hello),
    Stream(StreamInfo),
    Status { battery: u8, torch: bool },
}

enum Work {
    Stream(StreamInfo),
    Picture { key: bool, rotation: Orientation, data: axum::body::Bytes },
}

enum Reply {
    Ack,
    Keyframe,
    DecoderFailed,
}

fn text(value: serde_json::Value) -> Message {
    Message::Text(value.to_string().into())
}

async fn refuse(mut socket: WebSocket, reason: &str) {
    tracing::info!("Téléphone refusé : {reason}");
    let _ = socket.send(text(json!({ "type": "denied", "reason": reason }))).await;
    let _ = socket.send(Message::Close(None)).await;
}

pub async fn handle_phone(mut socket: WebSocket, state: AppState) {
    let first = tokio::time::timeout(Duration::from_secs(10), socket.recv()).await;
    let Ok(Some(Ok(Message::Text(first)))) = first else { return };
    let Ok(FromPhone::Hello(hello)) = serde_json::from_str(&first) else { return };
    if hello.phone_id.is_empty() || hello.phone_id.len() > 64 {
        return;
    }
    let phone_id = hello.phone_id.clone();
    let name: String = hello.name.chars().take(60).collect();

    let new_token = match (&hello.code, &hello.token) {
        (Some(code), _) => match pairing::redeem(&state, code, &phone_id, &name) {
            Some(token) => Some(token),
            None => return refuse(socket, "code").await,
        },
        (None, Some(token)) if pairing::is_known(&state, &phone_id, token) => None,
        _ => return refuse(socket, "unknown").await,
    };

    let mut welcome = json!({ "type": "welcome", "pc_name": state.pc_name });
    if let Some(token) = new_token {
        welcome["token"] = token.into();
    }
    if socket.send(text(welcome)).await.is_err() {
        return;
    }
    let Ok(Some(backend)) = tokio::task::spawn_blocking(best_backend).await else {
        return refuse(socket, "decoder").await;
    };

    let client_id = format!("app_{}", CONNECTIONS.fetch_add(1, Ordering::Relaxed));
    let (command_tx, mut commands) = async_mpsc::channel(32);
    register(&state, &client_id, &phone_id, name.clone(), &hello, command_tx);
    tracing::info!("Téléphone connecté : {name}");

    let (work_tx, work) = mpsc::channel();
    let (reply_tx, mut replies) = async_mpsc::unbounded_channel();
    let decoded = Arc::new(AtomicU64::new(0));
    let worker = DecodeWorker {
        state: state.clone(),
        client_id: client_id.clone(),
        backend,
        replies: reply_tx,
        decoded: decoded.clone(),
    };
    std::thread::spawn(move || worker.run(work));

    let mut acked = 0u64;
    let mut last_heard = Instant::now();
    let mut meter = Meter::new(decoded);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        let outgoing = tokio::select! {
            Some(command) = commands.recv() => match command {
                ControlCommand::SelectCamera { camera_id } => Some(json!({ "type": "camera", "id": camera_id })),
                ControlCommand::SetTorch { enabled } => Some(json!({ "type": "torch", "on": enabled })),
                _ => None,
            },
            Some(reply) = replies.recv() => match reply {
                Reply::Ack => {
                    acked += 1;
                    Some(json!({ "type": "ack", "n": acked }))
                }
                Reply::Keyframe => Some(json!({ "type": "keyframe" })),
                Reply::DecoderFailed => {
                    let _ = socket.send(text(json!({ "type": "denied", "reason": "decoder" }))).await;
                    break;
                }
            },
            _ = tick.tick() => {
                // Téléphone oublié, ou remplacé par une connexion plus récente
                if !state.cameras.lock().unwrap().contains_key(&client_id) || last_heard.elapsed() > SILENCE_LIMIT {
                    break;
                }
                if !pairing::is_paired(&state, &phone_id) {
                    let _ = socket.send(text(json!({ "type": "denied", "reason": "unknown" }))).await;
                    break;
                }
                meter.publish(&state, &client_id);
                None
            }
            message = socket.recv() => { last_heard = Instant::now(); match message {
                Some(Ok(Message::Binary(data))) => {
                    meter.bytes += data.len();
                    if data.len() > 2 {
                        let rotation = [Orientation::Deg0, Orientation::Deg90, Orientation::Deg180, Orientation::Deg270]
                            [data[1] as usize & 3];
                        let _ = work_tx.send(Work::Picture { key: data[0] & 1 == 1, rotation, data: data.slice(2..) });
                    }
                    None
                }
                Some(Ok(Message::Text(message))) => {
                    match serde_json::from_str(&message) {
                        Ok(FromPhone::Stream(info)) => {
                            if let Some(cam) = state.cameras.lock().unwrap().get_mut(&client_id) {
                                cam.selected_camera_id = info.camera_id.clone();
                            }
                            let _ = work_tx.send(Work::Stream(info));
                        }
                        Ok(FromPhone::Status { battery, torch }) => {
                            meter.battery = battery;
                            if let Some(cam) = state.cameras.lock().unwrap().get_mut(&client_id) {
                                cam.torch_enabled = torch;
                            }
                        }
                        Ok(FromPhone::Hello(_)) => {}
                        Err(e) => tracing::debug!("Message ignoré : {e}"),
                    }
                    None
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => None,
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
            }},
        };
        if let Some(message) = outgoing {
            if socket.send(text(message)).await.is_err() {
                break;
            }
        }
    }

    tracing::info!("Téléphone déconnecté : {name}");
    let removed = state.cameras.lock().unwrap().remove(&client_id);
    if let Some(cam) = removed.filter(|cam| cam.vcam_enabled) {
        *state.interrupted.lock().unwrap() = Some((phone_id, cam.selected_vcam_device.clone(), Instant::now()));
    }
    let mut selected = state.selected_device_id.lock().unwrap();
    if selected.as_deref() == Some(client_id.as_str()) {
        *selected = state.cameras.lock().unwrap().keys().next().cloned();
    }
}

fn register(
    state: &AppState,
    client_id: &str,
    phone_id: &str,
    name: String,
    hello: &Hello,
    command_tx: async_mpsc::Sender<ControlCommand>,
) {
    let cameras = hello
        .cameras
        .iter()
        .map(|c| CameraInfo {
            id: c.id.clone(),
            name: c.name.clone(),
            facing: if c.front { CameraFacing::Front } else { CameraFacing::Back },
            resolutions: vec![Resolution { width: c.width, height: c.height, max_fps: c.fps }],
            zoom_range: (1.0, 8.0),
            has_torch: c.torch,
        })
        .collect();
    let info = DeviceInfo {
        device_id: client_id.to_string(),
        device_name: name.clone(),
        os: hello.os.chars().take(40).collect(),
        protocol_version: 2,
        battery_level: None,
        is_charging: None,
    };
    let capabilities = CameraCapabilities {
        cameras,
        supported_codecs: vec![CodecType::H264],
        supported_pixel_formats: vec![],
    };

    let settings = {
        let mut settings = state.settings.lock().unwrap();
        if let Some(phone) = settings.paired_phones.get_mut(phone_id) {
            phone.name = name;
        }
        settings.clone()
    };
    let key = format!("app:{phone_id}");
    let mut cam = ConnectedCamera::new(info, capabilities, command_tx);
    cam.restore_settings(key.clone(), &settings);

    let mut cams = state.cameras.lock().unwrap();
    // Le téléphone est revenu avant que l'ancienne liaison soit déclarée morte
    let previous = cams.iter().find(|(_, c)| c.settings_key.as_ref() == Some(&key)).map(|(id, _)| id.clone());
    let mut resume = previous
        .as_ref()
        .and_then(|id| cams.remove(id))
        .filter(|old| old.vcam_enabled)
        .map(|old| old.selected_vcam_device.clone());
    let interrupted = state.interrupted.lock().unwrap().take_if(|(id, _, _)| id == phone_id);
    if let Some((_, output, since)) = interrupted {
        if since.elapsed() < RESUME_WITHIN && !cams.values().any(|c| c.vcam_enabled) {
            resume = resume.or(Some(output));
        }
    }
    if let Some(output) = resume {
        cam.selected_vcam_device = output;
        // La sortie s'ouvre à la première image, à la bonne taille
        cam.vcam_sink = Some(vcam_sink::create_default_sink());
        cam.vcam_enabled = true;
    }
    cams.insert(client_id.to_string(), cam);
    drop(cams);

    let mut selected = state.selected_device_id.lock().unwrap();
    if selected.is_none() || *selected == previous {
        *selected = Some(client_id.to_string());
    }
}

/// Images par seconde et débit, publiés chaque seconde.
struct Meter {
    decoded: Arc<AtomicU64>,
    last_decoded: u64,
    bytes: usize,
    battery: u8,
    since: Instant,
}

impl Meter {
    fn new(decoded: Arc<AtomicU64>) -> Self {
        Self { decoded, last_decoded: 0, bytes: 0, battery: 0, since: Instant::now() }
    }

    fn publish(&mut self, state: &AppState, client_id: &str) {
        let seconds = self.since.elapsed().as_secs_f32();
        if seconds < 0.5 {
            return;
        }
        let decoded = self.decoded.load(Ordering::Relaxed);
        let fps = (decoded - self.last_decoded) as f32 / seconds;
        let kbps = self.bytes as f32 * 8.0 / 1000.0 / seconds;
        (self.last_decoded, self.bytes, self.since) = (decoded, 0, Instant::now());
        *state.total_bandwidth_kbps.lock().unwrap() = kbps;
        if let Some(cam) = state.cameras.lock().unwrap().get_mut(client_id) {
            cam.latest_stats = Some(StreamStats {
                fps,
                bitrate_kbps: kbps as u32,
                frames_sent: decoded,
                frames_dropped: 0,
                battery_pct: self.battery,
                temperature_c: 0.0,
                timestamp_ms: 0,
            });
        }
    }
}

struct DecodeWorker {
    state: AppState,
    client_id: String,
    backend: Backend,
    replies: async_mpsc::UnboundedSender<Reply>,
    decoded: Arc<AtomicU64>,
}

impl DecodeWorker {
    fn run(mut self, work: mpsc::Receiver<Work>) {
        let mut stream: Option<StreamInfo> = None;
        let mut decoder: Option<Decoder> = None;
        let rotation = Arc::new(AtomicU8::new(0));
        let (mut pushed, mut decoded_before, mut failures) = (0u64, 0u64, 0u32);

        while let Ok(item) = work.recv() {
            let (key, turn, data) = match item {
                Work::Stream(info) => {
                    tracing::info!("Vidéo {}×{}", info.width, info.height);
                    let valid = |side: u32| (64..=8192).contains(&side) && side % 2 == 0;
                    decoder = None;
                    stream = (valid(info.width) && valid(info.height)).then_some(info);
                    continue;
                }
                Work::Picture { key, rotation, data } => (key, rotation, data),
            };
            // Accusé dans tous les cas, sinon le téléphone croirait le réseau bloqué
            let ack = || self.replies.send(Reply::Ack);
            rotation.store((turn.as_degrees() / 90) as u8, Ordering::Relaxed);
            let Some(info) = &stream else {
                let _ = ack();
                continue;
            };
            if decoder.is_none() {
                if !key {
                    let _ = ack();
                    let _ = self.replies.send(Reply::Keyframe);
                    continue;
                }
                match self.start(info, rotation.clone()) {
                    Ok(started) => decoder = Some(started),
                    Err(e) => tracing::error!("Décodeur non démarré : {e}"),
                }
                pushed = 0;
                decoded_before = self.decoded.load(Ordering::Relaxed);
            }
            let sent = decoder.as_mut().is_some_and(|d| d.push(&data).is_ok());
            pushed += 1;
            let _ = ack();

            let silent = self.decoded.load(Ordering::Relaxed) == decoded_before;
            if !sent || (silent && pushed > SILENT_DECODER_LIMIT) {
                decoder = None;
                failures += 1;
                tracing::warn!("Le décodeur {:?} s'est arrêté", self.backend);
                self.backend = Backend::Software;
                if failures > 3 {
                    let _ = self.replies.send(Reply::DecoderFailed);
                    return;
                }
                let _ = self.replies.send(Reply::Keyframe);
            } else if !silent && pushed > 300 {
                failures = 0;
            }
        }
    }

    fn start(&self, info: &StreamInfo, rotation: Arc<AtomicU8>) -> std::io::Result<Decoder> {
        let (w, h, bt709) = (info.width as usize, info.height as usize, info.bt709);
        let latest = Arc::new(Latest::default());
        let closer = CloseOnDrop(latest.clone());
        let decoded = self.decoded.clone();

        let (state, client_id) = (self.state.clone(), self.client_id.clone());
        std::thread::Builder::new().name("framing".into()).spawn(move || {
            while let Some(data) = latest.take() {
                let turn = [Orientation::Deg0, Orientation::Deg90, Orientation::Deg180, Orientation::Deg270]
                    [rotation.load(Ordering::Relaxed) as usize & 3];
                let image = Nv12 { data, w, h, bt709 };
                crate::pipeline::ingest_nv12(&state, &client_id, &image, turn);
                latest.recycle(image.data);
            }
        })?;
        Decoder::start(self.backend, w, h, move |frame| {
            decoded.fetch_add(1, Ordering::Relaxed);
            closer.0.put(frame)
        })
    }
}

/// Dernière image décodée. Si le cadrage prend du retard, les images dépassées sont sautées.
#[derive(Default)]
struct Latest {
    inner: Mutex<LatestInner>,
    ready: Condvar,
}

#[derive(Default)]
struct LatestInner {
    frame: Option<Vec<u8>>,
    spare: Vec<Vec<u8>>,
    closed: bool,
}

impl Latest {
    /// Dépose une image et rend un tampon libre.
    fn put(&self, frame: Vec<u8>) -> Vec<u8> {
        let mut inner = self.inner.lock().unwrap();
        let skipped = inner.frame.replace(frame);
        self.ready.notify_one();
        skipped.or_else(|| inner.spare.pop()).unwrap_or_default()
    }

    fn take(&self) -> Option<Vec<u8>> {
        let mut inner = self.ready.wait_while(self.inner.lock().unwrap(), |i| i.frame.is_none() && !i.closed).unwrap();
        inner.frame.take()
    }

    fn recycle(&self, buffer: Vec<u8>) {
        self.inner.lock().unwrap().spare.push(buffer);
    }
}

struct CloseOnDrop(Arc<Latest>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.inner.lock().unwrap().closed = true;
        self.0.ready.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video_decoder::tests::probe_pictures;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::Value;
    use tokio_tungstenite::tungstenite::Message as Out;

    type Phone = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    async fn serve(state: &AppState) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/app", listener.local_addr().unwrap());
        let app = crate::web_server::router(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    async fn connect(url: &str, credential: (&str, &str)) -> (Phone, Value) {
        let (mut phone, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let mut hello = json!({
            "type": "hello", "phone_id": "tel", "name": "Pixel", "os": "Android 16",
            "cameras": [{ "id": "0", "name": "Arrière", "front": false, "torch": true, "width": 3840, "height": 2160, "fps": 30 }]
        });
        hello[credential.0] = credential.1.into();
        phone.send(Out::Text(hello.to_string().into())).await.unwrap();
        let answer = next(&mut phone).await.unwrap();
        (phone, answer)
    }

    async fn next(phone: &mut Phone) -> Option<Value> {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(15), phone.next()).await.expect("pas de réponse")?;
            match message.ok()? {
                Out::Text(t) => return Some(serde_json::from_str(&t).unwrap()),
                Out::Close(_) => return None,
                _ => {}
            }
        }
    }

    async fn send_video(phone: &mut Phone, rotation: u8) {
        let info = json!({ "type": "stream", "width": 320, "height": 240, "camera_id": "0", "bt709": true });
        phone.send(Out::Text(info.to_string().into())).await.unwrap();
        for (i, picture) in probe_pictures().into_iter().enumerate() {
            let mut data = vec![(i == 0) as u8, rotation];
            data.extend(picture);
            phone.send(Out::Binary(data.into())).await.unwrap();
        }
    }

    async fn wait_for(what: &str, condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(15), "{what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_pairs_streams_and_comes_back_with_its_token() {
        let state = AppState::default();
        let url = serve(&state).await;
        let code = state.pairing_code.lock().unwrap().clone();

        assert_eq!(connect(&url, ("code", "faux")).await.1["reason"], "code");
        assert_eq!(connect(&url, ("token", "faux")).await.1["reason"], "unknown");
        assert!(state.cameras.lock().unwrap().is_empty());

        let (mut phone, welcome) = connect(&url, ("code", &code)).await;
        assert_eq!(welcome["type"], "welcome");
        let token = welcome["token"].as_str().unwrap().to_string();
        send_video(&mut phone, 1).await;
        for n in 1..=4 {
            let ack = next(&mut phone).await.unwrap();
            assert_eq!((ack["type"].as_str(), ack["n"].as_u64()), (Some("ack"), Some(n)));
        }
        // L'image est redressée d'un quart de tour
        wait_for("aucune image", || {
            state.cameras.lock().unwrap().values().any(|c| (c.frame_width, c.frame_height) == (240, 320))
        })
        .await;

        // Commande du PC, puis retour avec le jeton pendant que l'ancienne liaison existe encore
        let first_id = state.selected_device_id.lock().unwrap().clone().unwrap();
        state.cameras.lock().unwrap()[&first_id].send_command(ControlCommand::SetTorch { enabled: true });
        assert_eq!(next(&mut phone).await.unwrap(), json!({ "type": "torch", "on": true }));
        let (mut back, welcome) = connect(&url, ("token", &token)).await;
        assert_eq!((welcome["type"].as_str(), welcome.get("token")), (Some("welcome"), None));
        wait_for("ancienne liaison gardée", || {
            let cams = state.cameras.lock().unwrap();
            cams.len() == 1 && !cams.contains_key(&first_id)
        })
        .await;

        // Oublié pendant la connexion : coupé, puis refusé
        state.settings.lock().unwrap().paired_phones.clear();
        assert_eq!(next(&mut back).await.unwrap()["reason"], "unknown");
        wait_for("caméra gardée", || state.cameras.lock().unwrap().is_empty()).await;
        assert_eq!(connect(&url, ("token", &token)).await.1["reason"], "unknown");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_picture_without_its_key_frame_asks_for_one() {
        let state = AppState::default();
        let url = serve(&state).await;
        let code = state.pairing_code.lock().unwrap().clone();
        let (mut phone, _) = connect(&url, ("code", &code)).await;
        let info = json!({ "type": "stream", "width": 320, "height": 240, "camera_id": "0" });
        phone.send(Out::Text(info.to_string().into())).await.unwrap();
        phone.send(Out::Binary(vec![0, 0, 0, 0, 0, 1, 0x41].into())).await.unwrap();
        assert_eq!(next(&mut phone).await.unwrap()["type"], "ack");
        assert_eq!(next(&mut phone).await.unwrap()["type"], "keyframe");
    }

    #[test]
    fn late_pictures_are_skipped() {
        let latest = Latest::default();
        assert!(latest.put(vec![1]).is_empty());
        assert_eq!(latest.put(vec![2]), vec![1]);
        assert_eq!(latest.take(), Some(vec![2]));
        latest.recycle(vec![2]);
        assert_eq!(latest.put(vec![3]), vec![2]);
    }

    /// Serveur sans fenêtre, pour essayer l'app avec un émulateur :
    /// `OPENCAM_TEST_DIR=/un/dossier cargo test --release -p app-desktop manual_server -- --ignored --nocapture`
    /// Le dossier reçoit `url.txt`, puis chaque seconde l'aperçu `preview.png`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "outil manuel"]
    async fn manual_server() {
        let dir = std::path::PathBuf::from(std::env::var("OPENCAM_TEST_DIR").unwrap());
        let _ = tracing_subscriber::fmt().try_init();
        let state = AppState {
            identity: Arc::new(crate::identity::Identity::load_or_create(Some(&dir)).unwrap()),
            ..AppState::default()
        };
        let settings = dir.join("settings.json");
        *state.settings.lock().unwrap() = crate::settings::Settings::load(&settings);
        // Adresse du PC vue depuis l'émulateur Android
        *state.server_ip.lock().unwrap() = "10.0.2.2".into();
        tokio::spawn(crate::web_server::start_web_server(state.clone(), state.server_web_port));
        loop {
            std::fs::write(dir.join("url.txt"), pairing::connection_url(&state)).unwrap();
            state.settings.lock().unwrap().save(&settings).unwrap();
            let shown = state.cameras.lock().unwrap().values().next().map(|c| {
                let s = c.latest_stats.as_ref().map(|s| (s.fps, s.bitrate_kbps, s.battery_pct)).unwrap_or_default();
                println!("{} {}x{} {s:?} torche={}", c.selected_camera_id, c.frame_width, c.frame_height, c.torch_enabled);
                (c.latest_rgba_frame.clone(), c.preview_size)
            });
            if let Some((Some(frame), (w, h))) = shown {
                image::save_buffer(dir.join("preview.png"), &frame, w, h, image::ColorType::Rgba8).unwrap();
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}
