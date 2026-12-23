//! Journal et rapport de plantage, écrits dans le dossier de données : sous Windows
//! l'app n'a pas de console, et son dossier d'installation n'est pas l'endroit où écrire.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing_subscriber::fmt::writer::MakeWriterExt;

const LOG_FILE: &str = "opencam.log";
const PREVIOUS_LOG_FILE: &str = "opencam-precedent.log";
const CRASH_FILE: &str = "opencam-crash.log";

/// Ouvre un journal neuf et garde celui du lancement précédent.
fn open_log(dir: &Path) -> std::io::Result<File> {
    fs::create_dir_all(dir)?;
    let path = dir.join(LOG_FILE);
    if path.exists() {
        fs::rename(&path, dir.join(PREVIOUS_LOG_FILE))?;
    }
    File::create(path)
}

pub fn init(dir: Option<&Path>) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,app_desktop=debug".into());
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    match dir.map(open_log) {
        Some(Ok(file)) => {
            builder.with_ansi(false).with_writer(std::io::stderr.and(Mutex::new(file))).init()
        }
        other => {
            builder.with_writer(std::io::stderr).init();
            if let Some(Err(e)) = other {
                tracing::warn!("Journal non enregistré : {}", e);
            }
        }
    }
}

/// Écrit le rapport de plantage et renvoie son chemin s'il a pu être enregistré.
pub fn write_crash_report(dir: Option<&Path>, message: &str) -> Option<PathBuf> {
    let dir = dir?;
    let path = dir.join(CRASH_FILE);
    fs::create_dir_all(dir).ok()?;
    fs::write(&path, message).ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn previous_log_is_kept_and_crash_report_goes_to_the_data_folder() {
        let dir = std::env::temp_dir().join(format!("opencam-logs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        for text in ["un", "deux", "trois"] {
            open_log(&dir).unwrap().write_all(text.as_bytes()).unwrap();
        }
        assert_eq!(fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "trois");
        assert_eq!(fs::read_to_string(dir.join(PREVIOUS_LOG_FILE)).unwrap(), "deux");

        let report = write_crash_report(Some(&dir), "boum").unwrap();
        assert_eq!(report, dir.join(CRASH_FILE));
        assert_eq!(fs::read_to_string(report).unwrap(), "boum");
        assert_eq!(write_crash_report(None, "boum"), None);

        fs::remove_dir_all(&dir).unwrap();
    }
}
