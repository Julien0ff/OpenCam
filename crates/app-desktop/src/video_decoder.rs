//! Décodage H.264 par ffmpeg, dans un processus à part.
//!
//! La puce graphique est utilisée si elle sait le faire. Un plantage du décodeur
//! n'emporte pas l'app, et la même façon de faire vaut pour Linux et Windows.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const PROBE: &[u8] = include_bytes!("../assets/probe.h264");
const PROBE_SIZE: (usize, usize) = (320, 240);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Puce graphique, avec le nom de l'accélération ffmpeg.
    Hardware(&'static str),
    Software,
}

#[cfg(target_os = "windows")]
const ACCELERATIONS: &[&str] = &["d3d11va", "dxva2"];
#[cfg(not(target_os = "windows"))]
const ACCELERATIONS: &[&str] = &["vaapi", "cuda"];

/// ffmpeg livré avec l'app, sinon celui du système.
fn ffmpeg() -> PathBuf {
    let bundled = if cfg!(target_os = "windows") { "opencam-ffmpeg.exe" } else { "opencam-ffmpeg" };
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(bundled)))
        .filter(|path| path.exists())
        .unwrap_or_else(|| "ffmpeg".into())
}

fn command(backend: Backend) -> Command {
    let mut cmd = Command::new(ffmpeg());
    cmd.args(["-v", "error", "-nostdin", "-nostats"]);
    cmd.args(["-flags", "low_delay", "-probesize", "32", "-analyzeduration", "0"]);
    match backend {
        // Un seul fil : ffmpeg retiendrait une image par fil supplémentaire.
        Backend::Hardware(name) => {
            let surface = if name == "d3d11va" { "d3d11" } else if name == "dxva2" { "dxva2_vld" } else { name };
            cmd.args(["-threads", "1", "-hwaccel", name, "-hwaccel_output_format", surface]);
            cmd.args(["-f", "ivf", "-i", "pipe:0", "-vf", "hwdownload,format=nv12"]);
        }
        Backend::Software => {
            cmd.args(["-threads", "3", "-f", "ivf", "-i", "pipe:0", "-pix_fmt", "nv12"]);
        }
    }
    cmd.args(["-fps_mode", "passthrough", "-threads", "1", "-f", "rawvideo", "-flush_packets", "1", "pipe:1"]);
    #[cfg(target_os = "windows")]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

fn ivf_header(w: usize, h: usize) -> Vec<u8> {
    let mut out = b"DKIF\0\0\x20\0H264".to_vec();
    out.extend((w as u16).to_le_bytes());
    out.extend((h as u16).to_le_bytes());
    out.extend(30u32.to_le_bytes());
    out.extend(1u32.to_le_bytes());
    out.extend([0; 8]);
    out
}

/// Vérifie que ce mode décode vraiment une petite vidéo sur ce PC, sinon dit pourquoi.
fn check(backend: Backend) -> Result<(), String> {
    let mut child = command(backend)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let (w, h) = PROBE_SIZE;
    let mut input = ivf_header(w, h);
    input.extend((PROBE.len() as u32).to_le_bytes());
    input.extend(0u64.to_le_bytes());
    input.extend(PROBE);
    let mut stdin = child.stdin.take().expect("entrée demandée");
    let stdout = child.stdout.take().expect("sortie demandée");
    let stderr = child.stderr.take().expect("erreurs demandées");
    fn collect(mut from: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = from.read_to_end(&mut out);
            out
        })
    }
    let (picture, errors) = (collect(stdout), collect(stderr));
    let written = stdin.write_all(&input);
    drop(stdin);
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let received = picture.join().unwrap_or_default().len();
    if received >= w * h * 3 / 2 {
        return Ok(());
    }
    let errors = errors.join().unwrap_or_default();
    Err(format!(
        "{received} octets en {:.1?}, {status}, envoi {written:?} : {}",
        start.elapsed(),
        String::from_utf8_lossy(&errors).trim(),
    ))
}

/// Meilleur mode de ce PC, ou `None` si ffmpeg est absent. Cherché une seule fois.
pub fn best_backend() -> Option<Backend> {
    static BEST: OnceLock<Option<Backend>> = OnceLock::new();
    *BEST.get_or_init(|| {
        let found = ACCELERATIONS
            .iter()
            .map(|name| Backend::Hardware(name))
            .chain([Backend::Software])
            .find(|backend| match check(*backend) {
                Ok(()) => true,
                Err(reason) => {
                    tracing::info!("Décodage {backend:?} indisponible : {reason}");
                    false
                }
            });
        match found {
            Some(backend) => tracing::info!("Décodage vidéo : {backend:?}"),
            None => tracing::error!("Décodage vidéo impossible : ffmpeg est introuvable ou incomplet"),
        }
        found
    })
}

