//! Réglages conservés d'un lancement à l'autre.

use crate::state::{AppState, ConnectedCamera};
use core_protocol::{FaceTrackingConfig, Orientation};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use vcam_sink::{clean_vcam_name, DEFAULT_VCAM_NAME};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub vcam_name: String,
    /// Périphérique de sortie, ou `None` pour celui par défaut.
    pub vcam_output: Option<String>,
    pub show_face_frame: bool,
    pub devices: BTreeMap<String, DeviceSettings>,
    /// Téléphones autorisés, par identifiant.
    pub paired_phones: BTreeMap<String, crate::pairing::PairedPhone>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            vcam_name: DEFAULT_VCAM_NAME.to_string(),
            vcam_output: None,
            show_face_frame: true,
            devices: BTreeMap::new(),
            paired_phones: BTreeMap::new(),
        }
    }
}

/// Réglages propres à un téléphone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    pub zoom: f32,
    pub mirror_h: bool,
    pub mirror_v: bool,
    pub orientation: Orientation,
    pub face_tracking: FaceTrackingConfig,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            mirror_h: false,
            mirror_v: false,
            orientation: Orientation::Deg0,
            face_tracking: FaceTrackingConfig::default(),
        }
    }
}

impl DeviceSettings {
    pub fn of(cam: &ConnectedCamera) -> Self {
        Self {
            zoom: cam.zoom,
            mirror_h: cam.mirror_h,
            mirror_v: cam.mirror_v,
            orientation: cam.orientation,
            face_tracking: cam.face_tracking.clone(),
        }
    }

    pub fn apply(&self, cam: &mut ConnectedCamera) {
        cam.zoom = self.zoom.clamp(1.0, 8.0);
        cam.mirror_h = self.mirror_h;
        cam.mirror_v = self.mirror_v;
        cam.orientation = self.orientation;
        cam.face_tracking = self.face_tracking.clone();
    }
}

/// Dossier des réglages, du journal et du rapport de plantage.
pub fn data_dir() -> Option<PathBuf> {
    let dir = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    Some(if cfg!(target_os = "windows") {
        dir("APPDATA")?.join("OpenCam")
    } else {
        dir("XDG_CONFIG_HOME").or_else(|| Some(dir("HOME")?.join(".config")))?.join("opencam")
    })
}

impl Settings {
    /// `%APPDATA%\OpenCam` sous Windows, `~/.config/opencam` ailleurs.
    pub fn default_path() -> Option<PathBuf> {
        Some(data_dir()?.join("settings.json"))
    }

    /// Un fichier absent ou illisible donne les réglages par défaut. Un fichier illisible
    /// est mis de côté, pour ne pas être écrasé à la prochaine sauvegarde.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    tracing::warn!("Réglages illisibles ({}) : {e}", path.display());
                }
                return Self::default();
            }
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(mut settings) => {
                settings.vcam_name = clean_vcam_name(&settings.vcam_name);
                settings
            }
            Err(e) => {
                tracing::warn!("Réglages corrompus ({}) : {e}", path.display());
                let _ = std::fs::rename(path, path.with_extension("json.invalide"));
                Self::default()
            }
        }
    }

    /// Écrit à côté puis remplace : une coupure ne laisse jamais un fichier à moitié écrit.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&temporary, path)
    }
}

/// Enregistre les réglages peu après leur dernière modification.
pub struct AutoSave {
    path: Option<PathBuf>,
    saved: Settings,
    pending: Option<(Settings, Instant)>,
}

impl AutoSave {
    const DELAY: Duration = Duration::from_millis(500);

    pub fn new(path: Option<PathBuf>, saved: Settings) -> Self {
        Self { path, saved, pending: None }
    }

    /// À appeler régulièrement avec les réglages courants.
    pub fn update(&mut self, current: &Settings) {
        match &self.pending {
            Some((waiting, since)) if waiting == current => {
                if since.elapsed() >= Self::DELAY {
                    self.flush();
                }
            }
            _ if self.saved == *current => self.pending = None,
            _ => self.pending = Some((current.clone(), Instant::now())),
        }
    }

    pub fn flush(&mut self) {
        let Some((settings, _)) = self.pending.take() else { return };
        if let Some(path) = &self.path {
            if let Err(e) = settings.save(path) {
                tracing::error!("Réglages non enregistrés ({}) : {e}", path.display());
            }
        }
        // Même en cas d'échec : inutile de réessayer deux fois par seconde.
        self.saved = settings;
    }
}

/// Réglages généraux et ceux des téléphones connectés.
fn collect(state: &AppState) -> Settings {
    let devices: Vec<_> = state
        .cameras
        .lock()
        .unwrap()
        .values()
        .filter_map(|cam| Some((cam.settings_key.clone()?, DeviceSettings::of(cam))))
        .collect();
    let mut settings = state.settings.lock().unwrap();
    for (key, current) in devices {
        // Un téléphone jamais réglé n'a rien à retenir.
        if settings.devices.contains_key(&key) || current != DeviceSettings::default() {
            settings.devices.insert(key, current);
        }
    }
    settings.clone()
}

/// Sauvegarde dans son propre fil : elle marche même fenêtre réduite ou écran éteint.
/// Libérer la valeur renvoyée enregistre les derniers changements.
pub struct SettingsKeeper {
    state: AppState,
    autosave: Arc<Mutex<AutoSave>>,
}

