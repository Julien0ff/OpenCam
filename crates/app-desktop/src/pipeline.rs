//! Chemin d'une image reçue : cadrage, aperçu, puis caméra virtuelle.

use crate::face_detect::FaceWorker;
use crate::frame_proc::{process_frame, View};
use crate::state::AppState;
use core_protocol::PixelFormat;
use std::sync::Arc;
use std::time::Instant;
use vcam_sink::VcamConfig;

/// Traite une image brute : suivi du visage, zoom, rotation et miroir, puis publication.
///
/// Le verrou des caméras n'est pas gardé pendant le calcul, sinon l'interface attendrait.
pub fn ingest_frame(state: &AppState, device_id: &str, rgba: Vec<u8>, w: u32, h: u32) {
    if w == 0 || h == 0 || rgba.len() < w as usize * h as usize * 4 {
        return;
    }
    let raw = Arc::new(rgba);

    let (orientation, mirror_h, mirror_v, view) = {
        let mut cams = state.cameras.lock().unwrap();
        let Some(cam) = cams.get_mut(device_id) else { return };

        let dt = cam.last_step_time.elapsed().as_secs_f32();
        cam.last_step_time = Instant::now();
        cam.head_tracker.config = cam.face_tracking.clone();
        if cam.tracked_orientation != cam.orientation {
            cam.tracked_orientation = cam.orientation;
            cam.head_tracker.reset();
        }

        if cam.face_tracking.enabled {
            if cam.face_worker.is_none() {
                match FaceWorker::spawn() {
                    Ok(worker) => cam.face_worker = Some(worker),
                    Err(e) => tracing::error!("Détection de visage indisponible : {e}"),
                }
            }
            if let Some(worker) = &mut cam.face_worker {
                if let Some(faces) = worker.take_result(cam.orientation) {
                    cam.head_tracker.observe(&faces);
                }
                if worker.wants_frame() {
                    worker.submit(raw.clone(), w as usize, h as usize, cam.orientation);
                }
            }
        } else {
            cam.face_worker = None;
        }

        let (cx, cy, zoom) = cam.head_tracker.step(dt);
        let view = View { cx, cy, zoom: (cam.zoom * zoom).clamp(1.0, 8.0) };
        cam.last_view = view;
        (cam.orientation, cam.mirror_h, cam.mirror_v, view)
    };

    let (out, out_w, out_h) =
        process_frame(&raw, w as usize, h as usize, orientation, mirror_h, mirror_v, view);
    publish_frame(state, device_id, Arc::new(out), out_w as u32, out_h as u32);
}

/// Met à jour l'aperçu et alimente la caméra virtuelle avec une image déjà cadrée.
pub fn publish_frame(state: &AppState, device_id: &str, rgba: Arc<Vec<u8>>, w: u32, h: u32) {
    let (wu, hu) = (w as usize, h as usize);
    let on_air = match state.cameras.lock().unwrap().get(device_id) {
        Some(cam) => cam.vcam_enabled,
        None => return,
    };
    let yuyv = (on_air && rgba.len() >= wu * hu * 4).then(|| {
        let mut out = vec![0u8; wu * hu * 2];
        vcam_sink::converter::rgba_to_yuyv(&rgba, wu, hu, &mut out);
        out
    });

    let mut cams = state.cameras.lock().unwrap();
    let Some(cam) = cams.get_mut(device_id) else { return };
    cam.frame_width = w;
    cam.frame_height = h;
    cam.frame_count += 1;
    cam.last_frame_time = Instant::now();
    cam.latest_rgba_frame = Some(rgba);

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
    use core_protocol::{CameraCapabilities, DeviceInfo, Orientation};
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