/// Un décodeur en marche pour une taille d'image donnée.
pub struct Decoder {
    child: Child,
    stdin: ChildStdin,
    index: u64,
}

impl Decoder {
    /// `on_frame` reçoit chaque image NV12 et rend un tampon à réutiliser.
    pub fn start(
        backend: Backend,
        w: usize,
        h: usize,
        mut on_frame: impl FnMut(Vec<u8>) -> Vec<u8> + Send + 'static,
    ) -> io::Result<Self> {
        let mut child = command(backend)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("entrée demandée");
        let mut stdout = child.stdout.take().expect("sortie demandée");
        let stderr = child.stderr.take().expect("erreurs demandées");
        #[cfg(target_os = "linux")]
        {
            // Tampons d'1 Mo au lieu de 64 Ko : moins d'allers-retours sur des images de 12 Mo.
            use std::os::fd::AsRawFd;
            for fd in [stdin.as_raw_fd(), stdout.as_raw_fd()] {
                unsafe { libc::fcntl(fd, libc::F_SETPIPE_SZ, 1 << 20) };
            }
        }
        std::thread::Builder::new().name("decoder-log".into()).spawn(move || {
            use io::BufRead;
            for line in io::BufReader::new(stderr).lines().map_while(Result::ok).take(50) {
                tracing::warn!("ffmpeg : {line}");
            }
        })?;
        std::thread::Builder::new().name("decoder-out".into()).spawn(move || {
            let size = w * h * 3 / 2;
            let mut buffer = Vec::new();
            loop {
                buffer.resize(size, 0);
                if stdout.read_exact(&mut buffer).is_err() {
                    break;
                }
                buffer = on_frame(buffer);
            }
        })?;
        stdin.write_all(&ivf_header(w, h))?;
        Ok(Self { child, stdin, index: 0 })
    }

    /// Envoie une image compressée. Bloque si le décodeur ne suit pas.
    pub fn push(&mut self, data: &[u8]) -> io::Result<()> {
        let mut header = [0u8; 12];
        header[..4].copy_from_slice(&(data.len() as u32).to_le_bytes());
        header[4..].copy_from_slice(&self.index.to_le_bytes());
        self.index += 1;
        self.stdin.write_all(&header)?;
        self.stdin.write_all(data)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    /// Découpe un flux Annex B en images (paramètres joints à l'image qui suit).
    pub(crate) fn split_pictures(stream: &[u8]) -> Vec<Vec<u8>> {
        let starts: Vec<usize> = (0..stream.len().saturating_sub(3))
            .filter(|&i| stream[i..].starts_with(&[0, 0, 1]))
            .collect();
        let (mut pictures, mut current) = (Vec::new(), Vec::new());
        for (i, &start) in starts.iter().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(stream.len());
            current.push(0);
            current.extend(&stream[start..end]);
            if matches!(stream[start + 3] & 31, 1 | 5) {
                pictures.push(std::mem::take(&mut current));
            }
        }
        pictures
    }

    pub(crate) fn probe_pictures() -> Vec<Vec<u8>> {
        split_pictures(PROBE)
    }

    #[test]
    fn every_picture_comes_out_without_waiting_for_the_next_one() {
        let Some(best) = best_backend() else { 
            let reasons: Vec<_> = ACCELERATIONS.iter().map(|n| Backend::Hardware(n)).chain([Backend::Software]).map(check).collect();
            panic!("ffmpeg est nécessaire à ce test : {reasons:#?}")
         };
        for backend in [best, Backend::Software] {
            let (tx, rx) = channel();
            let mut decoder = Decoder::start(backend, 320, 240, move |frame| {
                let _ = tx.send(frame.len());
                frame
            })
            .unwrap();
            let pictures = probe_pictures();
            assert_eq!(pictures.len(), 4);
            for picture in &pictures {
                decoder.push(picture).unwrap();
            }
            // En logiciel, les trois fils peuvent garder deux images en cours.
            let expected = if backend == Backend::Software { 2 } else { 4 };
            for i in 0..expected {
                let size = rx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("{backend:?} image {i}"));
                assert_eq!(size, 320 * 240 * 3 / 2);
            }
        }
    }
}
