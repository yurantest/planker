use dock_core::DockPosition;
use gtk4::gdk;
use gtk4::prelude::*;

#[derive(Debug, Clone, Copy)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Default for MonitorRect {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum X11HideState {
    Visible,
    Hidden,
    AnimatingShow,
    AnimatingHide,
}

pub fn query_primary_monitor_rect() -> MonitorRect {
    let Some(display) = gdk::Display::default() else {
        return MonitorRect::default();
    };
    let monitors = display.monitors();
    if let Some(obj) = monitors.item(0) {
        if let Ok(mon) = obj.downcast::<gdk::Monitor>() {
            let geom = mon.geometry();
            if geom.width() > 0 && geom.height() > 0 {
                return MonitorRect {
                    x: geom.x(),
                    y: geom.y(),
                    width: geom.width(),
                    height: geom.height(),
                };
            }
        }
    }
    MonitorRect::default()
}

pub fn compute_edge_position(
    position: DockPosition,
    mon: MonitorRect,
    dock_length: i32,
    dock_thickness: i32,
    reveal_offset: i32,
) -> (i32, i32) {
    let hidden_shift = reveal_offset.clamp(0, dock_thickness.max(0));

    match position {
        DockPosition::Bottom => {
            let x = mon.x + (mon.width - dock_length) / 2;
            let y = mon.y + mon.height - dock_thickness + hidden_shift;
            (x, y)
        }
        DockPosition::Top => {
            let x = mon.x + (mon.width - dock_length) / 2;
            let y = mon.y - hidden_shift;
            (x, y)
        }
        DockPosition::Left => {
            let x = mon.x - hidden_shift;
            let y = mon.y + (mon.height - dock_thickness) / 2;
            (x, y)
        }
        DockPosition::Right => {
            let x = mon.x + mon.width - dock_thickness + hidden_shift;
            let y = mon.y + (mon.height - dock_thickness) / 2;
            (x, y)
        }
    }
}

pub fn cursor_in_activation_zone(
    px: i32,
    py: i32,
    position: DockPosition,
    mon: MonitorRect,
    zone_px: i32,
) -> bool {
    let z = zone_px.max(1);
    let in_x = px >= mon.x && px < mon.x + mon.width;
    let in_y = py >= mon.y && py < mon.y + mon.height;
    if !in_x || !in_y {
        return false;
    }

    match position {
        DockPosition::Bottom => py >= mon.y + mon.height - z,
        DockPosition::Top => py <= mon.y + z,
        DockPosition::Left => px <= mon.x + z,
        DockPosition::Right => px >= mon.x + mon.width - z,
    }
}

/// Находится ли курсор над областью дока — ИЛИ над краевой зоной показа.
///
/// В отличие от `cursor_in_activation_zone` (которая проверяет только узкую
/// полосу у края экрана), эта функция покрывает всю площадь дока плюс
/// `zone_px` запас за его границу. Это исправляет дребезг show/hide на X11:
/// после того как док выдвинулся и перекрыл узкую триггер-зону, курсор
/// физически находится над телом дока, и именно это условие удерживает
/// видимость — без зависимости от асинхронного GTK-флага `hovered`.
///
/// `dock_rect` — (x, y, w, h) прямоугольника дока на экране (от
/// `compute_edge_position` при текущем reveal_offset).
pub fn cursor_over_dock(
    px: i32,
    py: i32,
    position: DockPosition,
    mon: MonitorRect,
    dock_rect: (i32, i32, i32, i32),
    dock_thickness: i32,
    zone_px: i32,
) -> bool {
    let z = zone_px.max(1);
    let (dx, dy, dw, dh) = dock_rect;
    // Полоса показа у края экрана — всегда триггер.
    if cursor_in_activation_zone(px, py, position, mon, z) {
        return true;
    }
    // Тело дока с небольшим запасом по краям (чтобы курсор не «соскользнул»
    // на 1px и не запустил скрытие). Расширяем прямоугольник на z с каждой
    // стороны, но только в сторону экрана.
    let x0 = dx - z;
    let y0 = dy - z;
    let x1 = dx + dw + z;
    let y1 = dy + dh + z;
    if px >= x0 && px < x1 && py >= y0 && py < y1 {
        return true;
    }
    // На всякий случай: вся полоса толщины дока вдоль соответствующего края
    // монитора (док может быть уже, чем экран — проверяем всю кромку).
    match position {
        DockPosition::Bottom => {
            py >= mon.y + mon.height - dock_thickness.max(z)
        }
        DockPosition::Top => py <= mon.y + dock_thickness.max(z),
        DockPosition::Left => px <= mon.x + dock_thickness.max(z),
        DockPosition::Right => px >= mon.x + mon.width - dock_thickness.max(z),
    }
}

