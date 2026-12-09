use crate::BackendKind;
use std::env;
use std::os::unix::process::CommandExt;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedBackend {
    Gtk,
    Qt,
}

pub fn resolve_backend(configured: BackendKind, override_kind: Option<BackendKind>) -> ResolvedBackend {
    let target = override_kind.unwrap_or(configured);
    match target {
        BackendKind::Gtk => ResolvedBackend::Gtk,
        BackendKind::Qt => ResolvedBackend::Qt,
        BackendKind::Auto => {
            // Qt-бэкенд пока не реализован как док; GTK4 + gtk4-layer-shell —
            // нативный путь как для Wayland, так и для X11.
            ResolvedBackend::Gtk
        }
    }
}

pub fn restart_process(args: &[String]) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let err = Command::new(&exe).args(args).exec();
    Err(err.to_string())
}
