#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_link;
mod face_detect;
mod frame_proc;
mod identity;
mod logs;
mod network;
mod pairing;
mod pipeline;
mod settings;
mod state;
mod ui;
mod video_decoder;
mod web_server;
mod yuv;

use state::AppState;
use tracing::info;
use ui::DesktopStudioApp;

#[cfg(target_os = "windows")]
fn show_native_error(title: &str, message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    let wide_msg: Vec<u16> = OsStr::new(message).encode_wide().chain(std::iter::once(0)).collect();
    let wide_title: Vec<u16> = OsStr::new(title).encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            std::ptr::null_mut(),
            wide_msg.as_ptr(),
            wide_title.as_ptr(),
            0x00000010, // MB_ICONERROR
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn show_native_error(_title: &str, message: &str) {
    eprintln!("{}", message);
}

/// Options utilisées par l'installateur Windows. `None` : lancement normal.
#[cfg(target_os = "windows")]
fn run_installer_command() -> Option<Result<(), anyhow::Error>> {
    let result = match std::env::args().nth(1)?.as_str() {
        "--register-camera" => {
            let name = settings::Settings::default_path()
                .map(|path| settings::Settings::load(&path))
                .unwrap_or_default()
                .vcam_name;
            vcam_sink::windows::set_camera_name(&name)
        }
        "--unregister-camera" => vcam_sink::windows::unregister_virtual_camera(),
        _ => return None,
    };
    if let Err(e) = &result {
        tracing::error!("Caméra virtuelle : {}", e);
    }
    Some(result.map_err(Into::into))
}

/// Signale à l'installateur que l'app est ouverte, et évite deux instances sur les mêmes
/// ports. Windows libère ce verrou à la fin du processus. Même nom dans `opencam.iss`.
#[cfg(target_os = "windows")]
fn is_already_running() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    let name: Vec<u16> = "OpenCamStudio\0".encode_utf16().collect();
    unsafe {
        let handle =
            windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !handle.is_null() && GetLastError() == ERROR_ALREADY_EXISTS
    }
}

fn report_crash(title: &str, message: &str) {
    let mut text = message.to_string();
    if let Some(path) = logs::write_crash_report(settings::data_dir().as_deref(), message) {
        text += &format!("\n\nRapport enregistré ici :\n{}", path.display());
    }
    show_native_error(title, &text);
}

fn main() -> Result<(), anyhow::Error> {
    #[cfg(target_os = "windows")]
    {
        let installer_command = std::env::args().nth(1).is_some_and(|a| a.ends_with("register-camera"));
        // Before the log is opened: a second instance must not rotate the first one's.
        if !installer_command && is_already_running() {
            show_native_error("OpenCam Studio", "OpenCam est déjà ouvert.");
            return Ok(());
        }
    }

    // 0. Install crash hook so errors are never silently swallowed on Windows
    std::panic::set_hook(Box::new(|info| {
        report_crash(
            "OpenCam Studio - Erreur fatale",
            &format!("OpenCam Studio a rencontré une erreur inattendue :\n\n{}", info),
        );
    }));

    // 1. Initialize logging
    logs::init(settings::data_dir().as_deref());

    #[cfg(target_os = "windows")]
    if let Some(result) = run_installer_command() {
        return result;
    }

    info!("Starting OpenCam Studio...");

    let data_dir = settings::data_dir();
    let state = AppState {
        identity: std::sync::Arc::new(identity::Identity::load_or_create(data_dir.as_deref())?),
        ..AppState::default()
    };
    let settings_path = settings::Settings::default_path();
    if let Some(path) = &settings_path {
        *state.settings.lock().unwrap() = settings::Settings::load(path);
    }

    let _settings_keeper = settings::SettingsKeeper::start(state.clone(), settings_path);

    // 2. Discover available loopback devices
    #[cfg(target_os = "linux")]
    {
        let loopback_devs = vcam_sink::linux::scan_loopback_devices();
        info!("Found {} V4L2 video devices on host", loopback_devs.len());
        for dev in &loopback_devs {
            info!(
                "  -> {} [{}]: is_loopback={}, writable={}",
                dev.path, dev.card_label, dev.is_loopback, dev.is_available
            );
        }
        *state.available_vcam_devices.lock().unwrap() = loopback_devs;
    }

    #[cfg(target_os = "windows")]
    {
        let vcam_name = state.settings.lock().unwrap().vcam_name.clone();
        if let Err(e) = vcam_sink::windows::set_camera_name(&vcam_name) {
            tracing::warn!("Impossible d'enregistrer la caméra virtuelle Windows : {}", e);
        }
        *state.available_vcam_devices.lock().unwrap() = vec![vcam_sink::LoopbackDeviceInfo {
            path: "OpenCam Virtual Camera".to_string(),
            card_label: "OpenCam Virtual Camera".to_string(),
            driver: "DirectShow".to_string(),
            bus_info: "Local\\OpenCamVirtualCameraFrame".to_string(),
            is_loopback: true,
            is_available: true,
        }];
    }

    // 3. Start Tokio runtime for background network tasks
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| anyhow::anyhow!("Impossible d'initialiser le runtime Tokio : {:?}", e))?;

    let _guard = rt.enter();

    // 4. Annonce sur le réseau local
    let _mdns = network::start_mdns_broadcaster(&state)
        .inspect_err(|e| tracing::warn!("Annonce sur le réseau impossible : {e}"));

    // Le choix du décodeur prend un instant : fait d'avance, la première image n'attend pas
    std::thread::spawn(video_decoder::best_backend);

    // 5. Serveur chiffré : page web et app Android
    let web_state = state.clone();
    let web_port = state.server_web_port;
    rt.spawn(async move {
        web_server::start_web_server(web_state, web_port).await;
    });

    // 6. Launch egui Studio UI on the genuine OS main thread (using OpenGL/glow)
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([960.0, 600.0])
            .with_title("OpenCam Studio")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
                    .expect("icône intégrée valide"),
            ),
        ..Default::default()
    };

    if let Err(e) = eframe::run_native(
        "OpenCam Studio",
        native_options,
        Box::new(|_cc| Ok(Box::new(DesktopStudioApp::new(state)))),
    ) {
        let msg = format!("Erreur lors du lancement de l'interface graphique :\n\n{:?}", e);
        report_crash("OpenCam Studio - Erreur d'affichage", &msg);
        return Err(anyhow::anyhow!("Eframe GUI error: {:?}", e));
    }

    Ok(())
}
