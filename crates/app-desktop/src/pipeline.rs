//! Chemin d'une image reçue : cadrage, aperçu, puis caméra virtuelle.

use crate::face_detect::FaceWorker;
use crate::frame_proc::{process_frame, View};
use crate::state::AppState;
use crate::yuv::{Framing, Nv12};
use core_protocol::{Orientation, PixelFormat};
use std::sync::Arc;
use std::time::Instant;
use vcam_sink::VcamConfig;

/// Aperçu à l'écran : au-delà, l'interface passerait son temps à copier des pixels.
const PREVIEW_MAX_SIDE: usize = 1280;

/// Fait avancer le suivi du visage et donne le cadrage de l'image à venir.
///
/// `rotation` vient du téléphone et s'ajoute au réglage. `detector_image` fournit l'image
/// brute au détecteur, seulement quand il en a besoin.
fn advance_framing(
    state: &AppState,
    device_id: &str,
    rotation: Orientation,
    detector_image: impl FnOnce() -> (Arc<Vec<u8>>, usize, usize),
) -> Option<Framing> {
    let (framing, wants_image) = {
        let mut cams = state.cameras.lock().unwrap();
        let cam = cams.get_mut(device_id)?;
        let orientation = combine(cam.orientation, rotation);

        let dt = cam.last_step_time.elapsed().as_secs_f32();
        cam.last_step_time = Instant::now();
        cam.head_tracker.config = cam.face_tracking.clone();
        if cam.tracked_orientation != orientation {
            cam.tracked_orientation = orientation;
            cam.head_tracker.reset();
        }

        let mut wants_image = false;
        if cam.face_tracking.enabled {
            if cam.face_worker.is_none() {
                match FaceWorker::spawn() {
                    Ok(worker) => cam.face_worker = Some(worker),
                    Err(e) => tracing::error!("Détection de visage indisponible : {e}"),
                }
            }
            if let Some(worker) = &mut cam.face_worker {
                if let Some(faces) = worker.take_result(orientation) {
                    cam.head_tracker.observe(&faces);
                }
                wants_image = worker.wants_frame();
            }
        } else {
            cam.face_worker = None;
        }

        let (cx, cy, zoom) = cam.head_tracker.step(dt);
        let view = View { cx, cy, zoom: (cam.zoom * zoom).clamp(1.0, 8.0) };
        cam.last_view = view;
        (Framing { orientation, mirror_h: cam.mirror_h, mirror_v: cam.mirror_v, view }, wants_image)
    };
    if wants_image {
        // Hors du verrou : préparer cette image prend quelques millisecondes.
        let (image, w, h) = detector_image();
        if let Some(worker) =
            state.cameras.lock().unwrap().get_mut(device_id).and_then(|cam| cam.face_worker.as_mut())
        {
            worker.submit(image, w, h, framing.orientation);
        }
    }
    Some(framing)
}

pub fn combine(a: Orientation, b: Orientation) -> Orientation {
    (0..b.as_degrees() / 90).fold(a, |o, _| o.next_clockwise())
}

/// Traite une image brute : suivi du visage, zoom, rotation et miroir, puis publication.
///
/// Le verrou des caméras n'est pas gardé pendant le calcul, sinon l'interface attendrait.
pub fn ingest_frame(state: &AppState, device_id: &str, rgba: Vec<u8>, w: u32, h: u32) {
    let (wu, hu) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < wu * hu * 4 {
        return;
    }
    let raw = Arc::new(rgba);
    let Some(f) = advance_framing(state, device_id, Orientation::Deg0, || (raw.clone(), wu, hu)) else {
        return;
    };
    let (out, out_w, out_h) =
        process_frame(&raw, wu, hu, f.orientation, f.mirror_h, f.mirror_v, f.view);
    let yuyv = is_on_air(state, device_id).then(|| {
        let mut yuyv = vec![0u8; out_w * out_h * 2];
        vcam_sink::converter::rgba_to_yuyv(&out, out_w, out_h, &mut yuyv);
        yuyv
    });
    let size = (out_w as u32, out_h as u32);
    publish(state, device_id, Arc::new(out), size, size, yuyv);
}

/// Même traitement pour une image du décodeur vidéo.
pub fn ingest_nv12(state: &AppState, device_id: &str, image: &Nv12, rotation: Orientation) {
    if !image.is_valid() {
        return;
    }
    let detector_image = || {
        let (rgba, w, h) = image.to_rgba(Framing::none(Orientation::Deg0), 640);
        (Arc::new(rgba), w, h)
    };
    let Some(framing) = advance_framing(state, device_id, rotation, detector_image) else { return };
    let yuyv = is_on_air(state, device_id).then(|| image.to_yuyv(framing));
    let (preview, pw, ph) = image.to_rgba(framing, PREVIEW_MAX_SIDE);
    let (w, h) = image.turned_size(framing.orientation);
    publish(state, device_id, Arc::new(preview), (pw as u32, ph as u32), (w as u32, h as u32), yuyv);
}