impl SettingsKeeper {
    pub fn start(state: AppState, path: Option<PathBuf>) -> Self {
        let saved = state.settings.lock().unwrap().clone();
        let autosave = Arc::new(Mutex::new(AutoSave::new(path, saved)));
        let (thread_state, weak) = (state.clone(), Arc::downgrade(&autosave));
        std::thread::spawn(move || loop {
            std::thread::sleep(AutoSave::DELAY / 2);
            let Some(autosave) = weak.upgrade() else { break };
            let current = collect(&thread_state);
            autosave.lock().unwrap().update(&current);
        });
        Self { state, autosave }
    }
}

impl Drop for SettingsKeeper {
    fn drop(&mut self) {
        let current = collect(&self.state);
        let mut autosave = self.autosave.lock().unwrap();
        autosave.update(&current);
        autosave.flush();
    }
}

impl Drop for AutoSave {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dossier temporaire propre à un test, supprimé à la fin.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("opencam-test-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self) -> PathBuf {
            self.0.join("sous-dossier").join("settings.json")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> Settings {
        let device = DeviceSettings { zoom: 2.5, mirror_h: true, ..Default::default() };
        Settings {
            vcam_name: "Caméra de Foxy".into(),
            vcam_output: Some("/dev/video11".into()),
            show_face_frame: false,
            devices: [("web:abc".to_string(), device)].into(),
            paired_phones: [(
                "tel".to_string(),
                crate::pairing::PairedPhone { name: "Pixel".into(), token_sha256: "abc".into() },
            )]
            .into(),
        }
    }

    #[test]
    fn settings_survive_a_restart() {
        let folder = Folder::new("restart");
        sample().save(&folder.file()).unwrap();
        sample().save(&folder.file()).unwrap(); // remplace un fichier existant
        assert_eq!(Settings::load(&folder.file()), sample());
    }

    #[test]
    fn a_missing_or_partial_file_uses_defaults() {
        let folder = Folder::new("missing");
        assert_eq!(Settings::load(&folder.file()), Settings::default());
        sample().save(&folder.file()).unwrap();
        std::fs::write(folder.file(), r#"{"vcam_name":"Salon"}"#).unwrap();
        let settings = Settings::load(&folder.file());
        assert_eq!(settings, Settings { vcam_name: "Salon".into(), ..Default::default() });
    }

    #[test]
    fn a_corrupt_file_is_set_aside() {
        let folder = Folder::new("corrupt");
        sample().save(&folder.file()).unwrap();
        std::fs::write(folder.file(), "{\"vcam_name\": \"Sal").unwrap();
        assert_eq!(Settings::load(&folder.file()), Settings::default());
        assert!(folder.file().with_extension("json.invalide").exists());
    }

    #[test]
    fn changes_are_saved_after_a_pause_or_on_exit() {
        let folder = Folder::new("autosave");
        let mut auto = AutoSave::new(Some(folder.file()), Settings::default());
        auto.update(&Settings::default());
        auto.update(&sample());
        assert!(!folder.file().exists());
        std::thread::sleep(AutoSave::DELAY + Duration::from_millis(50));
        auto.update(&sample());
        assert_eq!(Settings::load(&folder.file()), sample());

        let last = Settings { vcam_name: "Bureau".into(), ..sample() };
        auto.update(&last);
        drop(auto);
        assert_eq!(Settings::load(&folder.file()), last);
    }

    #[test]
    fn a_change_on_a_connected_phone_is_saved_without_the_interface() {
        let folder = Folder::new("keeper");
        let state = crate::pipeline::tests::state_with_camera();
        let keeper = SettingsKeeper::start(state.clone(), Some(folder.file()));
        {
            let mut cams = state.cameras.lock().unwrap();
            let cam = cams.get_mut("a").unwrap();
            cam.restore_settings("web:abc".into(), &Settings::default());
            cam.zoom = 3.0;
        }
        std::thread::sleep(AutoSave::DELAY * 3);
        assert_eq!(Settings::load(&folder.file()).devices["web:abc"].zoom, 3.0);

        state.cameras.lock().unwrap().get_mut("a").unwrap().zoom = 4.0;
        drop(keeper);
        assert_eq!(Settings::load(&folder.file()).devices["web:abc"].zoom, 4.0);
    }

    #[test]
    fn a_returning_phone_gets_its_settings_back() {
        let connect = || {
            let (tx, _rx) = tokio::sync::mpsc::channel(8);
            let info = core_protocol::DeviceInfo {
                device_id: "x".into(),
                device_name: "Test".into(),
                os: String::new(),
                protocol_version: 1,
                battery_level: None,
                is_charging: None,
            };
            let caps = core_protocol::CameraCapabilities {
                cameras: vec![],
                supported_codecs: vec![],
                supported_pixel_formats: vec![],
            };
            ConnectedCamera::new(info, caps, tx)
        };
        let mut known = connect();
        known.restore_settings("web:abc".into(), &sample());
        assert_eq!((known.zoom, known.mirror_h), (2.5, true));
        assert_eq!(known.selected_vcam_device, "/dev/video11");
        assert_eq!(DeviceSettings::of(&known), sample().devices["web:abc"]);

        let mut other = connect();
        other.restore_settings("web:def".into(), &sample());
        assert_eq!(DeviceSettings::of(&other), DeviceSettings::default());
    }
}