pub fn ease_out_cubic(t: f64) -> f64 {
    let x = t.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

#[cfg(feature = "x11")]
pub mod imp {
    use super::{compute_edge_position, query_primary_monitor_rect, MonitorRect, X11HideState};
    use dock_core::DockPosition;
    use gdk4_x11::X11Surface;
    use gtk4::prelude::*;
    use gtk4::ApplicationWindow;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt, EventMask,
        PropMode, QueryPointerReply, Window,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;

    pub struct X11DockContext {
        pub conn: RustConnection,
        pub screen_num: usize,
        pub window_xid: Window,
        pub hide_state: X11HideState,
        pub reveal_offset: i32,
        pub last_always_on_top: Option<bool>,
        /// SmartOverlay на X11: поднято ли окно дока поверх полноэкранных окон
        /// (DOCK+ABOVE). Когда false — окно в режиме TOOLBAR и перекрывается
        /// окнами. Переключается poller'ом по наведению курсора на краевую зону.
        pub raised: bool,
    }

    impl X11DockContext {
        pub fn from_gtk_window(win: &ApplicationWindow) -> Result<Self, String> {
            let Some(surface) = win.surface() else {
                return Err("GTK surface ещё не создан".to_string());
            };
            let Ok(x11_surface) = surface.downcast::<X11Surface>() else {
                return Err("GdkSurface не является X11Surface".to_string());
            };

            let xid = x11_surface.xid() as Window;
            let (conn, screen_num) =
                RustConnection::connect(None).map_err(|e| format!("x11rb connect: {e}"))?;

            Ok(Self {
                conn,
                screen_num,
                window_xid: xid,
                hide_state: X11HideState::Visible,
                reveal_offset: 0,
                last_always_on_top: None,
                raised: false,
            })
        }

        fn intern_atom(&self, name: &str) -> Result<Atom, String> {
            let reply = self
                .conn
                .intern_atom(false, name.as_bytes())
                .map_err(|e| format!("intern_atom({name}): {e}"))?
                .reply()
                .map_err(|e| format!("intern_atom reply({name}): {e}"))?;
            Ok(reply.atom)
        }

        pub fn configure_dock_window_hints(&mut self, always_on_top: bool) -> Result<(), String> {
            if self.last_always_on_top == Some(always_on_top) {
                return Ok(());
            }
            self.last_always_on_top = Some(always_on_top);

            // Запрещаем xfwm4 рисовать рамку/декорации окна через _MOTIF_WM_HINTS
            // (flags = MWM_HINTS_DECORATIONS (2), decorations = 0).
            if let Ok(motif_atom) = self.intern_atom("_MOTIF_WM_HINTS") {
                let hints: [u32; 5] = [2, 0, 0, 0, 0];
                let _ = self.conn.change_property32(
                    PropMode::REPLACE,
                    self.window_xid,
                    motif_atom,
                    motif_atom,
                    &hints,
                );
            }

            let wm_win_type = self.intern_atom("_NET_WM_WINDOW_TYPE")?;
            let win_type = if always_on_top {
                self.intern_atom("_NET_WM_WINDOW_TYPE_DOCK")?
            } else {
                self.intern_atom("_NET_WM_WINDOW_TYPE_TOOLBAR")?
            };
            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    self.window_xid,
                    wm_win_type,
                    AtomEnum::ATOM,
                    &[win_type],
                )
                .map_err(|e| format!("set _NET_WM_WINDOW_TYPE: {e}"))?;

            if let Ok(shadow_atom) = self.intern_atom("_KDE_NET_WM_SHADOW") {
                let _ = self.conn.delete_property(self.window_xid, shadow_atom);
            }
            if let Ok(gtk_extents) = self.intern_atom("_GTK_FRAME_EXTENTS") {
                let _ = self.conn.change_property32(
                    PropMode::REPLACE,
                    self.window_xid,
                    gtk_extents,
                    AtomEnum::CARDINAL,
                    &[0, 0, 0, 0],
                );
            }

            let wm_state = self.intern_atom("_NET_WM_STATE")?;
            let skip_taskbar = self.intern_atom("_NET_WM_STATE_SKIP_TASKBAR")?;
            let skip_pager = self.intern_atom("_NET_WM_STATE_SKIP_PAGER")?;
            let mut states = vec![skip_taskbar, skip_pager];
            if always_on_top {
                states.push(self.intern_atom("_NET_WM_STATE_ABOVE")?);
            }

            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    self.window_xid,
                    wm_state,
                    AtomEnum::ATOM,
                    &states,
                )
                .map_err(|e| format!("set _NET_WM_STATE: {e}"))?;

            self.conn.flush().map_err(|e| format!("flush: {e}"))?;
            Ok(())
        }

        pub fn set_strut(
            &self,
            position: DockPosition,
            dock_length: i32,
            dock_thickness: i32,
        ) -> Result<(), String> {
            let mon = query_primary_monitor_rect();
            let thick = dock_thickness.max(0) as u32;
            let (x, y) = compute_edge_position(position, mon, dock_length, dock_thickness, 0);
            let start_x = x.max(0) as u32;
            let end_x = (x + dock_length).max(0) as u32;
            let start_y = y.max(0) as u32;
            let end_y = (y + dock_thickness).max(0) as u32;

            let mut strut = [0_u32; 4];
            let mut partial = [0_u32; 12];

            match position {
                DockPosition::Left => {
                    strut[0] = thick;
                    partial[0] = thick;
                    partial[4] = start_y;
                    partial[5] = end_y;
                }
                DockPosition::Right => {
                    strut[1] = thick;
                    partial[1] = thick;
                    partial[6] = start_y;
                    partial[7] = end_y;
                }
                DockPosition::Top => {
                    strut[2] = thick;
                    partial[2] = thick;
                    partial[8] = start_x;
                    partial[9] = end_x;
                }
                DockPosition::Bottom => {
                    strut[3] = thick;
                    partial[3] = thick;
                    partial[10] = start_x;
                    partial[11] = end_x;
                }
            }

            let atom_strut = self.intern_atom("_NET_WM_STRUT")?;
            let atom_partial = self.intern_atom("_NET_WM_STRUT_PARTIAL")?;

            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    self.window_xid,
                    atom_strut,
                    AtomEnum::CARDINAL,
                    &strut,
                )
                .map_err(|e| format!("set _NET_WM_STRUT: {e}"))?;

            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    self.window_xid,
                    atom_partial,
                    AtomEnum::CARDINAL,
                    &partial,
                )
                .map_err(|e| format!("set _NET_WM_STRUT_PARTIAL: {e}"))?;

            self.conn.flush().map_err(|e| format!("flush: {e}"))?;
            Ok(())
        }

        pub fn clear_strut(&self) -> Result<(), String> {
            let atom_strut = self.intern_atom("_NET_WM_STRUT")?;
            let atom_partial = self.intern_atom("_NET_WM_STRUT_PARTIAL")?;

            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    self.window_xid,
                    atom_strut,
                    AtomEnum::CARDINAL,
                    &[0_u32; 4],
                )
                .map_err(|e| format!("clear _NET_WM_STRUT: {e}"))?;

            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    self.window_xid,
                    atom_partial,
                    AtomEnum::CARDINAL,
                    &[0_u32; 12],
                )
                .map_err(|e| format!("clear _NET_WM_STRUT_PARTIAL: {e}"))?;

            self.conn.flush().map_err(|e| format!("flush: {e}"))?;
            Ok(())
        }

        pub fn enable_root_motion_events(&self) -> Result<(), String> {
            let root = self.conn.setup().roots[self.screen_num].root;
            let aux = ChangeWindowAttributesAux::new().event_mask(EventMask::POINTER_MOTION);
            self.conn
                .change_window_attributes(root, &aux)
                .map_err(|e| format!("change_window_attributes(root): {e}"))?;
            self.conn.flush().map_err(|e| format!("flush: {e}"))?;
            Ok(())
        }

        pub fn query_pointer(&self) -> Result<(i32, i32), String> {
            let root = self.conn.setup().roots[self.screen_num].root;
            let QueryPointerReply { root_x, root_y, .. } = self
                .conn
                .query_pointer(root)
                .map_err(|e| format!("query_pointer: {e}"))?
                .reply()
                .map_err(|e| format!("query_pointer reply: {e}"))?;
            Ok((root_x as i32, root_y as i32))
        }

        pub fn dock_rect_on_edge(
            &self,
            position: DockPosition,
            dock_length: i32,
            dock_thickness: i32,
        ) -> MonitorRect {
            let mon = query_primary_monitor_rect();
            let band = dock_thickness.clamp(24, 68);
            let (x, y) = match position {
                DockPosition::Bottom => (
                    mon.x + (mon.width - dock_length) / 2,
                    mon.y + mon.height - band,
                ),
                DockPosition::Top => (mon.x + (mon.width - dock_length) / 2, mon.y),
                DockPosition::Left => (mon.x, mon.y + (mon.height - dock_length) / 2),
                DockPosition::Right => (mon.x + mon.width - band, mon.y + (mon.height - dock_length) / 2),
            };
            let (w, h) = if position.is_vertical() {
                (band.max(1), dock_length.max(1))
            } else {
                (dock_length.max(1), band.max(1))
            };
            MonitorRect {
                x,
                y,
                width: w,
                height: h,
            }
        }

        /// Активно ли полноэкранное приложение на основном мониторе.
        ///
        /// Детектит игры (в т.ч. Wine/Proton), полноэкранное видео, браузер в
        /// F11 — т.е. окна, реально захватившие весь экран (pointer/keyboard
        /// grab). Выезжающий док в этот момент мешает и перехватывает ввод,
        /// поэтому poller при `suppress_in_fullscreen` подавляет show/raise.
        ///
        /// ДВА критерия (логическое ИЛИ), как делают KDE/GNOME-панели:
        ///  1. `_NET_WM_STATE_FULLSCREEN` — канонический атом, который WM
        ///     (xfwm4) выставляет настоящим fullscreen-окнам. F11 в браузере,
        ///     видеоплеере, нативной Linux-игре — все попадают.
        ///  2. `override_redirect=true` И окно покрывает весь монитор — для
        ///     игр в Wine/Proton, которые создают fullscreen-окно в обход WM
        ///     (override_redirect окна WM не управляет, атом не выставляется).
        ///
        /// ВАЖНО: размер «окно == монитор» без override_redirect НЕ используем —
        /// maximized-окно тоже покрывает весь экран, и док перестал бы
        /// появляться при чтении браузера на весь экран. override_redirect —
        /// надёжный отличитель: обычные maximized-окна им не обладают.
        pub fn is_fullscreen_active(&self) -> bool {
            use x11rb::protocol::xproto::MapState;
            let root = self.conn.setup().roots[self.screen_num].root;
            let mon = query_primary_monitor_rect();
            let Ok(tree_cookie) = self.conn.query_tree(root) else {
                return false;
            };
            let Ok(tree) = tree_cookie.reply() else {
                return false;
            };

            let net_wm_pid_atom = self.intern_atom("_NET_WM_PID").ok();
            let our_pid: Option<u32> = net_wm_pid_atom.and_then(|pid_a| {
                self.conn
                    .get_property(false, self.window_xid, pid_a, AtomEnum::CARDINAL, 0, 1)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .and_then(|r| r.value32().and_then(|mut it| it.next()))
            });
            let net_wm_state_atom = self.intern_atom("_NET_WM_STATE").ok();
            let fs_atom = self.intern_atom("_NET_WM_STATE_FULLSCREEN").ok();
            let wm_win_type_atom = self.intern_atom("_NET_WM_WINDOW_TYPE").ok();
            let dock_type_atom = self.intern_atom("_NET_WM_WINDOW_TYPE_DOCK").ok();
            let desktop_type_atom = self.intern_atom("_NET_WM_WINDOW_TYPE_DESKTOP").ok();

            for &win in &tree.children {
                if win == self.window_xid {
                    continue;
                }
                // Свои окна (dock/trigger/popover/настройки) — пропускаем по PID.
                if let (Some(pid_a), Some(our)) = (net_wm_pid_atom, our_pid) {
                    let same = self
                        .conn
                        .get_property(false, win, pid_a, AtomEnum::CARDINAL, 0, 1)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .and_then(|r| {
                            r.value32()
                                .and_then(|mut it| it.next())
                                .map(|p| p == our)
                        })
                        .unwrap_or(false);
                    if same {
                        continue;
                    }
                }
                let Ok(attrs) = self.conn.get_window_attributes(win) else {
                    continue;
                };
                let Ok(attrs) = attrs.reply() else {
                    continue;
                };
                if attrs.map_state != MapState::VIEWABLE {
                    continue;
                }

                // Критерий 1: канонический _NET_WM_STATE_FULLSCREEN.
                if let (Some(st_a), Some(fs_a)) = (net_wm_state_atom, fs_atom) {
                    if let Some(rep) = self
                        .conn
                        .get_property(false, win, st_a, AtomEnum::ATOM, 0, 16)
                        .ok()
                        .and_then(|c| c.reply().ok())
                    {
                        if let Some(vals) = rep.value32() {
                            for a in vals {
                                if Some(a) == Some(fs_a) {
                                    return true;
                                }
                            }
                        }
                    }
                }

                // Критерий 2: override_redirect + покрывает весь монитор
                // (игры в Wine/Proton, создающие fullscreen в обход WM).
                // Maximized-окна override_redirect не имеют → не сработает ложно.
                if attrs.override_redirect {
                    // Пропускаем декорации/панели рабочего стола по типу окна.
                    let is_desktop_or_dock = if let (Some(wt_a), Some(desk_a), Some(dock_a)) =
                        (wm_win_type_atom, desktop_type_atom, dock_type_atom)
                    {
                        let mut found = false;
                        if let Some(rep) = self
                            .conn
                            .get_property(false, win, wt_a, AtomEnum::ATOM, 0, 4)
                            .ok()
                            .and_then(|c| c.reply().ok())
                        {
                            if let Some(vals) = rep.value32() {
                                for a in vals {
                                    if Some(a) == Some(desk_a) || Some(a) == Some(dock_a) {
                                        found = true;
                                        break;
                                    }
                                }
                            }
                        }
                        found
                    } else {
                        false
                    };
                    if is_desktop_or_dock {
                        continue;
                    }
                    let Ok(geom) = self.conn.get_geometry(win) else {
                        continue;
                    };
                    let Ok(geom) = geom.reply() else {
                        continue;
                    };
                    let Ok(tr) = self.conn.translate_coordinates(win, root, 0, 0) else {
                        continue;
                    };
                    let Ok(tr) = tr.reply() else {
                        continue;
                    };
                    let wx = tr.dst_x as i32;
                    let wy = tr.dst_y as i32;
                    let ww = geom.width as i32;
                    let wh = geom.height as i32;
                    // Окно покрывает ВЕСЬ монитор с допуском 2px.
                    let covers = wx <= mon.x + 2
                        && wy <= mon.y + 2
                        && wx + ww >= mon.x + mon.width - 2
                        && wy + wh >= mon.y + mon.height - 2;
                    if covers {
                        return true;
                    }
                }
            }
            false
        }

        /// Есть ли у окна атом _NET_WM_WINDOW_TYPE_DESKTOP.
        fn window_has_type_desktop(&self, win: Window) -> bool {
            let Ok(wt_a) = self.intern_atom("_NET_WM_WINDOW_TYPE") else {
                return false;
            };
            let Ok(desk_a) = self.intern_atom("_NET_WM_WINDOW_TYPE_DESKTOP") else {
                return false;
            };
            let Ok(cookie) = self.conn.get_property(false, win, wt_a, AtomEnum::ATOM, 0, 4) else {
                return false;
            };
            let Ok(rep) = cookie.reply() else {
                return false;
            };
            if let Some(vals) = rep.value32() {
                for a in vals {
                    if Some(a) == Some(desk_a) {
                        return true;
                    }
                }
            }
            false
        }

        pub fn any_window_overlaps_dock(
            &self,
            position: DockPosition,
            dock_length: i32,
            dock_thickness: i32,
        ) -> bool {
            use x11rb::protocol::xproto::MapState;
            let root = self.conn.setup().roots[self.screen_num].root;
            let dock_rect = self.dock_rect_on_edge(position, dock_length, dock_thickness);
            let mon = query_primary_monitor_rect();
            let Ok(tree_cookie) = self.conn.query_tree(root) else {
                return false;
            };
            let Ok(tree) = tree_cookie.reply() else {
                return false;
            };
            let net_wm_state_atom = self.intern_atom("_NET_WM_STATE").ok();
            let hidden_atom = self.intern_atom("_NET_WM_STATE_HIDDEN").ok();
            let skip_taskbar_atom = self.intern_atom("_NET_WM_STATE_SKIP_TASKBAR").ok();
            let desktop_type_atom = self.intern_atom("_NET_WM_WINDOW_TYPE_DESKTOP").ok();
            let dock_type_atom = self.intern_atom("_NET_WM_WINDOW_TYPE_DOCK").ok();
            let wm_win_type_atom = self.intern_atom("_NET_WM_WINDOW_TYPE").ok();
            // PID-фильтр: исключаем из проверки все окна нашего процесса
            // (dock, trigger, popover меню, окно настроек). Раньше исключался
            // только XID дока — но trigger и popover тоже попадают в зону дока,
            // и any_window_overlaps_dock ложно возвращал true → качели:
            // док виден → overlap=true → скрыть; скрыт → overlap=false → показать.
            let net_wm_pid_atom = self.intern_atom("_NET_WM_PID").ok();
            let our_pid: Option<u32> = net_wm_pid_atom.and_then(|pid_a| {
                self.conn
                    .get_property(false, self.window_xid, pid_a, AtomEnum::CARDINAL, 0, 1)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .and_then(|r| r.value32().and_then(|mut it| it.next()))
            });

            for &win in &tree.children {
                if win == self.window_xid {
                    continue;
                }
                // Пропускаем все наши собственные окна (по PID), кроме самого дока.
                if let (Some(pid_a), Some(our)) = (net_wm_pid_atom, our_pid) {
                    let same_pid = self
                        .conn
                        .get_property(false, win, pid_a, AtomEnum::CARDINAL, 0, 1)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .and_then(|r| {
                            r.value32()
                                .and_then(|mut it| it.next())
                                .map(|p| p == our)
                        })
                        .unwrap_or(false);
                    if same_pid {
                        continue;
                    }
                }
                let Some(attrs) = self
                    .conn
                    .get_window_attributes(win)
                    .ok()
                    .and_then(|c| c.reply().ok())
                else {
                    continue;
                };
                if attrs.map_state != MapState::VIEWABLE || attrs.override_redirect {
                    continue;
                }
                let Some(geom) = self
                    .conn
                    .get_geometry(win)
                    .ok()
                    .and_then(|c| c.reply().ok())
                else {
                    continue;
                };
                let Some(tr) = self
                    .conn
                    .translate_coordinates(win, root, 0, 0)
                    .ok()
                    .and_then(|c| c.reply().ok())
                else {
                    continue;
                };
                let wx = tr.dst_x as i32;
                let wy = tr.dst_y as i32;
                let ww = geom.width as i32;
                let wh = geom.height as i32;
                if ww <= 1 || wh <= 1 {
                    continue;
                }

                // Пропускаем само окно рабочего стола (например xfdesktop) и док/панели
                let mut is_desktop_or_dock = false;
                if let Some(wtype_a) = wm_win_type_atom {
                    if let Some(Some(rep)) = self
                        .conn
                        .get_property(false, win, wtype_a, AtomEnum::ATOM, 0, 4)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .map(|r| if r.value32().is_some() { Some(r) } else { None })
                    {
                        if let Some(vals) = rep.value32() {
                            for a in vals {
                                if Some(a) == desktop_type_atom || Some(a) == dock_type_atom {
                                    is_desktop_or_dock = true;
                                    break;
                                }
                            }
                        }
                    }
                }
                if is_desktop_or_dock {
                    continue;
                }

                // На X11/XFCE окно рабочего стола (xfdesktop) часто не выставляет
                // _NET_WM_WINDOW_TYPE_DESKTOP или занимает весь экран (width >= mon.width && height >= mon.height)
                if ww >= mon.width && wh >= mon.height {
                    continue;
                }

                if let Some(st_a) = net_wm_state_atom {
                    if let Some(Some(rep)) = self
                        .conn
                        .get_property(false, win, st_a, AtomEnum::ATOM, 0, 16)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .map(|r| if r.value32().is_some() { Some(r) } else { None })
                    {
                        let atoms: Vec<u32> = rep.value32().map(|it| it.collect()).unwrap_or_default();
                        if let Some(h_a) = hidden_atom {
                            if atoms.contains(&h_a) {
                                continue;
                            }
                        }
                        if let Some(sk_a) = skip_taskbar_atom {
                            if atoms.contains(&sk_a) && ww >= dock_rect.width && wh >= dock_rect.height {
                                continue;
                            }
                        }
                    }
                }

                let overlaps_x = wx < dock_rect.x + dock_rect.width && wx + ww > dock_rect.x;
                let overlaps_y = wy < dock_rect.y + dock_rect.height && wy + wh > dock_rect.y;
                if overlaps_x && overlaps_y {
                    return true;
                }
            }
            false
        }

        pub fn place_at_edge(
            &self,
            position: DockPosition,
            dock_length: i32,
            dock_thickness: i32,
            reveal_offset: i32,
        ) -> Result<(i32, i32), String> {
            let mon: MonitorRect = query_primary_monitor_rect();
            let (x, y) = compute_edge_position(
                position,
                mon,
                dock_length,
                dock_thickness,
                reveal_offset,
            );
            let aux = ConfigureWindowAux::new().x(x).y(y);
            self.conn
                .configure_window(self.window_xid, &aux)
                .map_err(|e| format!("configure_window(x={x}, y={y}): {e}"))?;
            // Обрезаем окно ровно по видимой части дока через расширение SHAPE.
            // Это убирает чёрную прямоугольную рамку/тень, которую рисует
            // композитор (xfwm4) вокруг _NET_WM_WINDOW_TYPE_DOCK-окна: физически
            // за пределами shape окно перестаёт существовать для отрисовки.
            // reveal_offset>0 (скрытие) урезает видимую часть окна по краю.
            let off = reveal_offset.clamp(0, dock_thickness);
            let visible = (dock_thickness - off).max(1) as u16;
            let (sx, sy, sw, sh) = match position {
                DockPosition::Bottom | DockPosition::Right => {
                    // Сдвиг «наружу»: видна часть у внутреннего края окна.
                    (0i16, 0i16, dock_length.max(1) as u16, visible)
                }
                DockPosition::Top => {
                    // Сдвиг вверх: видна нижняя часть окна (от y=off).
                    (0i16, off as i16, dock_length.max(1) as u16, visible)
                }
                DockPosition::Left => {
                    // Сдвиг влево: видна правая часть окна (от x=off).
                    (off as i16, 0i16, visible, dock_length.max(1) as u16)
                }
            };
            let _ = self.set_window_shape(sx, sy, sw, sh);
            self.conn.flush().map_err(|e| format!("flush: {e}"))?;
            Ok((x, y))
        }

        /// Физически обрезает окно дока до прямоугольника (x, y, w, h) в
        /// координатах окна, через расширение SHAPE (bounding + input).
        ///
        /// Это решает проблему «чёрной полосы вокруг дока» на X11/XFCE:
        /// композитор xfwm4 рисует тень/фоновый прямоугольник для всего окна,
        /// а GTK-окно по размеру равно доку, но прозрачные области без RGBA
        /// отрисовываются чёрным. SHAPE режет окно по форме — за пределами
        /// прямоугольника дока пикселей окна просто нет.
        pub fn set_window_shape(
            &self,
            x: i16,
            y: i16,
            w: u16,
            h: u16,
        ) -> Result<(), String> {
            use x11rb::protocol::shape::{
                ConnectionExt as _, SK, SO,
            };
            use x11rb::protocol::xproto::{ClipOrdering, Rectangle};

            let rect = Rectangle {
                x,
                y,
                width: w,
                height: h,
            };
            // Обрезаем и видимую (Bounding), и кликабельную (Input) область.
            // Константы в x11rb 0.13 — uppercase: SK::BOUNDING/SK::INPUT,
            // SO::SET, ClipOrdering::Y_SORTED.
            for kind in [SK::BOUNDING, SK::INPUT] {
                let _ = self.conn.shape_rectangles(
                    SO::SET,
                    kind,
                    ClipOrdering::Y_SORTED,
                    self.window_xid,
                    0,
                    0,
                    &[rect],
                );
            }
            self.conn.flush().map_err(|e| format!("shape flush: {e}"))?;
            Ok(())
        }
    }
}
