use crate::BackendKind;
use std::env;
use std::os::unix::process::CommandExt;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedBackend {
    Gtk,
    Qt,
}

/// Определяет, относится ли текущее окружение к DE/сессиям с приоритетом Qt
/// (KDE Plasma, LXQt, Trinity и т.д.).
pub fn env_prefers_qt() -> bool {
    if env::var_os("KDE_FULL_SESSION").is_some() || env::var_os("KDE_SESSION_VERSION").is_some() {
        return true;
    }

    for var in ["XDG_CURRENT_DESKTOP", "DESKTOP_SESSION", "XDG_SESSION_DESKTOP"] {
        if let Ok(val) = env::var(var) {
            let low = val.to_ascii_lowercase();
            if low.contains("kde")
                || low.contains("plasma")
                || low.contains("lxqt")
                || low.contains("razor")
                || low.contains("trinity")
                || low.contains("tde")
            {
                return true;
            }
        }
    }

    if let Ok(qpa) = env::var("QT_QPA_PLATFORM") {
        let low = qpa.to_ascii_lowercase();
        if low.starts_with("qt") || low == "wayland" {
            return true;
        }
    }

    false
}

pub fn resolve_backend(configured: BackendKind, override_kind: Option<BackendKind>) -> ResolvedBackend {
    let target = override_kind.unwrap_or(configured);
    match target {
        BackendKind::Gtk => ResolvedBackend::Gtk,
        BackendKind::Qt => ResolvedBackend::Qt,
        BackendKind::Auto => {
            if env_prefers_qt() {
                ResolvedBackend::Qt
            } else {
                ResolvedBackend::Gtk
            }
        }
    }
}

pub fn restart_process(args: &[String]) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let err = Command::new(&exe).args(args).exec();
    Err(err.to_string())
}
