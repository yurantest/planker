//! KDE KWin fullscreen integration.
//!
//! The JavaScript is embedded into the Planker binary. At runtime it is
//! written to XDG_RUNTIME_DIR, loaded through KWin's scripting D-Bus API and
//! removed again when Planker exits. Users do not install or enable anything.

use gtk4::gio;
use gtk4::gio::prelude::*;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

const SERVICE: &str = "org.planker.Dock";
const OBJECT_PATH: &str = "/org/planker/Dock";
const INTERFACE: &str = "org.planker.Dock";
const SCRIPT_NAME: &str = "org.planker.fullscreen";

const SCRIPT: &str = include_str!("kwin_fullscreen.js");
const INTROSPECTION: &str = r#"
<node>
  <interface name="org.planker.Dock">
    <method name="SetFullscreen">
      <arg name="active" type="b" direction="in"/>
    </method>
  </interface>
</node>
"#;

pub struct KWinFullscreenGuard {
    connection: gio::DBusConnection,
    registration: Option<gio::RegistrationId>,
    script_path: PathBuf,
    owns_name: bool,
}

impl KWinFullscreenGuard {
    pub fn start<F>(on_fullscreen_changed: F) -> Result<Self, String>
    where
        F: Fn(bool) + 'static,
    {
        let connection = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
            .map_err(|e| format!("session D-Bus unavailable: {e}"))?;

        let request = connection
            .call_sync(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "RequestName",
                Some(&(SERVICE, 4u32).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                3000,
                gio::Cancellable::NONE,
            )
            .map_err(|e| format!("cannot own Planker D-Bus name: {e}"))?;
        let request_result = request
            .get::<(u32,)>()
            .map(|v| v.0)
            .ok_or_else(|| "invalid RequestName reply".to_string())?;
        if request_result != 1 && request_result != 4 {
            return Err(format!("D-Bus name {SERVICE} is already in use"));
        }

        let node = gio::DBusNodeInfo::for_xml(INTROSPECTION)
            .map_err(|e| format!("invalid Planker D-Bus interface: {e}"))?;
        let interface = node
            .lookup_interface(INTERFACE)
            .ok_or_else(|| "Planker D-Bus interface not found".to_string())?;
        let callback = Rc::new(on_fullscreen_changed);
        let callback_for_dbus = callback.clone();
        let registration = connection
            .register_object(OBJECT_PATH, &interface)
            .method_call(move |_connection, _sender, _path, _interface, method, parameters, invocation| {
                if method == "SetFullscreen" {
                    if let Some((active,)) = parameters.get::<(bool,)>() {
                        callback_for_dbus(active);
                    }
                    invocation.return_value(None);
                }
            })
            .build()
            .map_err(|e| format!("cannot register Planker D-Bus object: {e}"))?;

        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let script_path = runtime_dir.join(format!("planker-kwin-fullscreen-{}.js", std::process::id()));
        fs::write(&script_path, SCRIPT)
            .map_err(|e| format!("cannot write embedded KWin helper: {e}"))?;

        // Remove a stale instance left by an interrupted previous run.
        let _ = connection.call_sync(
            Some("org.kde.KWin"),
            "/Scripting",
            "org.kde.kwin.Scripting",
            "unloadScript",
            Some(&(SCRIPT_NAME,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        );

        let load_reply = connection
            .call_sync(
                Some("org.kde.KWin"),
                "/Scripting",
                "org.kde.kwin.Scripting",
                "loadScript",
                Some(&(script_path.to_string_lossy().to_string(), SCRIPT_NAME).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                5000,
                gio::Cancellable::NONE,
            )
            .map_err(|e| format!("KWin rejected embedded fullscreen helper: {e}"))?;
        let script_id = load_reply
            .get::<(i32,)>()
            .map(|v| v.0)
            .or_else(|| load_reply.get::<(u32,)>().map(|v| v.0 as i32))
            .ok_or_else(|| "KWin returned an invalid script id".to_string())?;
        // KWin assigns script IDs starting at zero. The first successfully
        // loaded script in a fresh session therefore has ID 0; only a
        // negative value indicates failure (for example, -1 for a duplicate
        // plugin name).
        if script_id < 0 {
            return Err(format!("KWin could not load fullscreen helper (script id {script_id})"));
        }

        let script_object = format!("/Scripting/Script{script_id}");
        if let Err(first_error) = connection.call_sync(
            Some("org.kde.KWin"),
            &script_object,
            "org.kde.kwin.Script",
            "run",
            None,
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        ) {
            // Compatibility fallback for older KWin versions.
            connection
                .call_sync(
                    Some("org.kde.KWin"),
                    &format!("/{script_id}"),
                    "org.kde.kwin.Script",
                    "run",
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    5000,
                    gio::Cancellable::NONE,
                )
                .map_err(|e| format!("cannot start KWin fullscreen helper ({first_error}; fallback: {e})"))?;
        }

        Ok(Self {
            connection,
            registration: Some(registration),
            script_path,
            owns_name: true,
        })
    }
}

impl Drop for KWinFullscreenGuard {
    fn drop(&mut self) {
        let _ = self.connection.call_sync(
            Some("org.kde.KWin"),
            "/Scripting",
            "org.kde.kwin.Scripting",
            "unloadScript",
            Some(&(SCRIPT_NAME,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            1500,
            gio::Cancellable::NONE,
        );
        if let Some(registration) = self.registration.take() {
            let _ = self.connection.unregister_object(registration);
        }
        if self.owns_name {
            let _ = self.connection.call_sync(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "ReleaseName",
                Some(&(SERVICE,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                1500,
                gio::Cancellable::NONE,
            );
        }
        let _ = fs::remove_file(&self.script_path);
    }
}