fn is_on_air(state: &AppState, device_id: &str) -> bool {
    state.cameras.lock().unwrap().get(device_id).is_some_and(|cam| cam.vcam_enabled)
}

/// Met à jour l'aperçu et alimente la caméra virtuelle.
fn publish(
    state: &AppState,
    device_id: &str,
    preview: Arc<Vec<u8>>,
    preview_size: (u32, u32),
    (w, h): (u32, u32),
    yuyv: Option<Vec<u8>>,
) {
    let mut cams = state.cameras.lock().unwrap();
    let Some(cam) = cams.get_mut(device_id) else { return };
    cam.frame_width = w;
    cam.frame_height = h;
    cam.preview_size = preview_size;
    cam.frame_count += 1;
    cam.last_frame_time = Instant::now();
    cam.latest_rgba_frame = Some(preview);

    if let (true, Some(yuyv), Some(sink)) = (cam.vcam_enabled, yuyv, cam.vcam_sink.as_mut()) {
        if sink.config().map(|c| (c.width, c.height)) != Some((w, h)) {
            if let Err(e) = sink.open(VcamConfig {
                device_path: cam.selected_vcam_device.clone(),
                width: w,
                height: h,
                fps: 30,
                format: PixelFormat::YUYV,
            }) {
                tracing::warn!("Caméra virtuelle : {e}");
            }
        }
        if sink.is_open() {
            if let Err(e) = sink.write_frame(&yuyv) {
                tracing::debug!("Image non transmise à la caméra virtuelle : {e}");
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::ConnectedCamera;
    use core_protocol::{CameraCapabilities, DeviceInfo};
    use std::time::Duration;

    pub(crate) fn state_with_camera() -> AppState {
        let state = AppState::default();
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let info = DeviceInfo {
            device_id: "a".into(),
            device_name: "Test".into(),
            os: String::new(),
            protocol_version: 1,
            battery_level: None,
            is_charging: None,
        };
        let caps = CameraCapabilities {
            cameras: vec![],
            supported_codecs: vec![],
            supported_pixel_formats: vec![],
        };
        state.cameras.lock().unwrap().insert("a".into(), ConnectedCamera::new(info, caps, tx));
        state
    }

    #[test]
    fn a_frame_updates_its_camera_with_the_chosen_rotation() {
        let state = state_with_camera();
        state.cameras.lock().unwrap().get_mut("a").unwrap().orientation = Orientation::Deg90;
        ingest_frame(&state, "a", vec![7; 64 * 32 * 4], 64, 32);
        let cams = state.cameras.lock().unwrap();
        let cam = &cams["a"];
        assert_eq!((cam.frame_width, cam.frame_height, cam.frame_count), (32, 64, 1));
        assert_eq!(cam.latest_rgba_frame.as_ref().unwrap().len(), 64 * 32 * 4);
    }

    #[test]
    fn a_decoded_frame_combines_both_rotations_and_shrinks_the_preview() {
        let state = state_with_camera();
        state.cameras.lock().unwrap().get_mut("a").unwrap().orientation = Orientation::Deg270;
        let image = Nv12 { data: vec![128; Nv12::size_for(2560, 1440)], w: 2560, h: 1440, bt709: true };
        ingest_nv12(&state, "a", &image, Orientation::Deg180);
        let cams = state.cameras.lock().unwrap();
        let cam = &cams["a"];
        assert_eq!((cam.frame_width, cam.frame_height), (1440, 2560));
        assert_eq!(cam.preview_size, (720, 1280));
        assert_eq!(cam.latest_rgba_frame.as_ref().unwrap().len(), 720 * 1280 * 4);
    }

    #[test]
    fn unknown_cameras_and_truncated_frames_are_ignored() {
        let state = state_with_camera();
        ingest_frame(&state, "b", vec![0; 64 * 32 * 4], 64, 32);
        ingest_frame(&state, "a", vec![0; 10], 64, 32);
        assert_eq!(state.cameras.lock().unwrap()["a"].frame_count, 0);
    }

    #[test]
    fn the_view_follows_a_real_face() {
        let state = state_with_camera();
        state.cameras.lock().unwrap().get_mut("a").unwrap().face_tracking.enabled = true;
        let img = image::load_from_memory(include_bytes!("../../../website/assets/poster.jpg"))
            .unwrap()
            .into_rgba8();
        let (w, h) = img.dimensions();
        let start = Instant::now();
        loop {
            ingest_frame(&state, "a", img.as_raw().clone(), w, h);
            let zoom = state.cameras.lock().unwrap()["a"].last_view.zoom;
            if zoom > 1.3 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "le cadrage n'a pas démarré");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
