use dock_core::animation::{compute_frame, DockFrame};
use dock_core::config::DockConfig;
use dock_core::desktop::{close_application, desktop_actions_from_file, dock_item_from_dropped_path, discover_unpinned_running, find_desktop_file_for_item, launch_command, launch_new_instance, refresh_running_flags, smart_launch};
use dock_core::docklets;
use dock_core::theme::{discover_themes, load_dock_theme, resolve_theme_file, PlankTheme};
use dock_core::{DockItem, DockPosition, FolderViewMode, HideMode, IndicatorStyle};
use dock_core::{set_lang, tr, trf, Lang, TextKey};
use gtk4::cairo;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Adjustment, Application, ApplicationWindow, Box as GtkBox, Button, CheckButton,
    ComboBoxText, CssProvider, DrawingArea, DropTarget, EventControllerMotion, GestureClick,
    GestureDrag, Grid, Label, Orientation, Popover, Scale, Stack, StackSwitcher,
    TextDirection, Window,
};
mod x11;
mod kwin_fullscreen;

use gtk4_layer_shell::{Edge, Layer, LayerShell};
use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const SIDE_MARGIN: f64 = 4.0;
const ZOOM_LENGTH_PAD: f64 = 56.0;
const ICON_CACHE_PX: i32 = 128;
/// Радиус свечения под иконкой при зуме (наведение). НЕ берётся из темы:
/// в оригинальном Plank `GlowSize` — это urgent-glow скрытого дока (другой
/// смысл, может быть ~1000), и использовать его как px-радиус нельзя.
const ZOOM_GLOW_PX: f64 = 6.0;
/// Длительность анимации подпрыгивания иконки при запуске (мс).
const BOUNCE_MS: u128 = 700;
/// Длительность cross-fade анимации иконки корзины (пустая ↔ заполненная, мс).
const TRASH_ANIM_MS: u128 = 320;
/// Высота строки названия приложения под иконкой (когда включён show_app_names).
/// Учитывается в compute_total_thickness как дополнительный зазор снизу.
const APP_NAME_H: f64 = 16.0;

/// Активная cross-fade анимация иконки корзины. from → to за duration_ms.
struct TrashAnim {
    from_icon: String,
    to_icon: String,
    start: Instant,
}

impl TrashAnim {
    fn progress(&self) -> f64 {
        let elapsed = self.start.elapsed().as_millis();
        if elapsed >= TRASH_ANIM_MS {
            return 1.0;
        }
        // ease-in-out (smoothstep): плавнее, чем линейный, на переходе
        // «пустая ↔ заполненная», где меняется форма иконки целиком.
        let t = elapsed as f64 / TRASH_ANIM_MS as f64;
        t * t * (3.0 - 2.0 * t)
    }

    fn finished(&self) -> bool {
        self.start.elapsed().as_millis() >= TRASH_ANIM_MS
    }
}

struct ActiveDrag {
    item_index: usize,
    start_x: f64,
    start_y: f64,
    current_x: f64,
    current_y: f64,
    moved: bool,
    outside_dock: bool,
}

/// Иконка, которая сейчас растворяется после выноса за пределы дока.
struct RemovingItem {
    item: DockItem,
    start: Instant,
    x: f64,
    y: f64,
}

struct DockState {
    config: DockConfig,
    config_path: PathBuf,
    theme: PlankTheme,
    target_pointer_along: Option<f64>,
    smooth_pointer_along: Option<f64>,
    zoom_strength: f64,
    hovered: bool,
    raised_over_windows: bool,
    hidden_offset: f64,
    menu_open: bool,
    /// Момент последнего реального движения/входа курсора над доком.
    /// Защита от «зависания» дока: если hovered == true, но leave-событие
    /// потерялось (например, открылось окно с pointer grab), safety-таймер
    /// принудительно сбросит hovered спустя grace-период бездействия.
    last_pointer_motion: Instant,
    last_right_click_idx: Option<usize>,
    active_drag: Option<ActiveDrag>,
    icon_cache: HashMap<String, Option<cairo::ImageSurface>>,
    settings_window: Option<Window>,
    /// Активный popover папки (Grid/Fan). Хранится, чтобы (1) закрывать
    /// предыдущий при открытии нового, (2) корректно сбрасывать menu_open
    /// и (3) держать док поверх окон, пока popover открыт — иначе авто-скрытие
    /// уводит док под окна и popover «висит» над приложениями.
    folder_popover: Option<Popover>,
    tick_armed: bool,
    /// Сессия Wayland (`WAYLAND_DISPLAY` / `XDG_SESSION_TYPE=wayland`).
    /// Не путать с layer-shell: на чистом Wayland без протокола Smart Overlay
    /// недоступен, но это всё ещё не X11.
    is_wayland: bool,
    /// Реально доступен wlr-layer-shell (gtk4_layer_shell::is_supported).
    /// Только при true: Layer Bottom/Top, edge-trigger, Smart Overlay / Autohide.
    /// При false — режим безрамочного окна (X11 или Wayland без layer-shell).
    layer_shell_ok: bool,
    /// Real fullscreen state reported by the embedded KWin adapter (Wayland).
    kwin_fullscreen_active: bool,
    /// Активное подпрыгивание иконки при запуске: (id элемента, момент старта).
    launch_bounce: Option<(String, Instant)>,
    /// Индекс, перед которым нужно показать «щель» при внешнем дропе.
    preview_insert_at: Option<usize>,
    /// Иконка, которая сейчас растворяется.
    removing: Option<RemovingItem>,
    /// id открытой папки (Grid popover).
    open_folder_id: Option<String>,
    /// Временные (незакреплённые) запущенные приложения.
    transient_running: Vec<DockItem>,
    /// Когда в последний раз обновляли running-статус.
    last_running_scan: Instant,
    scan_in_progress: bool,
    scan_tx: mpsc::Sender<(Vec<DockItem>, Vec<DockItem>, bool)>,
    scan_rx: Receiver<(Vec<DockItem>, Vec<DockItem>, bool)>,
    /// Текущее реальное состояние корзины (true = есть файлы). Получаем из
    /// фонового скана; на дельту стартуем cross-fade анимацию иконки.
    trash_full: bool,
    /// Активная анимация иконки корзины (пустая ↔ заполненная). from/to —
    /// имена GTK-иконок, start — момент начала, duration_ms — длительность.
    trash_anim: Option<TrashAnim>,
    #[cfg(feature = "x11")]
    x11_ctx: Option<x11::imp::X11DockContext>,
    #[cfg(feature = "x11")]
    x11_hide_delay_src: Option<glib::SourceId>,
    #[cfg(feature = "x11")]
    x11_anim_src: Option<glib::SourceId>,
    #[cfg(feature = "x11")]
    x11_poll_src: Option<glib::SourceId>,
}

pub struct GtkDockBackend;

impl GtkDockBackend {
    pub fn run(config: DockConfig, config_path: PathBuf, theme: PlankTheme) -> Result<(), String> {
        let app = Application::builder()
            .application_id("org.planker")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();

        let (scan_tx, scan_rx) = mpsc::channel();
        let state = Rc::new(RefCell::new(DockState {
            config,
            config_path,
            theme,
            target_pointer_along: None,
            smooth_pointer_along: None,
            zoom_strength: 0.0,
            hovered: false,
            raised_over_windows: false,
            hidden_offset: 0.0,
            menu_open: false,
            last_pointer_motion: Instant::now(),
            last_right_click_idx: None,
            active_drag: None,
            icon_cache: HashMap::new(),
            settings_window: None,
            folder_popover: None,
            tick_armed: false,
            is_wayland: false,
            layer_shell_ok: false,
            kwin_fullscreen_active: false,
            launch_bounce: None,
            preview_insert_at: None,
            removing: None,
            open_folder_id: None,
            transient_running: Vec::new(),
            last_running_scan: Instant::now(),
            scan_in_progress: false,
            scan_tx,
            scan_rx,
            trash_full: docklets::trash_has_items(),
            trash_anim: None,
            #[cfg(feature = "x11")]
            x11_ctx: None,
            #[cfg(feature = "x11")]
            x11_hide_delay_src: None,
            #[cfg(feature = "x11")]
            x11_anim_src: None,
            #[cfg(feature = "x11")]
            x11_poll_src: None,
        }));

        let state_activate = state.clone();
        app.connect_activate(move |app| {
            let _ = gtk4::init();
            build_ui(app, state_activate.clone());
        });

        let empty_args: [&str; 0] = [];
        app.run_with_args(&empty_args);
        Ok(())
    }
}

fn apply_css(provider: &CssProvider, css: &str) {
    provider.load_from_data(css);
}

fn compute_total_thickness(st: &DockState) -> f64 {
    let max_scale = if st.config.zoom_enabled {
        st.config.max_zoom_scale.max(1.2)
    } else {
        1.0
    };
    let max_icon_px = st.config.icon_size * max_scale;
    let max_extra = (max_scale - 1.0) * st.config.icon_size;
    let max_lift = max_extra * 0.55;
    let bottom_pad = st.theme.padding + st.theme.indicator_size + 6.0;
    // Если включены подписи под иконками — добавляем строку текста снизу
    // (только для горизонтального дока; на вертикальном подписи не рисуем).
    let name_pad = if st.config.show_app_names
        && matches!(st.config.position, DockPosition::Bottom | DockPosition::Top)
    {
        APP_NAME_H
    } else {
        0.0
    };
    let fx_pad = ZOOM_GLOW_PX.max(st.theme.icon_shadow_size) * 2.0 + 36.0;
    let top_clearance = max_lift + max_icon_px + bottom_pad + name_pad + fx_pad;
    top_clearance.max(st.config.icon_size * 2.4 + 40.0 + name_pad)
}

/// Запускает tick-callback анимации, если он ещё не активен.
/// Callback возвращает Continue, пока идёт анимация (зум, скрытие, перетаскивание),
/// и Break в простое — чтобы фрейм-клок не крутился вечно и не порождал
/// Gdk-предупреждение gdk_frame_timings_throttling_hint. По событиям мыши/скролла/
/// перетаскивания вызов ensure_tick переармивает callback.

/// Конфиг с учётом временных (запущенных, но не закреплённых) иконок
/// и системных docklet'ов (корзина, батарея), добавляемых в конец дока.
fn effective_config(st: &DockState) -> DockConfig {
    let mut c = st.config.clone();
    if !st.transient_running.is_empty() {
        c.items.extend(st.transient_running.iter().cloned());
    }
    // Docklet'ы добавляются в самый конец, после незакреплённых приложений.
    // Это отдельные системные элементы (не сохраняются в config.items —
    // их видимость управляется флагами show_trash/show_battery).
    c.items.extend(docklets::docklet_items(&st.config));
    c
}

fn ensure_tick(
    area: &DrawingArea,
    dock_window: &ApplicationWindow,
    trigger_window: &ApplicationWindow,
    state: &Rc<RefCell<DockState>>,
) {
    if state.borrow().tick_armed {
        return;
    }
    state.borrow_mut().tick_armed = true;

    let state_tick = state.clone();
    let dock_win_tick = dock_window.clone();
    let trig_win_tick = trigger_window.clone();
    let last_time_us = Rc::new(RefCell::new(None::<i64>));

    area.add_tick_callback(move |area_widget, frame_clock| {
        let now_us = frame_clock.frame_time();
        let dt = {
            let mut prev = last_time_us.borrow_mut();
            let delta = match *prev {
                Some(t) => ((now_us - t) as f64 / 1_000_000.0).clamp(0.001, 0.05),
                None => 0.016,
            };
            *prev = Some(now_us);
            delta
        };

        let mut st = state_tick.borrow_mut();
        let mut needs_redraw = false;
        let mut keep_tick = false;

        let alpha_pos = 1.0 - (-dt * 30.0).exp();
        let alpha_zoom = 1.0 - (-dt * 20.0).exp();

        let target_zoom = if st.hovered && st.config.zoom_enabled {
            1.0
        } else {
            0.0
        };
        let zoom_diff = target_zoom - st.zoom_strength;
        if zoom_diff.abs() > 0.001 {
            st.zoom_strength += zoom_diff * alpha_zoom;
            needs_redraw = true;
        } else if st.zoom_strength != target_zoom {
            st.zoom_strength = target_zoom;
            needs_redraw = true;
        }

        if let Some(target_px) = st.target_pointer_along {
            match st.smooth_pointer_along {
                Some(cur_px) => {
                    let d = target_px - cur_px;
                    if d.abs() > 0.05 {
                        st.smooth_pointer_along = Some(cur_px + d * alpha_pos);
                        needs_redraw = true;
                    }
                }
                None => {
                    st.smooth_pointer_along = Some(target_px);
                    needs_redraw = true;
                }
            }
        } else if st.zoom_strength <= 0.002 && st.smooth_pointer_along.is_some() {
            st.smooth_pointer_along = None;
            needs_redraw = true;
        }
        if st.hovered {
            // Не обновляем last_pointer_motion из animation tick:
            // tick продолжает работать, пока hovered=true, и такое обновление
            // делало safety-timeout бессмысленным. Время меняют только реальные
            // события enter/motion/leave.
            if st.config.hide_mode == HideMode::SmartOverlay && !st.raised_over_windows {
                st.raised_over_windows = true;
                apply_layer_state(&dock_win_tick, &trig_win_tick, &st);
            }
            keep_tick = true;
        }

        if st.config.hide_mode == HideMode::SmartOverlay && st.raised_over_windows {
            if st.hovered {
                keep_tick = true;
            } else if !st.menu_open
                && st.active_drag.is_none()

            {
                if st.last_pointer_motion.elapsed().as_millis() >= 500 {
                    st.raised_over_windows = false;
                    apply_layer_state(&dock_win_tick, &trig_win_tick, &st);
                } else {
                    keep_tick = true;
                }
            }
        }

        let target_hide = if st.config.hide_mode == HideMode::Autohide
            && !st.hovered
            && !st.menu_open
            && st.active_drag.is_none()
        {
            1.0
        } else {
            0.0
        };
        let hide_diff = target_hide - st.hidden_offset;
        if hide_diff.abs() > 0.003 {
            let alpha_hide = 1.0 - (-dt * 18.0).exp();
            st.hidden_offset += hide_diff * alpha_hide;
            // Сдвиг margin через layer-shell — только на Wayland+layer-shell.
            if st.layer_shell_ok {
                let hide_px =
                    -(st.hidden_offset * (st.config.icon_size + st.theme.padding + 6.0)) as i32;
                let edge = position_to_edge(st.config.position);
                dock_win_tick.set_margin(edge, hide_px);
            }
            needs_redraw = true;
        }

        if st.active_drag.is_some() {
            needs_redraw = true;
        }

        // Fade-out при выносе иконки
        const REMOVE_MS: u128 = 280;
        if let Some(ref rem) = st.removing {
            if rem.start.elapsed().as_millis() >= REMOVE_MS {
                st.removing = None;
            }
            needs_redraw = true;
        }

        // Получаем результат фонового сканирования. Никаких внешних команд
        // и чтения .desktop-файлов в GTK-потоке во время анимации.
        match st.scan_rx.try_recv() {
            Ok((pinned, discovered, trash_full)) => {
                st.scan_in_progress = false;
                // ВАЖНО: фон.скан снимает config.items ДО drag/drop. Если за это
                // время пользователь создал папку / удалил/добавил иконку,
                // структура в снимке устарела. Полная замена (swap) затёрла бы
                // новую папку — отсюда баг «папка создалась и сразу пропала».
                // Поэтому НИКОГДА не подменяем структуру: переносим только флаг
                // running из снимка в текущий config (по id).
                let mut running_changed = false;
                for snap in &pinned {
                    if let Some(cur) = st.config.items.iter_mut().find(|it| it.id == snap.id) {
                        if cur.running != snap.running {
                            cur.running = snap.running;
                            running_changed = true;
                        }
                        // Флаг running у дочерних иконок папки — тоже по id.
                        if cur.is_folder {
                            for child in &mut cur.children {
                                if let Some(snap_child) = pinned.iter()
                                    .flat_map(|p| p.children.iter()).find(|c| c.id == child.id)
                                {
                                    if child.running != snap_child.running {
                                        child.running = snap_child.running;
                                        running_changed = true;
                                    }
                                }
                            }
                        }
                    }
                }
                let pinned_changed = running_changed;
                let trans_changed = discovered.len() != st.transient_running.len()
                    || discovered.iter().map(|i| i.id.as_str()).ne(
                        st.transient_running.iter().map(|i| i.id.as_str())
                    );
                if pinned_changed {
                    // Сохраним обновлённые running-флаги, но НЕ трогаем структуру.
                    let path = st.config_path.clone();
                    let _ = st.config.save(&path);
                }
                if trans_changed {
                    st.transient_running = discovered;
                }
                // Состояние корзины изменилось — стартуем cross-fade иконки.
                // Корзина может включаться/выключаться в настройках, поэтому
                // анимируем только когда docklet реально показан.
                if trash_full != st.trash_full && st.config.show_trash {
                    let (from_icon, to_icon) = if trash_full {
                        ("user-trash".to_string(), "user-trash-full".to_string())
                    } else {
                        ("user-trash-full".to_string(), "user-trash".to_string())
                    };
                    st.trash_anim = Some(TrashAnim {
                        from_icon,
                        to_icon,
                        start: Instant::now(),
                    });
                    needs_redraw = true;
                }
                st.trash_full = trash_full;
                if pinned_changed || trans_changed {
                    needs_redraw = true;
                }
            }
            Err(TryRecvError::Empty) => {
                if st.scan_in_progress { keep_tick = true; }
            }
            Err(TryRecvError::Disconnected) => {
                st.scan_in_progress = false;
            }
        }

        // Запускаем периодическое обнаружение в отдельном потоке: kdotool,
        // wmctrl и чтение .desktop больше не могут подвесить отрисовку дока.
        if !st.scan_in_progress && st.last_running_scan.elapsed().as_millis() >= 2000 {
            st.last_running_scan = Instant::now();
            st.scan_in_progress = true;
            keep_tick = true;
            let mut pinned = st.config.items.clone();
            let show_unpinned = st.config.show_unpinned_running;
            let show_tray = st.config.show_tray_as_running;
            let tx = st.scan_tx.clone();
            std::thread::spawn(move || {
                let _ = refresh_running_flags(&mut pinned, show_tray);
                let discovered = if show_unpinned {
                    discover_unpinned_running(&pinned)
                } else {
                    Vec::new()
                };
                // Состояние корзины проверяем здесь же, в фоне: read_dir по
                // ~/.local/share/Trash/files — локальное файловое I/O, но
                // делать это в GTK-потоке на каждом кадре не хочется.
                let trash_full = docklets::trash_has_items();
                let _ = tx.send((pinned, discovered, trash_full));
            });
        }

        // Держим анимацию подпрыгивания иконки при запуске; по истечении — сброс.
        let bounce_expired = st
            .launch_bounce
            .as_ref()
            .map_or(false, |(_, t)| t.elapsed().as_millis() >= BOUNCE_MS);
        if bounce_expired {
            st.launch_bounce = None;
        } else if st.launch_bounce.is_some() {
            needs_redraw = true;
        }

        // Cross-fade иконки корзины: держим перерисовку, пока анимация не
        // закончится, затем сбрасываем (дальше рисуется финальная иконка).
        let trash_anim_expired = st
            .trash_anim
            .as_ref()
            .map_or(false, |a| a.finished());
        if trash_anim_expired {
            st.trash_anim = None;
        } else if st.trash_anim.is_some() {
            needs_redraw = true;
        }

        if needs_redraw {
            area_widget.queue_draw();
        }
        if !needs_redraw && !keep_tick {
            st.tick_armed = false;
        }
        drop(st);

        if needs_redraw || keep_tick {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    });
}

/// Определяет KDE Plasma по переменным окружения сессии.
fn is_kde_session() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase();
    desktop.split(':').any(|part| part == "kde")
        || std::env::var_os("KDE_FULL_SESSION").is_some()
        || std::env::var_os("KDE_SESSION_VERSION").is_some()
}

fn session_is_wayland() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return true;
    }
    matches!(
        std::env::var("XDG_SESSION_TYPE")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "wayland"
    )
}

/// Доступен ли протокол wlr-layer-shell у текущего compositor'а.
/// Вызывать один раз после создания Display: is_supported() может делать roundtrip.
fn layer_shell_is_available() -> bool {
    gtk4_layer_shell::is_supported()
}

fn env_or(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| "(не задано)".into())
}

/// Полный дамп окружения: stderr + ~/.config/planker/debug.log
/// Нужен, чтобы понять, почему Smart Overlay / GTK-тема ведут себя не так
/// после смены DE (XFCE → Plasma и т.п.).
fn log_runtime_diagnostics(is_wayland: bool, layer_shell_ok: bool) {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("=== planker diagnostics {} ===", chrono_like_timestamp()));
    lines.push(format!("is_wayland (env)     = {is_wayland}"));
    lines.push(format!("layer_shell_ok       = {layer_shell_ok}"));
    lines.push(format!("XDG_SESSION_TYPE     = {}", env_or("XDG_SESSION_TYPE")));
    lines.push(format!("WAYLAND_DISPLAY      = {}", env_or("WAYLAND_DISPLAY")));
    lines.push(format!("DISPLAY              = {}", env_or("DISPLAY")));
    lines.push(format!("GDK_BACKEND          = {}", env_or("GDK_BACKEND")));
    lines.push(format!("GTK_THEME            = {}", env_or("GTK_THEME")));
    lines.push(format!("XDG_CURRENT_DESKTOP  = {}", env_or("XDG_CURRENT_DESKTOP")));
    lines.push(format!("KDE_FULL_SESSION     = {}", env_or("KDE_FULL_SESSION")));
    lines.push(format!("DESKTOP_SESSION      = {}", env_or("DESKTOP_SESSION")));
    lines.push(format!("XDG_SESSION_DESKTOP  = {}", env_or("XDG_SESSION_DESKTOP")));
    lines.push(format!("QT_QPA_PLATFORM      = {}", env_or("QT_QPA_PLATFORM")));
    lines.push(format!("XDG_DATA_DIRS        = {}", env_or("XDG_DATA_DIRS")));
    lines.push(format!("HOME                 = {}", env_or("HOME")));

    if let Some(settings) = gtk4::Settings::default() {
        lines.push(format!(
            "gtk_theme_name       = {:?}",
            settings.gtk_theme_name().unwrap_or_else(|| glib::GString::from("?"))
        ));
        lines.push(format!(
            "gtk_icon_theme_name  = {:?}",
            settings.gtk_icon_theme_name().unwrap_or_else(|| glib::GString::from("?"))
        ));
        lines.push(format!(
            "gtk_application_prefer_dark_theme = {}",
            settings.is_gtk_application_prefer_dark_theme()
        ));
    } else {
        lines.push("gtk4::Settings::default() = None".into());
    }

    // Подсказка по интерпретации
    lines.push("--- interpret ---".into());
    if !is_wayland {
        lines.push(
            "Вывод: сессия не Wayland → Smart Overlay невозможен (нет layer-shell на X11)."
                .into(),
        );
    } else if !layer_shell_ok {
        lines.push(
            "Вывод: Wayland есть, но wlr-layer-shell недоступен → Smart Overlay выключен. \
             На KWin проверьте, что приложение в нативном Wayland (не XWayland) \
             и что gtk4-layer-shell собран против того же GTK."
                .into(),
        );
    } else {
        lines.push(
            "Вывод: Wayland+layer-shell OK → Smart Overlay должен работать. \
             Если панель не всплывает — смотрите события trigger (enter на край экрана)."
                .into(),
        );
    }
    lines.push(
        "Тема окна настроек = GTK-тема из gsettings/GTK_THEME/портала, НЕ тема Plasma Qt (Breeze для Dolphin)."
            .into(),
    );
    lines.push(
        "Если gtk_theme_name=Adwaita при желаемом Breeze: установите breeze-gtk / gtk4 тему Breeze \
         и/или задайте GTK_THEME=Breeze в ~/.config/plasma-workspace/env/ ."
            .into(),
    );

    let text = lines.join("\n");
    for line in text.lines() {
        eprintln!("planker: {line}");
    }

    // Пишем и в файл — удобно прислать без копирования из терминала.
    if let Some(home) = std::env::var_os("HOME") {
        let dir = std::path::PathBuf::from(home).join(".config/planker");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("debug.log");
        match std::fs::write(&path, format!("{text}\n")) {
            Ok(()) => eprintln!("planker: диагностика записана → {}", path.display()),
            Err(e) => eprintln!("planker: не удалось записать debug.log: {e}"),
        }
    }
}

fn chrono_like_timestamp() -> String {
    // Без зависимости chrono: локальное время через system time не идеально,
    // но для лога достаточно UNIX epoch seconds.
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => format!("unix={}", d.as_secs()),
        Err(_) => "unix=?".into(),
    }
}

/// CSS дока и «призрачного» trigger.
/// Важно: полностью transparent surface на Wayland часто получает *пустой*
/// input-region → trigger не ловит курсор поверх чужих окон. У trigger
/// оставляем почти невидимый, но ненулевой alpha (input hit-test проходит).
fn debug_log(enabled: bool, msg: &str) {
    if !enabled {
        return;
    }
    eprintln!("planker: {msg}");
}

fn dock_window_css() -> &'static str {
    "window.dock-window,
     window.dock-window > box,
     window.dock-window decoration,
     window.dock-window decoration-overlay {
         background-color: transparent;
         background-image: none;
         border: none;
         border-width: 0;
         outline: none;
         outline-width: 0;
         box-shadow: none;
     }
     window.planker-trigger {
         /* α≈1/255 — глаз не видит, hit-test на KWin/GTK есть */
         background-color: rgba(0, 0, 0, 0.004);
         background-image: none;
         border: none;
         outline: none;
         box-shadow: none;
     }
     popover.dock-menu > contents { padding: 4px; min-width: 168px; }
     popover.dock-menu button { padding: 5px 10px; min-height: 26px; }"
}

/// После map выставляем input-region на весь surface trigger'а.
/// На Wayland/KWin до первого zwlr_layer_surface.configure surface может иметь 1x1;
/// если surface уже растянут на 1920x14 (или по умолчанию известен размер экрана),
/// не фиксируем 1x1 до получения реального configure.
fn ensure_trigger_input_region(trigger_window: &ApplicationWindow) {
    let Some(surface) = trigger_window.surface() else {
        return;
    };
    let sw = surface.width();
    let sh = surface.height();
    if sw <= 1 && sh <= 1 {
        return;
    }
    let w = sw.max(1);
    let h = sh.max(1);
    let rect = gtk4::cairo::RectangleInt::new(0, 0, w, h);
    let region = gtk4::cairo::Region::create_rectangle(&rect);
    surface.set_input_region(&region);
    let _ = (w, h);
}

/// Wayland + layer-shell: якоря, namespace, exclusive-zone=0.
fn setup_wayland_layer_shell(win: &ApplicationWindow, namespace: &str, pos: DockPosition) {
    win.init_layer_shell();
    win.set_namespace(namespace);
    win.set_exclusive_zone(0);
    configure_anchors_for_position(win, pos);
}

/// X11 / без layer-shell: безрамочное окно без taskbar-декораций на уровне GTK.
/// Позиционирование к краю — после present() через position_x11_dock.
fn setup_x11_frameless(win: &ApplicationWindow) {
    win.set_decorated(false);
    win.set_resizable(false);
    // Не уводим в layer-shell API — его здесь нет.
    let _ = win;
}

/// Поставить безрамочный док нужного размера (только X11 / no layer-shell).
/// Полный move к краю экрана на GTK4 без x11-crate ограничен: задаём size request
/// и default size; WM/композитор размещает undecorated-окно самостоятельно.
/// Координатный move можно добавить позже через gdkx11, не смешивая с Wayland path.
fn position_x11_dock(dock_window: &ApplicationWindow, st: &DockState) {
    if st.layer_shell_ok {
        return;
    }
    let cfg = effective_config(st);
    let frame = compute_frame(&cfg, &st.theme, None, 0.0, None);
    let len = (frame.dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0).ceil() as i32;
    let thick = compute_total_thickness(st).ceil() as i32;

    let (w, h) = if st.config.position.is_vertical() {
        (thick, len)
    } else {
        (len, thick)
    };
    dock_window.set_default_size(w, h);
    dock_window.set_size_request(w, h);
}


fn detect_active_de() -> String {
    for var in ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"] {
        if let Ok(val) = std::env::var(var) {
            let low = val.to_ascii_lowercase();
            if !low.trim().is_empty() {
                if low.contains("xfce") {
                    return "xfce".to_string();
                }
                if low.contains("kde") || low.contains("plasma") {
                    return "kde".to_string();
                }
                return low;
            }
        }
    }
    "default".to_string()
}

fn read_gtk_ini_settings(ini_path: &std::path::Path) -> (Option<String>, Option<bool>, Option<String>) {
    let mut found_theme: Option<String> = None;
    let mut found_dark: Option<bool> = None;
    let mut found_icon: Option<String> = None;
    let Ok(content) = std::fs::read_to_string(ini_path) else {
        return (None, None, None);
    };
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "gtk-theme-name" if !val.is_empty() => {
                    found_theme = Some(val.to_string());
                }
                "gtk-application-prefer-dark-theme" => {
                    found_dark = Some(matches!(val.to_ascii_lowercase().as_str(), "1" | "true"));
                }
                "gtk-icon-theme-name" if !val.is_empty() => {
                    found_icon = Some(val.to_string());
                }
                _ => {}
            }
        }
    }
    (found_theme, found_dark, found_icon)
}

fn sync_gtk_theme_from_user_settings() {
    if std::env::var_os("GTK_THEME").is_some() {
        return;
    }
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
        });
    let Some(cfg_dir) = config_dir else {
        return;
    };
    let de = detect_active_de();
    let per_de_ini = cfg_dir.join("planker").join(format!("gtk-{de}.ini"));
    let (mut found_theme, mut found_dark, mut found_icon) = if per_de_ini.is_file() {
        read_gtk_ini_settings(&per_de_ini)
    } else {
        (None, None, None)
    };

    if found_theme.is_none() {
        for rel in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
            let ini_path = cfg_dir.join(rel);
            let (t, d, ic) = read_gtk_ini_settings(&ini_path);
            if t.is_some() {
                found_theme = t;
                found_dark = d.or(found_dark);
                found_icon = ic.or(found_icon);
                break;
            }
        }
    }

    if let Some(t) = found_theme {
        settings.set_gtk_theme_name(Some(&t));
        if let Some(d) = found_dark {
            settings.set_gtk_application_prefer_dark_theme(d);
        }
        if let Some(ref ic) = found_icon {
            settings.set_gtk_icon_theme_name(Some(ic));
        }
        let _ = std::fs::create_dir_all(cfg_dir.join("planker"));
        let mut out = String::from("[Settings]\n");
        out.push_str(&format!("gtk-theme-name={t}\n"));
        if let Some(d) = found_dark {
            out.push_str(&format!("gtk-application-prefer-dark-theme={}\n", if d { 1 } else { 0 }));
        }
        if let Some(ref ic) = found_icon {
            out.push_str(&format!("gtk-icon-theme-name={ic}\n"));
        }
        let _ = std::fs::write(&per_de_ini, out);
    }
}


fn ensure_bundled_app_icon() {
    const PLANKER_SVG: &[u8] = include_bytes!("../../../packaging/icons/hicolor/scalable/apps/planker.svg");
    let data_dir = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
        });
    let Some(base_dir) = data_dir else {
        return;
    };
    let icons_root = base_dir.join("icons");
    let icon_file = icons_root.join("hicolor/scalable/apps/planker.svg");
    if let Some(parent) = icon_file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let need_write = std::fs::read(&icon_file)
        .map(|existing| existing != PLANKER_SVG)
        .unwrap_or(true);
    if need_write {
        let _ = std::fs::write(&icon_file, PLANKER_SVG);
    }
    if let Some(display) = gdk::Display::default() {
        let theme = gtk4::IconTheme::for_display(&display);
        theme.add_search_path(&icons_root);
    }
}

fn build_ui(app: &Application, state: Rc<RefCell<DockState>>) {
    ensure_bundled_app_icon();
    gtk4::Window::set_default_icon_name("planker");
    sync_gtk_theme_from_user_settings();
    let provider = CssProvider::new();
    apply_css(&provider, dock_window_css());

    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    // --- Жёсткая изоляция путей -------------------------------------------------
    // 1) is_wayland  — тип сессии (env)
    // 2) layer_shell_ok — реальная поддержка протокола
    // Smart Overlay / Autohide / trigger живут ТОЛЬКО при layer_shell_ok.
    // Всё остальное (тема, иконки, отрисовка) общее и не зависит от этих флагов.
    let is_wayland = session_is_wayland();
    let layer_shell_ok = layer_shell_is_available();
    {
        let mut st = state.borrow_mut();
        st.is_wayland = is_wayland;
        st.layer_shell_ok = layer_shell_ok;
    }
    let debug_logs_init = state.borrow().config.debug_logs;
    if debug_logs_init {
        log_runtime_diagnostics(is_wayland, layer_shell_ok);
    }

    let dock_window = ApplicationWindow::builder()
        .application(app)
        .title("planker")
        .icon_name("planker")
        .decorated(false)
        .build();
    dock_window.add_css_class("dock-window");

    let pos = state.borrow().config.position;
    if layer_shell_ok {
        // --- Wayland path: layer-shell surface ---
        setup_wayland_layer_shell(&dock_window, "planker", pos);
    } else {
        // --- X11 / no-layer-shell path ---
        setup_x11_frameless(&dock_window);
    }

    let trigger_window = ApplicationWindow::builder()
        .application(app)
        .title("planker-edge-trigger")
        .icon_name("planker")
        .decorated(false)
        .build();
    // Отдельный класс: почти невидимый, но с input hit-test (см. dock_window_css).
    trigger_window.add_css_class("planker-trigger");
    if layer_shell_ok {
        // «Призрачный» док: всегда Overlay на всём крае, ловит курсор поверх окон.
        trigger_window.init_layer_shell();
        trigger_window.set_namespace("planker-trigger");
        trigger_window.set_exclusive_zone(0);
        configure_trigger_anchors(&trigger_window, pos);
        trigger_window.set_layer(Layer::Overlay);
    } else {
        // На X11 / без layer-shell trigger не нужен: док всегда видим.
        setup_x11_frameless(&trigger_window);
        trigger_window.set_visible(false);
    }

    let trigger_area = DrawingArea::new();
    trigger_area.set_hexpand(true);
    trigger_area.set_vexpand(true);
    trigger_window.set_child(Some(&trigger_area));

    let area = DrawingArea::new();
    dock_window.set_child(Some(&area));

    apply_layer_state(&dock_window, &trigger_window, &state.borrow());

    // KDE Wayland: встроенный адаптер KWin. JS-код находится в бинарнике,
    // Planker сам загружает его через KWin D-Bus API и принимает только
    // состояние настоящего fullscreen активного окна.
    let kwin_guard_slot = Rc::new(RefCell::new(None));
    if is_wayland && is_kde_session() {
        let state_kwin = state.clone();
        let dock_kwin = dock_window.clone();
        let trigger_kwin = trigger_window.clone();
        let area_kwin = area.clone();
        match kwin_fullscreen::KWinFullscreenGuard::start(move |active| {
            let popover_to_close = {
                let mut st = state_kwin.borrow_mut();
                st.kwin_fullscreen_active = active;
                if active && st.config.suppress_in_fullscreen {
                    st.hovered = false;
                    st.target_pointer_along = None;
                    st.smooth_pointer_along = None;
                    st.raised_over_windows = false;
                    st.menu_open = false;
                }
                debug_log(
                    st.config.debug_logs,
                    &format!("KWin fullscreen state changed: active={active}, suppress={}", st.config.suppress_in_fullscreen),
                );
                if active && st.config.suppress_in_fullscreen {
                    st.folder_popover.clone()
                } else {
                    None
                }
            };
            if let Some(popover) = popover_to_close {
                popover.popdown();
            }
            let st = state_kwin.borrow();
            apply_layer_state(&dock_kwin, &trigger_kwin, &st);
            drop(st);
            ensure_tick(&area_kwin, &dock_kwin, &trigger_kwin, &state_kwin);
            area_kwin.queue_draw();
        }) {
            Ok(guard) => {
                eprintln!("planker: embedded KWin fullscreen adapter enabled");
                *kwin_guard_slot.borrow_mut() = Some(guard);
            }
            Err(error) => {
                eprintln!("planker: KWin fullscreen adapter unavailable: {error}");
            }
        }
    }
    let guard_on_shutdown = kwin_guard_slot.clone();
    app.connect_shutdown(move |_| {
        guard_on_shutdown.borrow_mut().take();
    });

    update_window_and_area_size(&dock_window, &trigger_window, &area, &trigger_area, &state.borrow());

    // Обработчик наведения: и на DrawingArea, и на само окно trigger.
    let raise_from_trigger = Rc::new({
        let st_trig = state.clone();
        let dock_win_trig = dock_window.clone();
        let trig_win_trig = trigger_window.clone();
        let area_trig = area.clone();
        move || {
            {
                let mut st = st_trig.borrow_mut();
                if st.config.suppress_in_fullscreen && st.kwin_fullscreen_active {
                    return;
                }
                debug_log(
                    st.config.debug_logs,
                    &format!(
                        "trigger enter (layer_shell_ok={}, hide_mode={:?}, visible={})",
                        st.layer_shell_ok,
                        st.config.hide_mode,
                        trig_win_trig.is_visible()
                    ),
                );
                st.hovered = true;
                st.last_pointer_motion = Instant::now();
                st.raised_over_windows = true;
                apply_layer_state(&dock_win_trig, &trig_win_trig, &st);
            }
            ensure_tick(&area_trig, &dock_win_trig, &trig_win_trig, &st_trig);
            area_trig.queue_draw();
        }
    });
    let leave_from_trigger = Rc::new({
        let st_tl = state.clone();
        let dock_win_tl = dock_window.clone();
        let trig_win_tl = trigger_window.clone();
        let area_tl = area.clone();
        move || {
            let Ok(mut st) = st_tl.try_borrow_mut() else {
                let st_d = st_tl.clone();
                let dw_d = dock_win_tl.clone();
                let tw_d = trig_win_tl.clone();
                let ar_d = area_tl.clone();
                glib::idle_add_local_once(move || {
                    if let Ok(mut st2) = st_d.try_borrow_mut() {
                        if st2.active_drag.is_none() && st2.last_pointer_motion.elapsed().as_millis() >= 250 {
                            st2.hovered = false;
                        }
                    }
                    ensure_tick(&ar_d, &dw_d, &tw_d, &st_d);
                });
                return;
            };
            if st.active_drag.is_none() && st.last_pointer_motion.elapsed().as_millis() >= 250 {
                st.hovered = false;
            }
            drop(st);
            ensure_tick(&area_tl, &dock_win_tl, &trig_win_tl, &st_tl);
        }
    });
    {
        let raise_e = raise_from_trigger.clone();
        let raise_m = raise_from_trigger.clone();
        let leave_t = leave_from_trigger.clone();
        let trigger_motion = EventControllerMotion::new();
        trigger_motion.connect_enter(move |_, _, _| raise_e());
        trigger_motion.connect_motion(move |_, _, _| raise_m());
        trigger_motion.connect_leave(move |_| leave_t());
        trigger_area.add_controller(trigger_motion);
    }
    {
        let raise_e = raise_from_trigger.clone();
        let raise_m = raise_from_trigger;
        let leave_t = leave_from_trigger;
        let trigger_win_motion = EventControllerMotion::new();
        trigger_win_motion.connect_enter(move |_, _, _| raise_e());
        trigger_win_motion.connect_motion(move |_, _, _| raise_m());
        trigger_win_motion.connect_leave(move |_| leave_t());
        trigger_window.add_controller(trigger_win_motion);
    }

    // Контроллер на dock_window объявляем раньше motion на area, чтобы
    // обработчик leave на area мог проверять dock_motion.contains_pointer().
    let dock_motion = EventControllerMotion::new();

    let motion = EventControllerMotion::new();
    {
        let state_enter = state.clone();
        let dock_win_enter = dock_window.clone();
        let trig_win_enter = trigger_window.clone();
        let area_enter = area.clone();
        motion.connect_enter(move |_, x, y| {
            {
                let mut st = state_enter.borrow_mut();
                let is_vert = st.config.position.is_vertical();
                let visible_config = effective_config(&st);
                let frame = compute_frame(
                    &visible_config,
                    &st.theme,
                    st.smooth_pointer_along,
                    st.zoom_strength,
                    st.preview_insert_at,
                );
                let along = pointer_to_along(&area_enter, is_vert, frame.dock_length, x, y);
                st.target_pointer_along = Some(along);
                if st.smooth_pointer_along.is_none() {
                    st.smooth_pointer_along = Some(along);
                }
                st.hovered = true;
                st.last_pointer_motion = Instant::now();
                if !st.raised_over_windows {
                    st.raised_over_windows = true;
                    apply_layer_state(&dock_win_enter, &trig_win_enter, &st);
                }
            }
            ensure_tick(&area_enter, &dock_win_enter, &trig_win_enter, &state_enter);
        });
    }
    {
        let state_move = state.clone();
        let dock_win_move = dock_window.clone();
        let trig_win_move = trigger_window.clone();
        let area_move = area.clone();
        motion.connect_motion(move |_, x, y| {
            {
                let mut st = state_move.borrow_mut();
                let is_vert = st.config.position.is_vertical();
                let visible_config = effective_config(&st);
                let frame = compute_frame(
                    &visible_config,
                    &st.theme,
                    st.smooth_pointer_along,
                    st.zoom_strength,
                    st.preview_insert_at,
                );
                let along = pointer_to_along(&area_move, is_vert, frame.dock_length, x, y);
                st.target_pointer_along = Some(along);
                if st.smooth_pointer_along.is_none() {
                    st.smooth_pointer_along = Some(along);
                }
                st.hovered = true;
                st.last_pointer_motion = Instant::now();
                if !st.raised_over_windows {
                    st.raised_over_windows = true;
                    apply_layer_state(&dock_win_move, &trig_win_move, &st);
                }
            }
            ensure_tick(&area_move, &dock_win_move, &trig_win_move, &state_move);
        });
    }
    {
        let state_leave = state.clone();
        let dock_win_leave = dock_window.clone();
        let trig_win_leave = trigger_window.clone();
        let area_leave = area.clone();
        let dm_check = dock_motion.clone();
        motion.connect_leave(move |_| {
            if dm_check.contains_pointer() {
                return;
            }
            {
                let mut st = state_leave.borrow_mut();
                if st.active_drag.is_none() {
                    st.target_pointer_along = None;
                    st.hovered = false;
                    st.last_pointer_motion = Instant::now();
                }
            }
            ensure_tick(&area_leave, &dock_win_leave, &trig_win_leave, &state_leave);
        });
    }
    area.add_controller(motion);

    // Контроллер на dock_window: отслеживает реальное нахождение курсора в окне дока.
    // Пока указатель находится внутри dock_window (включая наведение на любую иконку),
    // hovered остаётся true, а при уходе с dock_window сбрасывается в false.
    {
        let st_dm = state.clone();
        let dw_dm = dock_window.clone();
        let tw_dm = trigger_window.clone();
        let ar_dm = area.clone();
        dock_motion.connect_enter(move |_, _, _| {
            {
                let mut st = st_dm.borrow_mut();
                st.hovered = true;
                st.last_pointer_motion = Instant::now();
                if !st.raised_over_windows {
                    st.raised_over_windows = true;
                    apply_layer_state(&dw_dm, &tw_dm, &st);
                }
            }
            ensure_tick(&ar_dm, &dw_dm, &tw_dm, &st_dm);
        });
    }
    {
        let st_dmov = state.clone();
        let dw_dmov = dock_window.clone();
        let tw_dmov = trigger_window.clone();
        let ar_dmov = area.clone();
        dock_motion.connect_motion(move |_, _, _| {
            {
                let mut st = st_dmov.borrow_mut();
                st.hovered = true;
                st.last_pointer_motion = Instant::now();
                if !st.raised_over_windows {
                    st.raised_over_windows = true;
                    apply_layer_state(&dw_dmov, &tw_dmov, &st);
                }
            }
            ensure_tick(&ar_dmov, &dw_dmov, &tw_dmov, &st_dmov);
        });
    }
    {
        let st_dl = state.clone();
        let dw_dl = dock_window.clone();
        let tw_dl = trigger_window.clone();
        let ar_dl = area.clone();
        dock_motion.connect_leave(move |_| {
            {
                let mut st = st_dl.borrow_mut();
                if st.active_drag.is_none() {
                    st.target_pointer_along = None;
                    st.hovered = false;
                    st.last_pointer_motion = Instant::now();
                }
            }
            ensure_tick(&ar_dl, &dw_dl, &tw_dl, &st_dl);
        });
    }
    dock_window.add_controller(dock_motion.clone());

    setup_external_drop(&dock_window, &trigger_window, &area, &trigger_area, state.clone());
    setup_item_drag_and_click(&dock_window, &trigger_window, &area, &trigger_area, state.clone());
    setup_context_menu(&dock_window, &trigger_window, &trigger_area, &area, app, state.clone());

    // Первичный скан: индикаторы у закреплённых + опционально незакреплённые.
    {
        let mut st = state.borrow_mut();
        let show_tray = st.config.show_tray_as_running;
        let _ = refresh_running_flags(&mut st.config.items, show_tray);
        st.transient_running = if st.config.show_unpinned_running {
            discover_unpinned_running(&st.config.items)
        } else {
            Vec::new()
        };
        st.last_running_scan = Instant::now();
    }
    update_window_and_area_size(&dock_window, &trigger_window, &area, &trigger_area, &state.borrow());

    {
        let state_draw = state.clone();
        area.set_draw_func(move |_, cr, width, height| {
            let mut st = state_draw.borrow_mut();
            draw_dock(cr, width as f64, height as f64, &mut st);
        });
    }

    ensure_tick(&area, &dock_window, &trigger_window, &state);

    // Safety-таймер авто-скрытия. Защищает от «зависания» дока поверх окон:
    // если поверх дока открывается приложение, захватывающее pointer
    // (браузер, полноэкранное окно), GTK не всегда доносит событие leave до
    // EventControllerMotion. Тогда hovered остаётся true и target_hide = 0 —
    // док не скрывается, а анимационный tick уже остановился (ControlFlow::Break),
    // поэтому сам себя не вылечит. Здесь, независимо от tick'а, мы проверяем:
    // если курсор не проявлял активности дольше grace-периода, считаем leave
    // потерянным и принудительно сбрасываем hovered, запуская скрытие.
    {
        let st_guard = state.clone();
        let area_guard = area.clone();
        let dw_guard = dock_window.clone();
        let tw_guard = trigger_window.clone();
        // Проверяем фактическое положение указателя относительно всего окна
        // дока, а не только время последнего motion-события. На Wayland курсор
        // может неподвижно стоять над панелью, и тогда motion-события не приходят.
        let dock_motion_guard = dock_motion.clone();
        glib::timeout_add_local(Duration::from_millis(250), move || {
            const AUTOHIDE_GRACE_MS: u128 = 900;
            let mut armed_tick = false;
            let pointer_over_dock = dock_motion_guard.contains_pointer();
            {
                let mut st = st_guard.borrow_mut();
                // Если указатель действительно находится над окном панели,
                // удерживаем hover независимо от времени без движения мыши.
                // Это не даёт safety-таймеру скрыть док прямо под курсором.
                if st.layer_shell_ok && pointer_over_dock {
                    if !st.hovered {
                        st.hovered = true;
                        armed_tick = true;
                    }
                } else if st.layer_shell_ok
                    && st.hovered
                    && st.active_drag.is_none()
                    && !st.menu_open
                    && st.last_pointer_motion.elapsed().as_millis() >= AUTOHIDE_GRACE_MS
                {
                    // На Wayland GTK иногда теряет leave при перехвате pointer
                    // другим окном. Сбрасываем hover только если курсор уже
                    // действительно покинул окно дока.
                    st.hovered = false;
                    st.target_pointer_along = None;
                    armed_tick = true;
                }
            }
            if armed_tick {
                ensure_tick(&area_guard, &dw_guard, &tw_guard, &st_guard);
                area_guard.queue_draw();
            }
            glib::ControlFlow::Continue
        });
    }

    trigger_window.present();
    dock_window.present();
    // present() maps both GTK surfaces; immediately re-apply the guard in
    // case KWin reported an already-fullscreen active window during startup.
    apply_layer_state(&dock_window, &trigger_window, &state.borrow());
    update_window_and_area_size(&dock_window, &trigger_window, &area, &trigger_area, &state.borrow());
    // X11 / no-layer-shell: после map выставляем размер и пытаемся прижать к краю.
    if !state.borrow().layer_shell_ok {
        position_x11_dock(&dock_window, &state.borrow());
        #[cfg(feature = "x11")]
        x11_init_and_sync(&dock_window, &state);
    } else {
        debug_log(
            state.borrow().config.debug_logs,
            &format!(
                "after present: trigger visible={} default_size≈{:?}x{:?} dock visible={}",
                trigger_window.is_visible(),
                trigger_window.default_width(),
                trigger_window.default_height(),
                dock_window.is_visible()
            ),
        );
        // Input-region после map; вешаем connect_layout на surface сразу и повторяем
        // проверку после configure KWin (150ms / 400ms), чтобы триггер был готов с старта.
        ensure_trigger_input_region(&trigger_window);
        if let Some(surface) = trigger_window.surface() {
            let tw_lay = trigger_window.clone();
            surface.connect_layout(move |_, _, _| {
                ensure_trigger_input_region(&tw_lay);
            });
        }
        for delay_ms in [50_u64, 150_u64, 400_u64] {
            let tw = trigger_window.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(delay_ms), move || {
                ensure_trigger_input_region(&tw);
                if let Some(surface) = tw.surface() {
                    let tw2 = tw.clone();
                    surface.connect_layout(move |_, _, _| {
                        ensure_trigger_input_region(&tw2);
                    });
                }
            });
        }
    }
}

fn configure_anchors_for_position(win: &ApplicationWindow, pos: DockPosition) {
    for edge in [Edge::Bottom, Edge::Top, Edge::Left, Edge::Right] {
        win.set_anchor(edge, false);
        win.set_margin(edge, 0);
    }
    match pos {
        DockPosition::Bottom => {
            win.set_anchor(Edge::Bottom, true);
            win.set_anchor(Edge::Left, true);
            win.set_anchor(Edge::Right, true);
        }
        DockPosition::Top => {
            win.set_anchor(Edge::Top, true);
            win.set_anchor(Edge::Left, true);
            win.set_anchor(Edge::Right, true);
        }
        DockPosition::Left => {
            win.set_anchor(Edge::Left, true);
            win.set_anchor(Edge::Top, true);
            win.set_anchor(Edge::Bottom, true);
        }
        DockPosition::Right => {
            win.set_anchor(Edge::Right, true);
            win.set_anchor(Edge::Top, true);
            win.set_anchor(Edge::Bottom, true);
        }
    }
    win.set_exclusive_zone(0);
}

/// Trigger растягиваем на весь край экрана (left+right или top+bottom),
/// иначе на KWin узкая полоска по центру/слева часто не получает pointer enter.
fn configure_trigger_anchors(win: &ApplicationWindow, pos: DockPosition) {
    for edge in [Edge::Bottom, Edge::Top, Edge::Left, Edge::Right] {
        win.set_anchor(edge, false);
        win.set_margin(edge, 0);
    }
    match pos {
        DockPosition::Bottom => {
            win.set_anchor(Edge::Bottom, true);
            win.set_anchor(Edge::Left, true);
            win.set_anchor(Edge::Right, true);
        }
        DockPosition::Top => {
            win.set_anchor(Edge::Top, true);
            win.set_anchor(Edge::Left, true);
            win.set_anchor(Edge::Right, true);
        }
        DockPosition::Left => {
            win.set_anchor(Edge::Left, true);
            win.set_anchor(Edge::Top, true);
            win.set_anchor(Edge::Bottom, true);
        }
        DockPosition::Right => {
            win.set_anchor(Edge::Right, true);
            win.set_anchor(Edge::Top, true);
            win.set_anchor(Edge::Bottom, true);
        }
    }
    win.set_exclusive_zone(0);
}

fn pointer_to_along(
    area: &DrawingArea,
    is_vertical: bool,
    dock_length: f64,
    x: f64,
    y: f64,
) -> f64 {
    let raw = if is_vertical { y } else { x };
    let alloc_span = if is_vertical {
        let h = area.height() as f64;
        if h > 1.0 {
            h
        } else {
            dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0
        }
    } else {
        let w = area.width() as f64;
        if w > 1.0 {
            w
        } else {
            dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0
        }
    };
    let start_along = (alloc_span - dock_length) * 0.5;
    raw - start_along
}

/// Возвращает индекс ближайшей к указателю иконки в пределах её hitbox.
/// При перекрытии областей увеличенных соседних иконок побеждает ближайшая.
fn hit_test_item(frame: &DockFrame, along: f64) -> Option<usize> {
    let last_idx = frame.items.len().checked_sub(1)?;
    frame
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.is_separator)
        .filter_map(|(index, item)| {
            let half = (frame.base_icon_size * item.scale) * 0.52;
            let in_bounds = if index == 0 {
                along <= item.center_along + half && along >= item.center_along - half * 1.35
            } else if index == last_idx {
                along >= item.center_along - half && along <= item.center_along + half * 1.35
            } else {
                (along - item.center_along).abs() <= half
            };
            let distance = (along - item.center_along).abs();
            in_bounds.then_some((index, distance))
        })
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(index, _)| index)
}

/// Прямоугольник иконки с заданным индексом в координатах DrawingArea
/// (родителя popover'а). Нужен для set_pointing_to, чтобы контекстное
/// меню «росло» из кликнутой иконки, а не из центра дока.
///
/// `center_along` в frame — это координата вдоль оси дока, отсчитываемая
/// от его начала (theme.padding). Переводим её в координаты DrawingArea:
/// док отцентрирован, начало = (alloc_span - dock_length) / 2.
fn item_rect_in_area(
    area: &DrawingArea,
    frame: &DockFrame,
    item_index: usize,
) -> Option<gdk::Rectangle> {
    let item = frame.items.get(item_index)?;
    if item.is_separator {
        return None;
    }
    let is_vertical = frame.position.is_vertical();
    let icon_px = (frame.base_icon_size * item.scale).max(8.0);

    let alloc_along = if is_vertical {
        area.height() as f64
    } else {
        area.width() as f64
    };
    let alloc_cross = if is_vertical {
        area.width() as f64
    } else {
        area.height() as f64
    };
    let start_along = (alloc_along - frame.dock_length) * 0.5;
    let center_along_area = start_along + item.center_along;

    let (rect_x, rect_y, rect_w, rect_h) = if is_vertical {
        // Вертикальный док: along = y, cross = x
        let cy = center_along_area;
        let cx = alloc_cross * 0.5;
        (cx - icon_px * 0.5, cy - icon_px * 0.5, icon_px, icon_px)
    } else {
        // Горизонтальный док: along = x, cross = y
        let cx = center_along_area;
        let cy = alloc_cross * 0.5;
        (cx - icon_px * 0.5, cy - icon_px * 0.5, icon_px, icon_px)
    };

    Some(gdk::Rectangle::new(
        rect_x.round() as i32,
        rect_y.round() as i32,
        rect_w.round() as i32,
        rect_h.round() as i32,
    ))
}

fn setup_item_drag_and_click(
    dock_window: &ApplicationWindow,
    trigger_window: &ApplicationWindow,
    area: &DrawingArea,
    trigger_area: &DrawingArea,
    state: Rc<RefCell<DockState>>,
) {
    let drag = GestureDrag::new();
    drag.set_button(1);

    {
        let st_begin = state.clone();
        let area_b = area.clone();
        let dw_b = dock_window.clone();
        let tw_b = trigger_window.clone();
        drag.connect_drag_begin(move |_, start_x, start_y| {
            {
                let mut st = st_begin.borrow_mut();
                let visible_config = effective_config(&st);
                let frame = compute_frame(
                    &visible_config,
                    &st.theme,
                    st.smooth_pointer_along,
                    st.zoom_strength,
                    st.preview_insert_at,
                );
                let along = pointer_to_along(
                    &area_b,
                    st.config.position.is_vertical(),
                    frame.dock_length,
                    start_x,
                    start_y,
                );

                // При увеличении hitbox соседних иконок могут пересекаться.
                // Выбираем ближайший центр, а не первый элемент списка:
                // иначе предыдущая иконка перехватывает клик по следующей.
                let hit = hit_test_item(&frame, along);

                if let Some(idx) = hit {
                    st.preview_insert_at = None;
                    st.active_drag = Some(ActiveDrag {
                        item_index: idx,
                        start_x,
                        start_y,
                        current_x: start_x,
                        current_y: start_y,
                        moved: false,
                        outside_dock: false,
                    });
                }
            }
            ensure_tick(&area_b, &dw_b, &tw_b, &st_begin);
        });
    }

    {
        let st_upd = state.clone();
        let area_u = area.clone();
        let dw_u = dock_window.clone();
        let tw_u = trigger_window.clone();
        drag.connect_drag_update(move |_, offset_x, offset_y| {
            {
                let mut st = st_upd.borrow_mut();
                let pos = st.config.position;
                let total_thick = compute_total_thickness(&st);
                let drag_pull_out_span = st.config.icon_size * 1.4;

                if let Some(ref mut d) = st.active_drag {
                    d.current_x = d.start_x + offset_x;
                    d.current_y = d.start_y + offset_y;
                    if offset_x.hypot(offset_y) > 7.0 {
                        d.moved = true;
                    }

                    d.outside_dock = match pos {
                        DockPosition::Bottom => d.current_y < total_thick - drag_pull_out_span,
                        DockPosition::Top => d.current_y > drag_pull_out_span,
                        DockPosition::Left => d.current_x > drag_pull_out_span,
                        DockPosition::Right => d.current_x < total_thick - drag_pull_out_span,
                    };
                }
                // Для закреплённых иконок вычисляем слот в раскладке без
                // перетаскиваемого элемента. compute_frame затем анимирует щель,
                // раздвигая соседние значки по мере движения мыши.
                let drag_info = st.active_drag.as_ref().and_then(|d| {
                    if d.moved && d.item_index < st.config.items.len() && !d.outside_dock {
                        Some((d.item_index, if pos.is_vertical() { d.current_y } else { d.current_x }))
                    } else { None }
                });
                if let Some((source_idx, pointer_px)) = drag_info {
                    let mut layout = st.config.clone();
                    layout.items.remove(source_idx);
                    let frame = compute_frame(&layout, &st.theme, None, 0.0, None);
                    let along = pointer_px - (SIDE_MARGIN + ZOOM_LENGTH_PAD);
                    let insert_at = frame.items.iter().take_while(|item| item.center_along < along).count();
                    st.preview_insert_at = Some(insert_at.min(layout.items.len()));
                } else if st.active_drag.is_none() || st.active_drag.as_ref().map(|d| d.outside_dock).unwrap_or(false) {
                    st.preview_insert_at = None;
                }
            }
            ensure_tick(&area_u, &dw_u, &tw_u, &st_upd);
        });
    }

    {
        let st_end = state.clone();
        let dock_win_end = dock_window.clone();
        let trig_win_end = trigger_window.clone();
        let area_end = area.clone();
        let trig_end = trigger_area.clone();
        drag.connect_drag_end(move |_, _, _| {
            let mut item_to_launch: Option<DockItem> = None;
            let mut open_folder_id: Option<String> = None;
            let mut need_resize = false;
            // Какой docklet активирован кликом ("trash" / "battery") —
            // обрабатываем вне borrow_mut, чтобы не держать borrow при вызове
            // системных функций (open_trash, popover).
            let mut docklet_action: Option<String> = None;
            let mut docklet_pos: Option<(f64, f64)> = None;

            {
                let mut st = st_end.borrow_mut();
                if let Some(d) = st.active_drag.take() {
                    if !d.moved {
                        // Клик без движения
                        let visible_items = effective_config(&st).items;
                        if let Some(item) = visible_items.get(d.item_index) {
                            if item.is_docklet() {
                                docklet_action = Some(item.docklet.clone());
                                docklet_pos = Some((d.current_x, d.current_y));
                            } else if item.is_folder {
                                open_folder_id = Some(item.id.clone());
                            } else if !item.is_separator {
                                item_to_launch = Some(item.clone());
                                st.launch_bounce = Some((item.id.clone(), Instant::now()));
                                if let Some(it) = st.config.items.iter_mut().find(|it| it.id == item.id) {
                                    it.running = true;
                                }
                            }
                        }
                    } else if d.item_index >= st.config.items.len() {
                        // Временные (незакреплённые) элементы можно открыть и закрепить,
                        // но нельзя переставлять или удалять перетаскиванием до закрепления.
                    } else if d.outside_dock {
                        // Вынос за пределы — запускаем fade-out, потом удаляем
                        if d.item_index < st.config.items.len() {
                            let item = st.config.items.remove(d.item_index);
                            st.removing = Some(RemovingItem {
                                item,
                                start: Instant::now(),
                                x: d.current_x,
                                y: d.current_y,
                            });
                            let _ = st.config.save(&st.config_path);
                            st.target_pointer_along = None;
                            need_resize = true;
                        }
                    } else {
                        // Перестановка или создание папки. Индексы считаются
                        // относительно списка без перетаскиваемой иконки.
                        let mut layout = st.config.clone();
                        let dragged = st.config.items[d.item_index].clone();
                        layout.items.remove(d.item_index);
                        let frame = compute_frame(&layout, &st.theme, None, 0.0, None);
                        let drop_along = if st.config.position.is_vertical() {
                            d.current_y - (SIDE_MARGIN + ZOOM_LENGTH_PAD)
                        } else {
                            d.current_x - (SIDE_MARGIN + ZOOM_LENGTH_PAD)
                        };
                        let insert_at = st.preview_insert_at.unwrap_or_else(|| {
                            frame.items.iter().take_while(|item| item.center_along < drop_along).count()
                        }).min(layout.items.len());

                        // Автоматическое создание/наполнение папок при перетаскивании
                        // одной иконки на другую (как в macOS: drop app → app).
                        // Папка создаётся только при явном попадании почти в центр
                        // другой иконки; обычный проход между значками — перестановка.
                        {
                            let folder_target = frame.items.iter().enumerate()
                                .filter(|(_, item)| !item.is_separator)
                                .min_by(|(_, a), (_, b)| {
                                    (a.center_along - drop_along).abs()
                                        .partial_cmp(&(b.center_along - drop_along).abs())
                                        .unwrap_or(std::cmp::Ordering::Equal)
                                })
                                .and_then(|(idx, item)| {
                                    if (item.center_along - drop_along).abs() < frame.base_icon_size * 0.22 {
                                        Some(idx)
                                    } else { None }
                                });

                            if let Some(target_pos) = folder_target {
                                let original_target = target_pos + if target_pos >= d.item_index { 1 } else { 0 };
                                let mut target = st.config.items[original_target].clone();
                                if target.is_folder {
                                    target.children.push(dragged);
                                    st.config.items.remove(d.item_index);
                                    // После remove(d.item_index) индекс цели
                                    // смещается, если перетаскиваемая иконка
                                    // стояла левее цели. Скорректируем — иначе
                                    // папка-цель запишется на чужое место.
                                    let adjusted = if original_target > d.item_index { original_target - 1 } else { original_target };
                                    st.config.items[adjusted] = target;
                                } else {
                                    let folder_id = format!("folder-{}", std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH).map(|t| t.as_millis()).unwrap_or(0));
                                    let folder_view = st.config.default_folder_view;
                                    let mut folder = DockItem::new_folder(
                                        folder_id,
                                        format!("{} + {}", target.name, dragged.name),
                                        vec![target, dragged],
                                    );
                                    folder.folder_view = folder_view;
                                    st.config.items.remove(d.item_index);
                                    let adjusted = if original_target > d.item_index { original_target - 1 } else { original_target };
                                    st.config.items[adjusted] = folder;
                                }
                                need_resize = true;
                            } else {
                                st.config.items.remove(d.item_index);
                                st.config.items.insert(insert_at, dragged);
                            }
                        }
                        let _ = st.config.save(&st.config_path);
                    }
                }
                st.preview_insert_at = None;
                if need_resize {
                    update_window_and_area_size(&dock_win_end, &trig_win_end, &area_end, &trig_end, &st);
                }
            }

            ensure_tick(&area_end, &dock_win_end, &trig_win_end, &st_end);
            area_end.queue_draw();

            if let Some(item) = item_to_launch {
                smart_launch(&item);
            }
            if let Some(fid) = open_folder_id {
                // Открываем Grid/Fan-popover папки, привязанный к её иконке.
                open_folder_popover(&area_end, &dock_win_end, &trig_win_end, &st_end, &fid);
            }
            if let Some(kind) = docklet_action {
                handle_docklet_click(&kind, &area_end, &st_end, docklet_pos);
            }
        });
    }

    area.add_controller(drag);
}

fn setup_external_drop(
    dock_window: &ApplicationWindow,
    trigger_window: &ApplicationWindow,
    area: &DrawingArea,
    trigger_area: &DrawingArea,
    state: Rc<RefCell<DockState>>,
) {
    let drop_target = DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    let st_drop = state.clone();
    let dock_win_drop = dock_window.clone();
    let trig_win_drop = trigger_window.clone();
    let area_drop = area.clone();
    let trig_drop = trigger_area.clone();

    // Motion — показываем щель в месте будущего вставки
    {
        let st_m = state.clone();
        let area_m = area.clone();
        drop_target.connect_motion(move |_, x, y| {
            let mut st = st_m.borrow_mut();
            let frame = compute_frame(&st.config, &st.theme, None, 0.0, None);
            let along = if st.config.position.is_vertical() {
                y - (SIDE_MARGIN + ZOOM_LENGTH_PAD)
            } else {
                x - (SIDE_MARGIN + ZOOM_LENGTH_PAD)
            };
            // Та же логика, что и в drop: перед первым элементом правее курсора.
            let mut best_idx = frame.items.len();
            for (i, fi) in frame.items.iter().enumerate() {
                if along < fi.center_along {
                    best_idx = i;
                    break;
                }
            }
            st.preview_insert_at = Some(best_idx.min(st.config.items.len()));
            area_m.queue_draw();
            gdk::DragAction::COPY
        });
    }

    {
        let st_l = state.clone();
        let area_l = area.clone();
        drop_target.connect_leave(move |_| {
            let mut st = st_l.borrow_mut();
            st.preview_insert_at = None;
            area_l.queue_draw();
        });
    }

    drop_target.connect_drop(move |_, value, x, y| {
        let Ok(file) = value.get::<gio::File>() else {
            return false;
        };
        let mut added = false;
        {
            let mut st = st_drop.borrow_mut();
            // leave часто приходит раньше drop и обнуляет preview_insert_at,
            // поэтому индекс ВСЕГДА считаем по координатам самого события drop.
            let frame = compute_frame(&st.config, &st.theme, None, 0.0, None);
            let along = if st.config.position.is_vertical() {
                y - (SIDE_MARGIN + ZOOM_LENGTH_PAD)
            } else {
                x - (SIDE_MARGIN + ZOOM_LENGTH_PAD)
            };

            // Вставляем перед первым элементом, чей центр правее курсора.
            // Если курсор правее всех — в конец.
            let insert_at = frame.items.iter().position(|fi| along < fi.center_along)
                .unwrap_or(frame.items.len());
            st.preview_insert_at = None;

            if let Some(path) = file.path() {
                if let Some(item) = dock_item_from_dropped_path(&path) {
                    let idx = insert_at.min(st.config.items.len());
                    st.config.items.insert(idx, item);
                    added = true;
                    eprintln!(
                        "planker: drop at along={along:.1} → insert_at={idx} (items now {})",
                        st.config.items.len()
                    );
                }
            }
            if added {
                let _ = st.config.save(&st.config_path);
                update_window_and_area_size(&dock_win_drop, &trig_win_drop, &area_drop, &trig_drop, &st);
            }
        }
        if added {
            area_drop.queue_draw();
        }
        added
    });

    area.add_controller(drop_target);
}

fn position_to_edge(pos: DockPosition) -> Edge {
    match pos {
        DockPosition::Bottom => Edge::Bottom,
        DockPosition::Top => Edge::Top,
        DockPosition::Left => Edge::Left,
        DockPosition::Right => Edge::Right,
    }
}

fn apply_layer_state(
    dock_window: &ApplicationWindow,
    trigger_window: &ApplicationWindow,
    st: &DockState,
) {
    // Полноэкранный режим — абсолютный запрет вызова панели: скрываем оба
    // GTK surface, включая невидимую краевую область перехвата курсора.
    // Максимизация сюда не попадает: KWin передаёт только Window.fullScreen.
    if st.config.suppress_in_fullscreen && st.kwin_fullscreen_active {
        if dock_window.is_visible() {
            dock_window.set_visible(false);
        }
        if trigger_window.is_visible() {
            trigger_window.set_visible(false);
        }
        return;
    }
    if !dock_window.is_visible() {
        dock_window.set_visible(true);
    }

    // Изоляция: layer-shell API вызываем ТОЛЬКО при layer_shell_ok.
    // На X11 / Wayland без протокола — док всегда видим, trigger скрыт.
    if !st.layer_shell_ok {
        trigger_window.set_visible(false);
        return;
    }

    // Фиксируем боковые/поперечные margins в 0 перед сменой слоя, чтобы KWin
    // не сохранял остаточный горизонтальный/вертикальный сдвиг при переходе на Overlay.
    let active_edge = position_to_edge(st.config.position);
    if st.config.position.is_vertical() {
        dock_window.set_margin(Edge::Top, 0);
        dock_window.set_margin(Edge::Bottom, 0);
    } else {
        dock_window.set_margin(Edge::Left, 0);
        dock_window.set_margin(Edge::Right, 0);
    }
    let hide_px = if st.config.hide_mode == HideMode::Autohide {
        -(st.hidden_offset * (st.config.icon_size + st.theme.padding + 6.0)) as i32
    } else {
        0
    };
    dock_window.set_margin(active_edge, hide_px);

    // По протоколу fullscreen обычно на слое Top. Чтобы док всплывал
    // поверх полноэкранных окон на KWin, raised → Overlay, не Top.
    let layer = match st.config.hide_mode {
        HideMode::AlwaysOnTop => Layer::Overlay,
        HideMode::Autohide => Layer::Top,
        HideMode::SmartOverlay => {
            if st.raised_over_windows
                || st.hovered
                || st.menu_open
                || st.active_drag.is_some()
                {
                    Layer::Overlay
                } else {
                    Layer::Bottom
                }
        }
    };
    debug_log(
        st.config.debug_logs,
        &format!(
            "apply_layer_state → {:?} (raised={}, hovered={}, menu={}, hide_mode={:?})",
                 layer,
                 st.raised_over_windows,
                 st.hovered,
                 st.menu_open,
                 st.config.hide_mode
        ),
    );
    dock_window.set_layer(layer);

    let trigger_active = matches!(
        st.config.hide_mode,
        HideMode::SmartOverlay | HideMode::Autohide
    ) && !st.raised_over_windows
    && !st.hovered
    && !st.menu_open
    && st.active_drag.is_none();
    if trigger_window.is_visible() != trigger_active {
        trigger_window.set_visible(trigger_active);
    }
    // Trigger на Overlay — иначе над fullscreen курсор не попадёт в полоску.
    if trigger_active {
        trigger_window.set_layer(Layer::Overlay);
        ensure_trigger_input_region(trigger_window);
    }
}

fn update_window_and_area_size(
    dock_window: &ApplicationWindow,
    trigger_window: &ApplicationWindow,
    area: &DrawingArea,
    trigger_area: &DrawingArea,
    st: &DockState,
) {
    let cfg = effective_config(st);
    let frame = compute_frame(&cfg, &st.theme, None, 0.0, None);
    let len = (frame.dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0).ceil() as i32;
    let thick = compute_total_thickness(st).ceil() as i32;

    // Толщина trigger: 8px; при layer-shell растянут на весь край якорями.
    const TRIGGER_PX: i32 = 14;
    // Запрашиваем размер текущего монитора, чтобы trigger_window сразу при первом map
    // имел полную длину экрана (в KWin layer-shell default_size=1x14 до первого layout
    // мапит surface 1px в левом углу, из-за чего первый вызов срабатывал только в углу).
    let (mon_w, mon_h) = gdk::Display::default()
        .and_then(|d| d.monitors().item(0))
        .and_then(|o| o.downcast::<gdk::Monitor>().ok())
        .map(|m| (m.geometry().width().max(len), m.geometry().height().max(len)))
        .unwrap_or((len.max(1920), len.max(1080)));

    if st.config.position.is_vertical() {
        area.set_halign(gtk4::Align::Fill);
        area.set_valign(gtk4::Align::Center);
        area.set_content_width(thick);
        area.set_content_height(len);
        area.set_size_request(thick, len);
        let dock_len = if st.layer_shell_ok { mon_h } else { len };
        dock_window.set_default_size(thick, dock_len);
        let trig_len = if st.layer_shell_ok { mon_h } else { len };
        trigger_area.set_content_width(TRIGGER_PX);
        trigger_area.set_content_height(trig_len);
        trigger_area.set_size_request(TRIGGER_PX, trig_len);
        trigger_window.set_default_size(TRIGGER_PX, trig_len);
    } else {
        area.set_halign(gtk4::Align::Center);
        area.set_valign(gtk4::Align::Fill);
        area.set_content_width(len);
        area.set_content_height(thick);
        area.set_size_request(len, thick);
        let dock_len = if st.layer_shell_ok { mon_w } else { len };
        dock_window.set_default_size(dock_len, thick);
        let trig_len = if st.layer_shell_ok { mon_w } else { len };
        trigger_area.set_content_width(trig_len);
        trigger_area.set_content_height(TRIGGER_PX);
        trigger_area.set_size_request(trig_len, TRIGGER_PX);
        trigger_window.set_default_size(trig_len, TRIGGER_PX);
    }
    area.queue_resize();
    trigger_area.queue_resize();
    if st.layer_shell_ok && trigger_window.is_visible() {
        ensure_trigger_input_region(trigger_window);
    }
}

fn get_or_load_icon_surface<'a>(
    cache: &'a mut HashMap<String, Option<cairo::ImageSurface>>,
    icon_name: &str,
) -> Option<&'a cairo::ImageSurface> {
    if !cache.contains_key(icon_name) {
        let loaded = load_icon_surface_once(icon_name);
        cache.insert(icon_name.to_string(), loaded);
    }
    cache.get(icon_name).and_then(|opt| opt.as_ref())
}

fn expand_icon_path(icon: &str) -> String {
    // Разрешаем ~/... в HOME; абсолютные/относительные пути оставляем как есть.
    if let Some(rest) = icon.strip_prefix('~') {
        if let Some(home) = std::env::var_os("HOME") {
            return format!("{}{}", home.to_string_lossy(), rest);
        }
    }
    icon.to_string()
}

fn pixbuf_to_surface(pixbuf: &gdk::gdk_pixbuf::Pixbuf) -> Option<cairo::ImageSurface> {
    let surface = cairo::ImageSurface::create(
        cairo::Format::ARgb32,
        pixbuf.width(),
        pixbuf.height(),
    )
    .ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    cr.set_source_pixbuf(pixbuf, 0.0, 0.0);
    cr.paint().ok()?;
    Some(surface)
}

fn load_pixbuf_from_file(path: &std::path::Path) -> Option<gdk::gdk_pixbuf::Pixbuf> {
    gdk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, ICON_CACHE_PX, ICON_CACHE_PX, true).ok()
}

/// Резервный декодер для форматов, которые не поддерживает gdk-pixbuf в данной
/// системе (типичный случай — .ico без ICO-лоадера). Декодирует файл крейтом
/// `image`, пережимает в PNG in-memory и грузит через Pixbuf::from_stream.
fn load_image_crate_surface(path: &std::path::Path) -> Option<cairo::ImageSurface> {
    let img = image::open(path).ok()?;
    let mut png = std::io::Cursor::new(Vec::<u8>::new());
    img.write_to(&mut png, image::ImageFormat::Png).ok()?;
    let bytes = png.into_inner();
    let gbytes = glib::Bytes::from_owned(bytes);
    let stream = gio::MemoryInputStream::from_bytes(&gbytes);
    let pixbuf =
        gdk::gdk_pixbuf::Pixbuf::from_stream(&stream, None::<&gio::Cancellable>).ok()?;
    pixbuf_to_surface(&pixbuf)
}

fn load_themed_icon(name: &str) -> Option<cairo::ImageSurface> {
    // Имя в IconTheme. has_icon() — чтобы не получить image-missing (GTK4
    // возвращает именно его, когда имени нет в теме). В оригинальном Plank
    // (DrawingService.load_icon) image-missing вообще не рисуется: даётся
    // цепочка кандидатов [name, ..., DEFAULT_ICON], и первый найденный выигрывает.
    let display = gdk::Display::default()?;
    let theme = gtk4::IconTheme::for_display(&display);
    if !theme.has_icon(name) {
        return None;
    }
    let paintable = theme.lookup_icon(
        name,
        &[],
        ICON_CACHE_PX,
        1,
        TextDirection::None,
        gtk4::IconLookupFlags::empty(),
    );
    let file = paintable.file()?;
    let path = file.path()?;
    if let Some(pb) = load_pixbuf_from_file(&path) {
        return pixbuf_to_surface(&pb);
    }
    // Формат, который не поддерживает gdk-pixbuf (ico/icns/...) — пробуем image.
    load_image_crate_surface(&path)
}

/// Plank-трюк: если имя заканчивается на расширение картинки (.png/.svg/...),
/// попробовать имя без него (firefox.png -> firefox). Расширения-не-картинки
/// (как .desktop в «com.ayugram.desktop») не трогаем.
fn strip_icon_extension(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    const EXTS: [&str; 6] = [".png", ".svg", ".xpm", ".ico", ".jpg", ".jpeg"];
    for ext in EXTS.iter() {
        if lower.ends_with(ext) {
            return Some(name[..name.len() - ext.len()].to_string());
        }
    }
    None
}

/// Если IconTheme не всплыл имя (GTK4 иначе сканирует пути, чем GTK3), поищем
/// файл `<name>.{png,svg,xpm,ico}` в стандартных каталогах иконок вручную.
fn search_icon_file(name: &str) -> Option<std::path::PathBuf> {
    const EXTS: [&str; 4] = ["png", "svg", "xpm", "ico"];
    const HICOLOR: [&str; 8] = [
        "scalable/apps",
        "256x256/apps",
        "128x128/apps",
        "96x96/apps",
        "64x64/apps",
        "48x48/apps",
        "32x32/apps",
        "22x22/apps",
    ];
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dh) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(std::path::PathBuf::from(&dh).join("icons"));
    } else if let Some(home) = std::env::var_os("HOME") {
        let h = std::path::PathBuf::from(home);
        dirs.push(h.join(".local/share/icons"));
        dirs.push(h.join(".icons"));
    }
    let sys: Vec<std::path::PathBuf> = std::env::var_os("XDG_DATA_DIRS")
        .map(|s| std::env::split_paths(&s).collect())
        .unwrap_or_else(|| vec![std::path::PathBuf::from("/usr/share")]);
    for d in &sys {
        dirs.push(d.join("icons"));
        dirs.push(d.join("pixmaps"));
    }

    for dir in &dirs {
        for ext in EXTS.iter() {
            let cand = dir.join(format!("{}.{}", name, ext));
            if cand.is_file() {
                return Some(cand);
            }
        }
        // hicolor-подкаталоги (только для каталогов *icons).
        if dir.ends_with("icons") {
            for sub in HICOLOR.iter() {
                for ext in EXTS.iter() {
                    let cand = dir
                        .join("hicolor")
                        .join(sub)
                        .join(format!("{}.{}", name, ext));
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
    }
    None
}

fn load_icon_surface_once(icon_value: &str) -> Option<cairo::ImageSurface> {
    // Разрешение иконки по схеме оригинального Plank (DrawingService.load_icon):
    //   Tier 1   — путь/URI/~/ (try_get_icon_file);
    //   Tier 2   — имя в IconTheme (has_icon + lookup_icon);
    //   Tier 2b  — имя с расширением картинки -> без него (firefox.png -> firefox);
    //   Tier 2c  — файл в стандартных каталогах иконок (если GTK4 IconTheme
    //              не всплыл имя так же, как GTK3);
    //   Tier 3   — дефолт application-x-executable (есть почти в любой теме),
    //              а не image-missing.

    // Tier 1.
    let expanded = expand_icon_path(icon_value);
    let as_path = std::path::Path::new(&expanded);
    if as_path.is_file() {
        if let Some(pb) = load_pixbuf_from_file(as_path) {
            return pixbuf_to_surface(&pb);
        }
        if let Some(surf) = load_image_crate_surface(as_path) {
            return Some(surf);
        }
    }

    // Tier 2.
    if let Some(surf) = load_themed_icon(icon_value) {
        return Some(surf);
    }

    // Tier 2b.
    if let Some(stripped) = strip_icon_extension(icon_value) {
        if let Some(surf) = load_themed_icon(&stripped) {
            return Some(surf);
        }
    }

    // Tier 2c.
    if let Some(path) = search_icon_file(icon_value) {
        if let Some(pb) = load_pixbuf_from_file(&path) {
            return pixbuf_to_surface(&pb);
        }
        if let Some(surf) = load_image_crate_surface(&path) {
            return Some(surf);
        }
    }

    // Tier 3 — дефолт.
    load_themed_icon("application-x-executable")
}

/// Смещение иконки при подпрыгивании в момент запуска (px, вдоль оси lift —
/// «от края экрана»). Возвращает None, когда анимация закончилась.
fn bounce_offset_px(start: &Instant, base_size: f64) -> Option<f64> {
    let elapsed = start.elapsed().as_millis();
    if elapsed >= BOUNCE_MS {
        return None;
    }
    let phase = elapsed as f64 / BOUNCE_MS as f64; // 0..1
    let amp = base_size * 0.30; // «немного подпрыгивает»
    let n = 2.0_f64; // два затухающих подпрыгивания
    let decay = 1.0 - phase;
    Some(amp * (phase * PI * n).sin().abs() * decay)
}

fn draw_dock(cr: &cairo::Context, width: f64, height: f64, st: &mut DockState) {
    let mut cfg = effective_config(st);
    // Во время внутреннего перетаскивания убираем исходный элемент из раскладки:
    // его место занимает анимируемая щель preview_insert_at. Сама иконка
    // рисуется отдельно под курсором ниже.
    let dragging_pinned = st.active_drag.as_ref()
        .filter(|d| d.moved && d.item_index < st.config.items.len())
        .map(|d| d.item_index);
    if let Some(idx) = dragging_pinned {
        if idx < cfg.items.len() {
            cfg.items.remove(idx);
        }
    }
    let mut frame = compute_frame(
                    &cfg,
                    &st.theme,
                    st.smooth_pointer_along,
                    st.zoom_strength,
                    st.preview_insert_at,
                );
    let is_vert = st.config.position.is_vertical();

    // Подпрыгивание иконки при запуске: добавляем смещение к lift_offset
    // (lift уже направлен «от края экрана», так что подпрыгивание выглядит
    // естественно для любого положения дока).
    let bounce_expired = if let Some((bid, start)) = st.launch_bounce.as_ref() {
        match bounce_offset_px(start, frame.base_icon_size) {
            Some(off) => {
                if let Some(idx) = st.config.items.iter().position(|i| i.id.as_str() == bid.as_str()) {
                    if let Some(it) = frame.items.get_mut(idx) {
                        it.lift_offset += off;
                    }
                }
                false
            }
            None => true,
        }
    } else {
        false
    };
    if bounce_expired {
        st.launch_bounce = None;
    }

    let start_along = (if is_vert { height } else { width } - frame.dock_length) * 0.5;

    let (bg_x, bg_y, bg_w, bg_h) = match st.config.position {
        DockPosition::Bottom => (
            start_along,
            height - frame.dock_thickness,
            frame.dock_length,
            frame.dock_thickness,
        ),
        DockPosition::Top => (start_along, 0.0, frame.dock_length, frame.dock_thickness),
        DockPosition::Left => (0.0, start_along, frame.dock_thickness, frame.dock_length),
        DockPosition::Right => (
            width - frame.dock_thickness,
            start_along,
            frame.dock_thickness,
            frame.dock_length,
        ),
    };

    let radius = st.theme.top_roundness.max(st.theme.bottom_roundness);
    rounded_rect(cr, bg_x, bg_y, bg_w, bg_h, radius);

    let grad = if is_vert {
        cairo::LinearGradient::new(bg_x, bg_y, bg_x + bg_w, bg_y)
    } else {
        cairo::LinearGradient::new(bg_x, bg_y, bg_x, bg_y + bg_h)
    };
    let (r1, g1, b1, a1) = st.theme.fill_start_color.to_f64_rgba();
    let (r2, g2, b2, a2) = st.theme.fill_end_color.to_f64_rgba();
    grad.add_color_stop_rgba(0.0, r1, g1, b1, a1);
    grad.add_color_stop_rgba(1.0, r2, g2, b2, a2);
    let _ = cr.set_source(&grad);
    let _ = cr.fill_preserve();

    if st.theme.line_width > 0.0 {
        let (sr, sg, sb, sa) = st.theme.stroke_color.to_f64_rgba();
        cr.set_source_rgba(sr, sg, sb, sa);
        cr.set_line_width(st.theme.line_width);
        let _ = cr.stroke();
    } else {
        cr.new_path();
    }

    for item in frame.items.iter() {
        let is_being_dragged = false;

        let along = start_along + item.center_along;
        if item.is_separator {
            let (sr, sg, sb, sa) = st.theme.stroke_color.to_f64_rgba();
            cr.set_source_rgba(sr, sg, sb, (sa * 1.4).min(1.0));
            cr.set_line_width(1.5);
            if is_vert {
                cr.move_to(bg_x + st.theme.padding, along);
                cr.line_to(bg_x + bg_w - st.theme.padding, along);
            } else {
                cr.move_to(along, bg_y + st.theme.padding);
                cr.line_to(along, bg_y + bg_h - st.theme.padding);
            }
            let _ = cr.stroke();
            continue;
        }

        let size = frame.base_icon_size * item.scale;
        let (mut cx, mut cy) = match st.config.position {
            DockPosition::Bottom => (
                along,
                height
                    - st.theme.padding
                    - st.theme.indicator_size
                    - 3.0
                    - size * 0.5
                    - item.lift_offset,
            ),
            DockPosition::Top => (
                along,
                st.theme.padding + st.theme.indicator_size + 3.0 + size * 0.5 + item.lift_offset,
            ),
            DockPosition::Left => (
                st.theme.padding + st.theme.indicator_size + 3.0 + size * 0.5 + item.lift_offset,
                along,
            ),
            DockPosition::Right => (
                width
                    - st.theme.padding
                    - st.theme.indicator_size
                    - 3.0
                    - size * 0.5
                    - item.lift_offset,
                along,
            ),
        };

        let mut alpha = 1.0;
        if is_being_dragged {
            if let Some(ref d) = st.active_drag {
                cx = d.current_x;
                cy = d.current_y;
                alpha = if d.outside_dock { 0.45 } else { 0.85 };
            }
        }

        // Без круга/свечения при наведении — только масштаб и подъём, как в оригинальном Plank.
        if item.docklet == "trash" {
            // Корзина: иконка зависит от состояния (пустая user-trash /
            // заполненная user-trash-full). При смене состояния — cross-fade
            // между двумя иконками. Имена standard freedesktop, есть в
            // Adwaita/Breeze/Papirus и большинстве тем.
            let ix = cx - size * 0.5;
            let iy = cy - size * 0.5;
            let full_icon = "user-trash-full";
            let empty_icon = "user-trash";
            if let Some(ref anim) = st.trash_anim {
                let p = anim.progress();
                draw_cached_icon(cr, &mut st.icon_cache, &anim.from_icon, ix, iy, size, alpha * (1.0 - p));
                draw_cached_icon(cr, &mut st.icon_cache, &anim.to_icon, ix, iy, size, alpha * p);
            } else {
                let icon = if st.trash_full { full_icon } else { empty_icon };
                draw_cached_icon(cr, &mut st.icon_cache, icon, ix, iy, size, alpha);
            }
        } else if item.is_folder {
            // Папка в стиле macOS: полупрозрачный «стеклянный» скруглённый квадрат,
            // внутри — миниатюры иконок до 4 дочерних приложений в сетке 2×2.
            // FrameItem не несёт children — берём их из config.items по source_index.
            let folder_item = st.config.items
                .get(item.source_index)
                .filter(|d| d.is_folder);
            let children: &[DockItem] = folder_item
                .map(|d| d.children.as_slice())
                .unwrap_or(&[]);
            // Подсветка, если именно эта папка сейчас открыта (popover активен).
            let is_open = st.open_folder_id.as_deref()
                == folder_item.map(|d| d.id.as_str());
            draw_folder_icon(
                cr,
                &mut st.icon_cache,
                &st.theme,
                children,
                cx,
                cy,
                size,
                alpha,
                is_open,
            );
        } else {
            draw_cached_icon(
                cr,
                &mut st.icon_cache,
                &item.icon,
                cx - size * 0.5,
                cy - size * 0.5,
                size,
                alpha,
            );
        }

        // Индикатор запущенного приложения — как в оригинальном Plank:
        // маленькая точка (или короткая полоска) у края дока, без обводок вокруг иконки.
        if !is_being_dragged && item.running {
            // Приглушённый светлый/тёмный цвет в зависимости от темы; fallback — мягкий белый.
            let (br, bg, bb, ba) = st.theme.badge_color.to_f64_rgba();
            let use_theme = ba > 0.05;
            if use_theme {
                cr.set_source_rgba(br, bg, bb, 0.92);
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.78);
            }

            match st.config.indicator_style {
                IndicatorStyle::Circle => {
                    // Классическая точка снизу (как на скриншоте Plank Reloaded)
                    let radius = (st.theme.indicator_size * 0.35).clamp(2.0, 4.5);
                    let gap = 2.0;
                    let (ix, iy) = match st.config.position {
                        DockPosition::Bottom => (along, height - radius - gap),
                        DockPosition::Top => (along, radius + gap),
                        DockPosition::Left => (radius + gap, along),
                        DockPosition::Right => (width - radius - gap, along),
                    };
                    cr.arc(ix, iy, radius, 0.0, 2.0 * PI);
                    let _ = cr.fill();
                }
                IndicatorStyle::Underline => {
                    // Короткая полоска у края
                    let thickness = (st.theme.indicator_size * 0.35).clamp(2.0, 3.5);
                    let half_len = (size * 0.22).max(5.0);
                    match st.config.position {
                        DockPosition::Bottom => {
                            let y = height - thickness - 1.5;
                            rounded_rect(cr, along - half_len, y, half_len * 2.0, thickness, thickness * 0.5);
                        }
                        DockPosition::Top => {
                            rounded_rect(cr, along - half_len, 1.5, half_len * 2.0, thickness, thickness * 0.5);
                        }
                        DockPosition::Left => {
                            rounded_rect(cr, 1.5, along - half_len, thickness, half_len * 2.0, thickness * 0.5);
                        }
                        DockPosition::Right => {
                            let x = width - thickness - 1.5;
                            rounded_rect(cr, x, along - half_len, thickness, half_len * 2.0, thickness * 0.5);
                        }
                    }
                    let _ = cr.fill();
                }
            }
        }

        // Папки не показывают индикатор запущенного приложения — их «индикатор»
        // это само наличие миниатюр внутри стеклянного квадрата (см. draw_folder_icon).

        // Название приложения над иконкой при наведении (как в macOS Dock);
        // при открытии меню скрывается, чтобы не накладывалось на меню.
        let is_hovered_item = st.hovered
            && !st.menu_open
            && st.smooth_pointer_along.and_then(|al| hit_test_item(&frame, al)) == Some(item.source_index);
        if !is_being_dragged
            && is_hovered_item
            && !item.is_separator
            && matches!(st.config.position, DockPosition::Bottom | DockPosition::Top)
        {
            let eff = effective_config(st);
            let name = eff.items.get(item.source_index).map(|it| {
                match it.docklet.as_str() {
                    "trash" => tr(TextKey::TrashName).to_string(),
                    "battery" => tr(TextKey::BatteryName).to_string(),
                    _ => it.name.clone(),
                }
            });
            if let Some(n) = name {
                let icon_top = cy - size * 0.5;
                let max_w = (size * 1.8 + 24.0).max(110.0);
                draw_app_name(cr, cx, icon_top, &n, alpha, max_w);
            }
        }
    }

    // Перетаскиваемая иконка рисуется поверх раскладки, не занимая старую ячейку.
    if let Some(d) = st.active_drag.as_ref().filter(|d| d.moved && d.item_index < st.config.items.len()) {
        let dragged = &st.config.items[d.item_index];
        if !dragged.is_separator {
            let size = frame.base_icon_size;
            draw_cached_icon(
                cr,
                &mut st.icon_cache,
                &dragged.icon,
                d.current_x - size * 0.5,
                d.current_y - size * 0.5,
                size,
                if d.outside_dock { 0.45 } else { 0.9 },
            );
        }
    }

    // Растворяющаяся иконка после выноса
    if let Some(ref rem) = st.removing {
        let t = rem.start.elapsed().as_secs_f64() / 0.28;
        let alpha = (1.0 - t).clamp(0.0, 1.0);
        let scale = 1.0 - t * 0.35;
        let size = st.config.icon_size * scale;
        draw_cached_icon(
            cr,
            &mut st.icon_cache,
            &rem.item.icon,
            rem.x - size * 0.5,
            rem.y - size * 0.5,
            size,
            alpha,
        );
    }
}

/// Рисует иконку папки в стиле macOS: полупрозрачный «стеклянный» скруглённый
/// квадрат, внутри — миниатюры иконок до 4 дочерних приложений в сетке 2×2.
/// `(cx, cy)` — центр иконки, `size` — её полный размер (как у обычной иконки).
/// `is_open` — подсветка «открытой» папки: более яркое стекло и обводка,
/// как у macOS Stack в развёрнутом состоянии.
/// Цвета стекла/обводки берутся из активной темы (`theme`), чтобы папка была
/// одного оттенка с панелью дока.
fn draw_folder_icon(
    cr: &cairo::Context,
    cache: &mut HashMap<String, Option<cairo::ImageSurface>>,
    theme: &PlankTheme,
    children: &[DockItem],
    cx: f64,
    cy: f64,
    size: f64,
    alpha: f64,
    is_open: bool,
) {
    // Стеклянный фон: скруглённый квадрат с лёгким blur-подобным затемнением.
    // Цвета — из темы дока (fill_start как тон стекла, stroke — рамка).
    // У открытой папки стекло ярче (как развёрнутый macOS Stack).
    let x = cx - size * 0.5;
    let y = cy - size * 0.5;
    let r = size * 0.26;
    let (fr, fg, fb, fa, sr, sg, sb, sa) = theme.folder_icon_glass_colors();
    let fill_a = (if is_open { 0.95 } else { 0.55 } * fa) * alpha;
    let stroke_a = (if is_open { 1.0 } else { 0.9 } * sa) * alpha;
    let stroke_w = if is_open { size * 0.05 } else { size * 0.035 };
    let _ = cr.save();
    rounded_rect(cr, x, y, size, size, r);
    cr.set_source_rgba(fr, fg, fb, fill_a);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(sr, sg, sb, stroke_a);
    cr.set_line_width(stroke_w);
    let _ = cr.stroke();
    // Тонкая внутренняя подсветка сверху (как бликующая стеклянная плитка).
    rounded_rect(cr, x, y, size, size * 0.5, r);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.08 * alpha);
    let _ = cr.fill();
    let _ = cr.restore();

    // Миниатюры: до 4 дочерних иконок в сетке 2×2 с отступами.
    let count = children.len().min(4);
    if count == 0 {
        // Пустая папка — рисуем generic folder-иконку по центру.
        draw_cached_icon(cr, cache, "folder", x, y, size, alpha * 0.9);
        return;
    }
    let pad = size * 0.16;
    let gap = size * 0.06;
    let cell = (size - pad * 2.0 - gap) / 2.0;
    for i in 0..count {
        let (gx, gy) = (i % 2, i / 2);
        let ix = x + pad + gx as f64 * (cell + gap);
        let iy = y + pad + gy as f64 * (cell + gap);
        // Миниатюра чуть меньше ячейки, со скруглением и подложкой.
        let _ = cr.save();
        rounded_rect(cr, ix, iy, cell, cell, cell * 0.22);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.18 * alpha);
        let _ = cr.fill();
        let _ = cr.restore();
        draw_cached_icon(cr, cache, &children[i].icon, ix, iy, cell, alpha);
    }
}

fn draw_cached_icon(
    cr: &cairo::Context,
    cache: &mut HashMap<String, Option<cairo::ImageSurface>>,
    icon_name: &str,
    x: f64,
    y: f64,
    size: f64,
    alpha: f64,
) {
    if let Some(surface) = get_or_load_icon_surface(cache, icon_name) {
        let sw = surface.width() as f64;
        let sh = surface.height() as f64;
        if sw > 0.0 && sh > 0.0 {
            let _ = cr.save();
            cr.translate(x, y);
            cr.scale(size / sw, size / sh);
            let _ = cr.set_source_surface(surface, 0.0, 0.0);
            cr.source().set_filter(cairo::Filter::Bilinear);
            let _ = cr.paint_with_alpha(alpha);
            let _ = cr.restore();
            return;
        }
    }

    rounded_rect(cr, x, y, size, size, size * 0.22);
    cr.set_source_rgba(0.28, 0.56, 0.96, 0.92 * alpha);
    let _ = cr.fill();
}

/// Рисует название приложения под иконкой (когда включён show_app_names).
/// `cx` — центр иконки по горизонтали, `icon_bottom` — низ иконки (y),
/// `name` — имя для отрисовки, `alpha` — прозрачность (как у иконки),
/// `max_width` — ширина, в которую вписываемся; длинные имена обрезаются «…».
///
/// Текст — белый полупрозрачный, мелкий (10px), без фона — как подписи в
/// macOS Launchpad/Finder. Учитывает вертикальную ориентацию дока: для
/// вертикального дока подпись рисуется сбоку (повёрнутая), но для простоты
/// здесь только горизонтальный случай — вертикальный док подписи не показывает.
fn draw_app_name(
    cr: &cairo::Context,
    cx: f64,
    icon_top: f64,
    name: &str,
    alpha: f64,
    max_width: f64,
) {
    if name.is_empty() {
        return;
    }
    let _ = cr.save();
    cr.select_font_face("Noto Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(11.0);
    let display = truncate_to_width(cr, name, max_width);
    let (tw, th, xb, yb) = match cr.text_extents(&display) {
        Ok(e) => (e.width(), e.height(), e.x_bearing(), e.y_bearing()),
        Err(_) => (0.0, 11.0, 0.0, -10.0),
    };
    let pad_x = 8.0;
    let pad_y = 4.0;
    let box_w = tw + pad_x * 2.0;
    let box_h = th.max(11.0) + pad_y * 2.0;
    let box_x = cx - box_w * 0.5;
    let box_y = (icon_top - box_h - 6.0).max(2.0);
    rounded_rect(cr, box_x, box_y, box_w, box_h, 6.0);
    cr.set_source_rgba(0.10, 0.12, 0.16, 0.86 * alpha);
    let _ = cr.fill();

    let tx = box_x + pad_x - xb;
    let ty = box_y + pad_y - yb;
    cr.move_to(tx, ty);
    cr.set_source_rgba(0.97, 0.98, 1.0, 0.96 * alpha);
    let _ = cr.show_text(&display);
    let _ = cr.restore();
}

/// Обрезает строку до заданной ширины (px), добавляя «…» в конце если не влезает.
fn truncate_to_width(cr: &cairo::Context, s: &str, max_width: f64) -> String {
    // Ширина строки в px; text_extents → Result, ширина — метод width().
    let width_of = |t: &str| cr.text_extents(t).map(|e| e.width()).unwrap_or(0.0);
    if width_of(s) <= max_width {
        return s.to_string();
    }
    let mut lo = 1usize;
    let mut hi = s.chars().count();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let candidate: String = s.chars().take(mid).collect::<String>() + "…";
        if width_of(&candidate) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    s.chars().take(lo).collect::<String>() + "…"
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

fn make_setting_row(caption: &str, widget: &impl IsA<gtk4::Widget>) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    let lbl = Label::new(Some(caption));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    row.append(&lbl);
    row.append(widget);
    row
}

fn open_gtk_settings_window(
    dock_window: &ApplicationWindow,
    trigger_window: &ApplicationWindow,
    trigger_area: &DrawingArea,
    area: &DrawingArea,
    app: &Application,
    state: Rc<RefCell<DockState>>,
) {
    {
        let st = state.borrow();
        if let Some(ref existing) = st.settings_window {
            existing.present();
            return;
        }
    }

    let win = Window::builder()
        .application(app)
        .title(tr(TextKey::SettingsTitle))
        .icon_name("planker")
        .default_width(420)
        .default_height(290)
        .decorated(true)
        .resizable(false)
        .build();
    win.set_size_request(420, 280);
    win.add_css_class("planker-settings-win");
    {
        let st_act = state.clone();
        let dock_w = dock_window.clone();
        let trig_w = trigger_window.clone();
        let area_c = area.clone();
        win.connect_is_active_notify(move |_| {
            let st = st_act.borrow();
            apply_layer_state(&dock_w, &trig_w, &st);
            area_c.queue_draw();
        });
    }

    {
        let st_close = state.clone();
        let dock_w = dock_window.clone();
        let trig_w = trigger_window.clone();
        let area_c = area.clone();
        win.connect_close_request(move |_| {
            {
                let mut st = st_close.borrow_mut();
                st.settings_window = None;
                // После закрытия настроек возвращаем нормальное поведение Smart Overlay:
                // док снова может уходить под окна.
                st.raised_over_windows = false;
                st.menu_open = false;
                apply_layer_state(&dock_w, &trig_w, &st);
            }
            ensure_tick(&area_c, &dock_w, &trig_w, &st_close);
            area_c.queue_draw();
            glib::Propagation::Proceed
        });
    }

    let outer = GtkBox::new(Orientation::Vertical, 6);
    outer.set_margin_top(10);
    outer.set_margin_bottom(10);
    outer.set_margin_start(10);
    outer.set_margin_end(10);

    let stack = Stack::new();
    stack.set_vexpand(true);
    stack.set_vhomogeneous(false);
    stack.set_hhomogeneous(false);
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    stack.set_transition_duration(120);

    let switcher = StackSwitcher::new();
    switcher.set_stack(Some(&stack));
    switcher.set_halign(gtk4::Align::Center);
    outer.append(&switcher);

    let page_general = GtkBox::new(Orientation::Vertical, 6);
    page_general.add_css_class("settings-card");

    // Размер панели (== размер иконок; как в оригинальном Plank — 16..128, default 48).
    let size_adj = Adjustment::new(state.borrow().config.icon_size, 16.0, 128.0, 1.0, 8.0, 0.0);
    let size_scale = Scale::new(Orientation::Horizontal, Some(&size_adj));
    size_scale.set_hexpand(true);
    size_scale.set_draw_value(false);
    size_scale.set_digits(0);
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ta = trigger_area.clone();
        let ar = area.clone();
        size_scale.connect_value_changed(move |s| {
            {
                let mut st = st_c.borrow_mut();
                st.config.icon_size = s.value().round();
                let _ = st.config.save(&st.config_path);
                update_window_and_area_size(&dw, &tw, &ar, &ta, &st);
            }
            ar.queue_draw();
        });
    }
    page_general.append(&make_setting_row(tr(TextKey::PanelSize), &size_scale));

    let mode_combo = ComboBoxText::new();
    mode_combo.append(Some("smart-overlay"), tr(TextKey::HideSmartOverlay));
    mode_combo.append(Some("autohide"), tr(TextKey::HideAutohide));
    mode_combo.append(Some("always-on-top"), tr(TextKey::HideAlwaysOnTop));
    let cur_mode = match state.borrow().config.hide_mode {
        HideMode::SmartOverlay => "smart-overlay",
        HideMode::Autohide => "autohide",
        HideMode::AlwaysOnTop => "always-on-top",
    };
    mode_combo.set_active_id(Some(cur_mode));
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        mode_combo.connect_changed(move |cb| {
            let Some(id) = cb.active_id() else { return; };
            let mode = match id.as_str() {
                "autohide" => HideMode::Autohide,
                "always-on-top" => HideMode::AlwaysOnTop,
                _ => HideMode::SmartOverlay,
            };
            {
                let mut st = st_c.borrow_mut();
                st.config.hide_mode = mode;
                let _ = st.config.save(&st.config_path);
                apply_layer_state(&dw, &tw, &st);
            }
            #[cfg(feature = "x11")]
            x11_sync_layout(&st_c);
        });
    }
    page_general.append(&make_setting_row(tr(TextKey::HideMode), &mode_combo));

    let pos_combo = ComboBoxText::new();
    pos_combo.append(Some("bottom"), tr(TextKey::PosBottom));
    pos_combo.append(Some("top"), tr(TextKey::PosTop));
    pos_combo.append(Some("left"), tr(TextKey::PosLeft));
    pos_combo.append(Some("right"), tr(TextKey::PosRight));
    let cur_pos = match state.borrow().config.position {
        DockPosition::Bottom => "bottom",
        DockPosition::Top => "top",
        DockPosition::Left => "left",
        DockPosition::Right => "right",
    };
    pos_combo.set_active_id(Some(cur_pos));
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ta = trigger_area.clone();
        let ar = area.clone();
        pos_combo.connect_changed(move |cb| {
            let Some(id) = cb.active_id() else { return; };
            let pos = match id.as_str() {
                "top" => DockPosition::Top,
                "left" => DockPosition::Left,
                "right" => DockPosition::Right,
                _ => DockPosition::Bottom,
            };
            {
                let mut st = st_c.borrow_mut();
                st.config.position = pos;
                // Якоря layer-shell — только на Wayland+layer-shell path.
                if st.layer_shell_ok {
                    configure_anchors_for_position(&dw, pos);
                    configure_trigger_anchors(&tw, pos);
                } else {
                    position_x11_dock(&dw, &st);
                }
                let _ = st.config.save(&st.config_path);
                apply_layer_state(&dw, &tw, &st);
                update_window_and_area_size(&dw, &tw, &ar, &ta, &st);
            }
            #[cfg(feature = "x11")]
            x11_sync_layout(&st_c);
            ar.queue_draw();
        });
    }
    page_general.append(&make_setting_row(tr(TextKey::DockPosition), &pos_combo));

    let add_sep_btn = Button::with_label(tr(TextKey::AddSeparator));
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ta = trigger_area.clone();
        let ar = area.clone();
        add_sep_btn.connect_clicked(move |_| {
            {
                let mut st = st_c.borrow_mut();
                let id = format!(
                    "sep-{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                );
                st.config.items.push(DockItem::new_separator(id));
                let _ = st.config.save(&st.config_path);
                update_window_and_area_size(&dw, &tw, &ar, &ta, &st);
            }
            ar.queue_draw();
        });
    }
    page_general.append(&make_setting_row(tr(TextKey::Items), &add_sep_btn));




    let general_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .min_content_height(205)
        .max_content_height(235)
        .propagate_natural_height(false)
        .child(&page_general)
        .build();
    let page_behavior = GtkBox::new(Orientation::Vertical, 6);
    page_behavior.add_css_class("settings-card");

    // Стиль индикатора запущенных приложений
    let ind_combo = ComboBoxText::new();
    ind_combo.append(Some("circle"), tr(TextKey::IndicatorDot));
    ind_combo.append(Some("underline"), tr(TextKey::IndicatorBar));
    let cur_ind = match state.borrow().config.indicator_style {
        IndicatorStyle::Circle => "circle",
        IndicatorStyle::Underline => "underline",
    };
    ind_combo.set_active_id(Some(cur_ind));
    {
        let st_c = state.clone();
        let area_c = area.clone();
        ind_combo.connect_changed(move |cb| {
            let Some(id) = cb.active_id() else { return; };
            let mut st = st_c.borrow_mut();
            st.config.indicator_style = match id.as_str() {
                "underline" => IndicatorStyle::Underline,
                _ => IndicatorStyle::Circle,
            };
            let _ = st.config.save(&st.config_path);
            area_c.queue_draw();
        });
    }
    page_behavior.append(&make_setting_row(tr(TextKey::Indicator), &ind_combo));

    let unpinned_toggle = CheckButton::with_label(tr(TextKey::ShowUnpinnedRunning));
    unpinned_toggle.set_active(state.borrow().config.show_unpinned_running);
    {
        let st_c = state.clone();
        let area_c = area.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ta = trigger_area.clone();
        unpinned_toggle.connect_toggled(move |cb| {
            let mut st = st_c.borrow_mut();
            st.config.show_unpinned_running = cb.is_active();
            if st.config.show_unpinned_running {
                st.transient_running = discover_unpinned_running(&st.config.items);
            } else {
                st.transient_running.clear();
            }
            let _ = st.config.save(&st.config_path);
            update_window_and_area_size(&dw, &tw, &area_c, &ta, &st);
            area_c.queue_draw();
        });
    }
    page_behavior.append(&unpinned_toggle);

    // Трей-приложения: по умолчанию закреплённая иконка горит «запущено»,
    // даже если у программы нет окна (трей/фоновый процесс). Это удобно для
    // добавления таких приложений на док. Галочка отключает это поведение —
    // тогда индикатор горит только при наличии реального окна.
    let tray_toggle = CheckButton::with_label(tr(TextKey::CountTrayAsRunning));
    tray_toggle.set_active(state.borrow().config.show_tray_as_running);
    tray_toggle.set_tooltip_text(Some(tr(TextKey::CountTrayAsRunningTooltip)));
    {
        let st_c = state.clone();
        let area_c = area.clone();
        tray_toggle.connect_toggled(move |cb| {
            let mut st = st_c.borrow_mut();
            st.config.show_tray_as_running = cb.is_active();
            let show_tray = st.config.show_tray_as_running;
            // Немедленно пересчитываем индикаторы у закреплённых иконок,
            // не дожидаясь очередного периодического скана (он раз в 2 с).
            let _ = refresh_running_flags(&mut st.config.items, show_tray);
            let _ = st.config.save(&st.config_path);
            drop(st);
            area_c.queue_draw();
        });
    }
    page_behavior.append(&tray_toggle);

    // Защита от полноэкранных приложений (игры в Wine/Proton, видео, браузер).
    // Вкл. по умолчанию — док не вылезает и не перехватывает мышь, пока активно
    // fullscreen-окно. X11 использует EWMH, KDE Wayland — встроенный KWin-адаптер.
    let fullscreen_toggle = CheckButton::with_label(tr(TextKey::SuppressInFullscreen));
    fullscreen_toggle.set_active(state.borrow().config.suppress_in_fullscreen);
    fullscreen_toggle.set_tooltip_text(Some(tr(TextKey::SuppressInFullscreenTooltip)));
    {
        let st_c = state.clone();
        let dock_c = dock_window.clone();
        let trigger_c = trigger_window.clone();
        fullscreen_toggle.connect_toggled(move |cb| {
            let mut st = st_c.borrow_mut();
            st.config.suppress_in_fullscreen = cb.is_active();
            let _ = st.config.save(&st.config_path);
            apply_layer_state(&dock_c, &trigger_c, &st);
        });
    }
    page_behavior.append(&fullscreen_toggle);

    // Docklet «Корзина» — показывает в конце дока иконку user-trash.
    let trash_toggle = CheckButton::with_label(tr(TextKey::ShowTrash));
    trash_toggle.set_active(state.borrow().config.show_trash);
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ta = trigger_area.clone();
        let ar = area.clone();
        trash_toggle.connect_toggled(move |cb| {
            let mut st = st_c.borrow_mut();
            st.config.show_trash = cb.is_active();
            let _ = st.config.save(&st.config_path);
            update_window_and_area_size(&dw, &tw, &ar, &ta, &st);
            ar.queue_draw();
        });
    }
    page_behavior.append(&trash_toggle);

    // Docklet «Батарея» — показывает иконку заряда (только если батарея есть).
    let battery_toggle = CheckButton::with_label(tr(TextKey::ShowBattery));
    battery_toggle.set_active(state.borrow().config.show_battery);
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ta = trigger_area.clone();
        let ar = area.clone();
        battery_toggle.connect_toggled(move |cb| {
            let mut st = st_c.borrow_mut();
            st.config.show_battery = cb.is_active();
            let _ = st.config.save(&st.config_path);
            update_window_and_area_size(&dw, &tw, &ar, &ta, &st);
            ar.queue_draw();
        });
    }
    page_behavior.append(&battery_toggle);

    // --- Язык интерфейса ---
    // Список поддерживаемых языков. При смене — выставляем активный язык
    // переводов и сохраняем в config. Полная смена применяется при следующем
    // запуске (строки в уже построенном окне Gtk не обновятся на лету), о чём
    // сообщаем через tooltip. Элементы дока (popover/меню) подтянутся сразу.
    let lang_combo = ComboBoxText::new();
    for &l in Lang::all() {
        lang_combo.append(Some(l.code()), l.native_name());
    }
    lang_combo.set_active_id(Some(state.borrow().config.language.code()));
    {
        let st_c = state.clone();
        lang_combo.connect_changed(move |cb| {
            let Some(id) = cb.active_id() else { return; };
            let lang = Lang::from_code(&id);
            set_lang(lang);
            let mut st = st_c.borrow_mut();
            st.config.language = lang;
            let _ = st.config.save(&st.config_path);
        });
    }
    page_behavior.append(&make_setting_row(tr(TextKey::Language), &lang_combo));

    // --- Галочка «Отображать названия приложений» ---
    // Под каждой иконкой рисуется имя приложения (увеличивает высоту панели).
    let names_toggle = CheckButton::with_label(tr(TextKey::ShowAppNames));
    names_toggle.set_tooltip_text(Some(tr(TextKey::ShowAppNamesTooltip)));
    names_toggle.set_active(state.borrow().config.show_app_names);
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ar = area.clone();
        let ta = trigger_area.clone();
        names_toggle.connect_toggled(move |cb| {
            let mut st = st_c.borrow_mut();
            st.config.show_app_names = cb.is_active();
            let _ = st.config.save(&st.config_path);
            update_window_and_area_size(&dw, &tw, &ar, &ta, &st);
            ar.queue_draw();
        });
    }
    page_behavior.append(&names_toggle);

    let behavior_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .min_content_height(185)
        .max_content_height(215)
        .propagate_natural_height(false)
        .child(&page_behavior)
        .build();

    stack.add_titled(&general_scroll, Some("general"), tr(TextKey::TabGeneral));
    stack.add_titled(&behavior_scroll, Some("behavior"), tr(TextKey::TabBehavior));

    let page_zoom = GtkBox::new(Orientation::Vertical, 10);
    page_zoom.add_css_class("settings-card");

    // «Размер иконок» перенесён во вкладку «Общее» («Размер панели», 16..128).

    let zoom_toggle = CheckButton::with_label(tr(TextKey::ZoomOnHover));
    zoom_toggle.set_active(state.borrow().config.zoom_enabled);
    {
        let st_c = state.clone();
        let ar = area.clone();
        zoom_toggle.connect_toggled(move |cb| {
            st_c.borrow_mut().config.zoom_enabled = cb.is_active();
            let st = st_c.borrow();
            let _ = st.config.save(&st.config_path);
            ar.queue_draw();
        });
    }
    page_zoom.append(&zoom_toggle);

    let zoom_adj = Adjustment::new(state.borrow().config.max_zoom_scale, 1.1, 2.2, 0.05, 0.2, 0.0);
    let zoom_scale = Scale::new(Orientation::Horizontal, Some(&zoom_adj));
        zoom_scale.set_hexpand(true);
        zoom_scale.set_draw_value(false);
        zoom_scale.set_digits(2);
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ta = trigger_area.clone();
        let ar = area.clone();
        zoom_scale.connect_value_changed(move |s| {
            {
                let mut st = st_c.borrow_mut();
                st.config.max_zoom_scale = (s.value() * 100.0).round() / 100.0;
                let _ = st.config.save(&st.config_path);
                update_window_and_area_size(&dw, &tw, &ar, &ta, &st);
            }
            ar.queue_draw();
        });
    }
    page_zoom.append(&make_setting_row(tr(TextKey::ZoomScale), &zoom_scale));
    stack.add_titled(&page_zoom, Some("zoom"), tr(TextKey::TabZoom));

    let page_theme = GtkBox::new(Orientation::Vertical, 10);
    page_theme.add_css_class("settings-card");

    let theme_combo = ComboBoxText::new();
    let active_theme = state.borrow().config.theme_name.clone();
    let discovered_themes = discover_themes();
    let mut matched_id = active_theme.clone();
    for tname in &discovered_themes {
        theme_combo.append(Some(tname), tname);
        if tname.eq_ignore_ascii_case(&active_theme) {
            matched_id = tname.clone();
        }
    }
    if !discovered_themes.iter().any(|t| t.eq_ignore_ascii_case(&active_theme)) && !active_theme.trim().is_empty() {
        theme_combo.append(Some(&active_theme), &active_theme);
    }
    theme_combo.set_active_id(Some(&matched_id));
    {
        let st_c = state.clone();
        let dw = dock_window.clone();
        let tw = trigger_window.clone();
        let ta = trigger_area.clone();
        let ar = area.clone();
        theme_combo.connect_changed(move |cb| {
            let Some(chosen) = cb.active_id() else { return; };
            let chosen_str = chosen.to_string();
            {
                let mut st = st_c.borrow_mut();
                st.config.theme_name = chosen_str.clone();
                let mut loaded = resolve_theme_file(&chosen_str)
                    .map(|p| load_dock_theme(&p))
                    .unwrap_or_else(PlankTheme::default);
                loaded.normalize_for_icon_size(st.config.icon_size);
                st.theme = loaded;
                let _ = st.config.save(&st.config_path);
                update_window_and_area_size(&dw, &tw, &ar, &ta, &st);
            }
            ar.queue_draw();
        });
    }
    page_theme.append(&make_setting_row(tr(TextKey::Theme), &theme_combo));


    stack.add_titled(&page_theme, Some("theme"), tr(TextKey::TabTheme));

    // --- Вкладка «Папки» -----------------------------------------------------
    let page_folders = GtkBox::new(Orientation::Vertical, 10);
    page_folders.add_css_class("settings-card");

    // Режим открытия новых папок по умолчанию: квадрат (как macOS Launchpad)
    // или линия/веер (как классический macOS Stack).
    let folder_view_combo = ComboBoxText::new();
    folder_view_combo.append(Some("grid"), tr(TextKey::FolderViewGrid));
    folder_view_combo.append(Some("fan"), tr(TextKey::FolderViewFan));
    let cur_fv = match state.borrow().config.default_folder_view {
        FolderViewMode::Grid => "grid",
        FolderViewMode::Fan => "fan",
    };
    folder_view_combo.set_active_id(Some(cur_fv));
    {
        let st_c = state.clone();
        folder_view_combo.connect_changed(move |cb| {
            let Some(id) = cb.active_id() else { return; };
            let mut st = st_c.borrow_mut();
            st.config.default_folder_view = match id.as_str() {
                "fan" => FolderViewMode::Fan,
                _ => FolderViewMode::Grid,
            };
            let _ = st.config.save(&st.config_path);
        });
    }
    page_folders.append(&make_setting_row(tr(TextKey::OpenNewFoldersAs), &folder_view_combo));

    // Подсказка: как создавать папки.
    let folder_hint = Label::new(Some(tr(TextKey::FolderHint)));
    folder_hint.set_xalign(0.0);
    folder_hint.set_wrap(true);
    folder_hint.set_max_width_chars(46);
    folder_hint.add_css_class("settings-subtitle");
    page_folders.append(&folder_hint);

    // Список существующих папок с возможностью смены режима каждой и удаления.
    let folders_label = Label::new(Some(tr(TextKey::ExistingFolders)));
    folders_label.set_xalign(0.0);
    page_folders.append(&folders_label);

    let folders_list = GtkBox::new(Orientation::Vertical, 6);
    folders_list.set_vexpand(true);
    {
        let st = state.borrow();
        for item in st.config.items.iter().filter(|i| i.is_folder) {
            let row = GtkBox::new(Orientation::Horizontal, 8);

            let name_lbl = Label::new(Some(&item.name));
            name_lbl.set_xalign(0.0);
            name_lbl.set_hexpand(true);
            name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            row.append(&name_lbl);

            let count_lbl = Label::new(Some(&trf(TextKey::FolderAppsCount, &[("n", &item.children.len().to_string())])));
            count_lbl.add_css_class("settings-subtitle");
            row.append(&count_lbl);

            // Переключатель режима именно этой папки.
            let fv_combo = ComboBoxText::new();
            fv_combo.append(Some("grid"), tr(TextKey::FolderViewGridShort));
            fv_combo.append(Some("fan"), tr(TextKey::FolderViewFanShort));
            let cur = match item.folder_view {
                FolderViewMode::Grid => "grid",
                FolderViewMode::Fan => "fan",
            };
            fv_combo.set_active_id(Some(cur));
            let fid_grid = item.id.clone();
            let st_fv = state.clone();
            fv_combo.connect_changed(move |cb| {
                let Some(id) = cb.active_id() else { return; };
                let mut st = st_fv.borrow_mut();
                if let Some(f) = st.config.items.iter_mut().find(|i| i.id == fid_grid) {
                    f.folder_view = match id.as_str() {
                        "fan" => FolderViewMode::Fan,
                        _ => FolderViewMode::Grid,
                    };
                    let _ = st.config.save(&st.config_path);
                }
            });
            row.append(&fv_combo);

            // Кнопка «Распаковать» — вынуть все значки обратно в док.
            let fid_unf = item.id.clone();
            let st_unf = state.clone();
            let dock_w = dock_window.clone();
            let trig_w = trigger_window.clone();
            let ar_unf = area.clone();
            let trig_ar = trigger_area.clone();
            let unf_btn = Button::with_label(tr(TextKey::UnpackFolder));
            unf_btn.add_css_class("destructive-action");
            unf_btn.connect_clicked(move |_| {
                let mut changed = false;
                {
                    let mut st = st_unf.borrow_mut();
                    if let Some(index) = st.config.items.iter().position(|i| i.id == fid_unf && i.is_folder) {
                        let folder = st.config.items.remove(index);
                        for (offset, child) in folder.children.into_iter().enumerate() {
                            st.config.items.insert(index + offset, child);
                        }
                        let _ = st.config.save(&st.config_path);
                        update_window_and_area_size(&dock_w, &trig_w, &ar_unf, &trig_ar, &st);
                        changed = true;
                    }
                }
                if changed { ar_unf.queue_draw(); }
            });
            row.append(&unf_btn);

            folders_list.append(&row);
        }
        let none_lbl = Label::new(Some(tr(TextKey::NoFoldersYet)));
        none_lbl.set_xalign(0.0);
        none_lbl.add_css_class("settings-subtitle");
        if st.config.items.iter().all(|i| !i.is_folder) {
            folders_list.append(&none_lbl);
        }
    }
    page_folders.append(&folders_list);

    stack.add_titled(&page_folders, Some("folders"), tr(TextKey::TabFolders));

    outer.append(&stack);

    let footer = GtkBox::new(Orientation::Horizontal, 8);
    // Живой статус backend/темы — сразу видно без терминала.
    let status_text = {
        let st = state.borrow();
        let backend = match (st.is_wayland, st.layer_shell_ok) {
            (true, true) => "Wayland+layer-shell",
            (true, false) => "Wayland (нет layer-shell)",
            (false, _) => "X11",
        };
        let (gtk_t, icon_t) = gtk4::Settings::default()
            .map(|s| {
                (
                    s.gtk_theme_name()
                        .unwrap_or_else(|| glib::GString::from("?"))
                        .to_string(),
                    s.gtk_icon_theme_name()
                        .unwrap_or_else(|| glib::GString::from("?"))
                        .to_string(),
                )
            })
            .unwrap_or_else(|| ("?".into(), "?".into()));
        format!("{backend} · GTK:{gtk_t} · icons:{icon_t}")
    };
    let hint = Label::new(Some(&status_text));
    hint.add_css_class("settings-subtitle");
    hint.set_xalign(0.0);
    hint.set_hexpand(true);
    hint.set_tooltip_text(Some(
        "Диагностика: ~/.config/planker/debug.log\n\
         Тема окна = GTK (не Qt Breeze Dolphin).\n\
         Smart Overlay только при Wayland+layer-shell.",
    ));
    footer.append(&hint);

    let backup_status = Label::new(None);
    backup_status.add_css_class("settings-subtitle");
    backup_status.set_xalign(0.0);
    backup_status.set_wrap(true);

    let backup_btn = Button::with_label(tr(TextKey::Backup));
    {
        let st_b = state.clone();
        let status_lbl = backup_status.clone();
        backup_btn.connect_clicked(move |_| {
            let st = st_b.borrow();
            let backup_dir = st
                .config_path
                .parent()
                .map(|p| p.join("backups"))
                .unwrap_or_else(|| std::path::PathBuf::from("backups"));
            if let Err(e) = std::fs::create_dir_all(&backup_dir) {
                status_lbl.set_text(&trf(TextKey::BackupMkdirError, &[("e", &e.to_string())]));
                eprintln!("planker: backup mkdir error: {e}");
                return;
            }
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let dest = backup_dir.join(format!(
                "planker-backup-{}-{}.json",
                st.config.theme_name.replace('/', "_"),
                ts
            ));
            match st.config.save(&dest) {
                Ok(()) => {
                    let msg = trf(TextKey::BackupSaved, &[("path", &dest.display().to_string())]);
                    status_lbl.set_text(&msg);
                    eprintln!("planker: бэкап сохранён → {}", dest.display());
                }
                Err(e) => {
                    status_lbl.set_text(&trf(TextKey::BackupWriteError, &[("e", &e.to_string())]));
                    eprintln!("planker: backup write error: {e}");
                }
            }
        });
    }
    footer.append(&backup_btn);
    let backup_row = GtkBox::new(Orientation::Vertical, 4);
    backup_row.append(&backup_status);

    let close_btn = Button::with_label(tr(TextKey::Close));
    close_btn.add_css_class("suggested-action");
    {
        let win_c = win.clone();
        close_btn.connect_clicked(move |_| {
            win_c.close();
        });
    }
    footer.append(&close_btn);
    outer.append(&footer);
    outer.append(&backup_row);

    win.set_child(Some(&outer));
    {
        let mut st = state.borrow_mut();
        st.settings_window = Some(win.clone());
        // Пока настройки открыты — держим док поверх окон.
        st.raised_over_windows = true;
        apply_layer_state(dock_window, trigger_window, &st);
    }
    win.present();
}


/// Обработка клика ЛКМ по docklet'у. position — координаты клика относительно
/// DrawingArea дока (для popover).
fn handle_docklet_click(
    kind: &str,
    area: &DrawingArea,
    state: &Rc<RefCell<DockState>>,
    position: Option<(f64, f64)>,
) {
    match kind {
        "trash" => docklets::open_trash(),
        "battery" => {
            let (x, y) = position.unwrap_or((0.0, 0.0));
            open_battery_popover(area, state, x, y);
        }
        _ => {}
    }
}

/// Popover с текущим зарядом батареи (процент + состояние).
fn open_battery_popover(
    area: &DrawingArea,
    _state: &Rc<RefCell<DockState>>,
    x: f64,
    y: f64,
) {
    let batt = docklets::read_battery();
    let text = if !batt.present {
        tr(TextKey::BatteryNotFound).to_string()
    } else if let Some(pct) = batt.percent {
        let state_txt = if batt.charging { tr(TextKey::BatteryCharging) } else { tr(TextKey::BatteryOnBattery) };
        trf(TextKey::BatteryCharge, &[("pct", &format!("{:.0}", pct)), ("state", state_txt)])
    } else {
        tr(TextKey::BatteryStateUnknown).to_string()
    };

    let popover = Popover::new();
    popover.set_parent(area);
    popover.set_autohide(true);
    popover.set_has_arrow(true);
    let label = Label::new(Some(&text));
    label.set_margin_top(10);
    label.set_margin_bottom(10);
    label.set_margin_start(14);
    label.set_margin_end(14);
    popover.set_child(Some(&label));
    // Позиционируем popover у точки клика.
    let rect = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
    popover.set_pointing_to(Some(&rect));
    popover.popup();
}

/// Контекстное меню (ПКМ) docklet'а. Корзина: «Очистить», «Открыть».
/// Батарея: только информационная надпись. Возвращает true, если меню
/// было показано (чтобы прервать стандартное меню).
fn build_docklet_menu(
    kind: &str,
    menu_box: &GtkBox,
    pop_click: &Popover,
    state: Rc<RefCell<DockState>>,
    area: DrawingArea,
) {
    match kind {
        "trash" => {
            let open_btn = Button::with_label(tr(TextKey::OpenTrash));
            open_btn.set_has_frame(false);
            let pop_o = pop_click.clone();
            open_btn.connect_clicked(move |_| {
                docklets::open_trash();
                pop_o.popdown();
            });
            menu_box.append(&open_btn);

            let empty_btn = Button::with_label(tr(TextKey::EmptyTrash));
            empty_btn.set_has_frame(false);
            let pop_e = pop_click.clone();
            let area_e = area.clone();
            let state_e = state.clone();
            empty_btn.connect_clicked(move |_| {
                if docklets::empty_trash() {
                    // Корзина стала пустой — немедленно стартуем анимацию
                    // user-trash-full → user-trash, не дожидаясь фонового
                    // скана (раз в 2 с). Сканирование всё равно подтвердит
                    // новое состояние и просто не запустит повторную анимацию.
                    let mut st = state_e.borrow_mut();
                    if st.trash_full {
                        st.trash_full = false;
                        st.trash_anim = Some(TrashAnim {
                            from_icon: "user-trash-full".to_string(),
                            to_icon: "user-trash".to_string(),
                            start: Instant::now(),
                        });
                    }
                    drop(st);
                }
                area_e.queue_draw();
                pop_e.popdown();
            });
            menu_box.append(&empty_btn);

            let hint = Label::new(Some(tr(TextKey::Separator)));
            hint.set_opacity(0.4);
            menu_box.append(&hint);
        }
        "battery" => {
            let batt = docklets::read_battery();
            let text = if !batt.present {
                tr(TextKey::BatteryNotFound).to_string()
            } else if let Some(pct) = batt.percent {
                let s = if batt.charging { tr(TextKey::BatteryCharging) } else { "" };
                trf(TextKey::BatteryCharge, &[("pct", &format!("{:.0}", pct)), ("state", s)])
            } else {
                tr(TextKey::BatteryStateUnknown).to_string()
            };
            let lbl = Label::new(Some(&text));
            lbl.set_margin_top(6);
            lbl.set_margin_bottom(6);
            menu_box.append(&lbl);
            let hint = Label::new(Some(tr(TextKey::Separator)));
            hint.set_opacity(0.4);
            menu_box.append(&hint);
        }
        _ => {}
    }
}

/// Укорачивает имя приложения для подписи под иконкой в папке.
fn truncate_name(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max {
        name.to_string()
    } else {
        format!("{}…", chars[..max.saturating_sub(1)].iter().collect::<String>())
    }
}

/// Строит виджет иконки приложения для popover папки: через IconTheme (если имя
/// есть в теме), иначе через поиск файла иконки, иначе fallback на generic.
/// `px` — фиксированный размер иконки в пикселях (через set_pixel_size).
fn build_app_icon_widget(icon_name: &str, px: i32) -> gtk4::Image {
    // Tier 1: имя в IconTheme — самый частый случай (firefox, gimp, ...).
    if let Some(display) = gdk::Display::default() {
        let theme = gtk4::IconTheme::for_display(&display);
        let clean = strip_icon_extension(icon_name).unwrap_or_else(|| icon_name.to_string());
        if theme.has_icon(&clean) {
            let img = gtk4::Image::from_icon_name(&clean);
            img.set_pixel_size(px);
            return img;
        }
    }
    // Tier 2: файл иконки в стандартных каталогах (.png/.svg/...).
    if let Some(path) = search_icon_file(&strip_icon_extension(icon_name).unwrap_or_else(|| icon_name.to_string())) {
        let img = gtk4::Image::from_file(path);
        img.set_pixel_size(px);
        return img;
    }
    // Tier 3: fallback.
    let img = gtk4::Image::from_icon_name("application-x-executable");
    img.set_pixel_size(px);
    img
}

/// Открывает папку в режиме Grid (popover с сеткой иконок).
fn open_folder_popover(
    area: &DrawingArea,
    dock_window: &ApplicationWindow,
    trigger_window: &ApplicationWindow,
    state: &Rc<RefCell<DockState>>,
    folder_id: &str,
) {
    // Поведение toggle: повторный клик по уже открытой папке — закрывает её
    // (не переоткрывает). Клик по другой папке — закрывает старую, открывает новую.
    {
        let mut st = state.borrow_mut();
        let already_open = st.open_folder_id.as_deref() == Some(folder_id);
        if let Some(prev) = st.folder_popover.take() {
            // Забираем popover и сбрасываем флаги прямо здесь (не ждём
            // connect_closed старого: он увидит пустой folder_popover и не
            // затрёт флаги нового).
            prev.popdown();
        }
        st.menu_open = false;
        st.open_folder_id = None;
        st.raised_over_windows = false;
        apply_layer_state(dock_window, trigger_window, &st);
        if already_open {
            // Это был клик по открытой папке — просто закрыли. Перерисуем,
            // чтобы снять подсветку «открытой» иконки.
            area.queue_draw();
            return;
        }
    }

    // Вычисляем кадр ДО borrow_mut: нужен для позиции иконки папки.
    let (folder, folder_rect) = {
        let st = state.borrow();
        let folder = match st.config.items.iter().find(|i| i.id == folder_id && i.is_folder) {
            Some(f) => f.clone(),
            None => return,
        };
        let visible_config = effective_config(&st);
        let frame = compute_frame(
            &visible_config,
            &st.theme,
            st.smooth_pointer_along,
            st.zoom_strength,
            st.preview_insert_at,
        );
        // Индекс папки в config.items — для item_rect_in_area.
        let idx = st.config.items.iter().position(|i| i.id == folder_id);
        let folder_rect = idx.and_then(|i| item_rect_in_area(area, &frame, i));
        (folder, folder_rect)
    };

    let popover = Popover::new();
    popover.set_parent(area);
    popover.set_autohide(true);
    popover.set_has_arrow(true);
    popover.add_css_class("folder-popover");

    // Тема popover'а в тон активной теме дока: фон-градиент, обводка, hover
    // кнопок — того же оттенка, что и панель. Берём CSS из темы (генерируется
    // в dock-core) и применяем как display-wide provider. Пересоздаётся при
    // каждом открытии, чтобы подтянуть смену темы без перезапуска.
    {
        let st = state.borrow();
        let css = st.theme.to_folder_popover_css();
        let prov = CssProvider::new();
        apply_css(&prov, &css);
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &prov,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    }

    // При закрытии popover'а (клик вне, запуск приложения, Esc) — сбрасываем
    // флаги, чтобы авто-скрытие снова заработало и док мог уйти под окна.
    // ВАЖНО: сброс только если это именно наш popover активен. Старый popover,
    // закрытый popdown() при открытии нового, не должен затиреть флаги нового.
    {
        let st_closed = state.clone();
        let pop_closed = popover.clone();
        let dw_closed = dock_window.clone();
        let tw_closed = trigger_window.clone();
        let area_closed = area.clone();
        popover.connect_closed(move |_| {
            {
                let mut st = st_closed.borrow_mut();
                let is_active = st.folder_popover.as_ref() == Some(&pop_closed);
                if !is_active {
                    // Нас уже заменили новым popover'ом — ничего не трогаем.
                    return;
                }
                st.folder_popover = None;
                st.menu_open = false;
                st.open_folder_id = None;
                // Smart Overlay: после закрытия папки док снова может уходить
                // под окна. raised_over_windows поднимался при открытии — опускаем.
                st.raised_over_windows = false;
                apply_layer_state(&dw_closed, &tw_closed, &st);
            }
            // Снимаем подсветку «открытой» иконки и даём авто-скрытию заработать.
            area_closed.queue_draw();
        });
    }

    // Кнопка-ячейка с настоящей иконкой приложения (через IconTheme) и тултипом.
    let icon_px = 40;
    let make_app_button = |child: &DockItem| -> Button {
        let btn = Button::new();
        btn.set_tooltip_text(Some(&child.name));
        btn.add_css_class("folder-app");
        btn.set_size_request(72, 72);

        let vbox = GtkBox::new(Orientation::Vertical, 3);
        let img = build_app_icon_widget(&child.icon, icon_px);
        vbox.append(&img);
        let label = Label::new(Some(&truncate_name(&child.name, 12)));
        label.set_max_width_chars(12);
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        label.add_css_class("folder-app-name");
        vbox.append(&label);
        btn.set_child(Some(&vbox));
        btn
    };

    // Контейнер-обёртка (всегда GtkBox), внутрь которого кладётся либо сетка
    // (Grid — квадрат, по умолчанию), либо горизонтальный ряд (Fan — линия).
    // Единый тип у container позволяет использовать один popover.set_child().
    let container = GtkBox::new(Orientation::Vertical, 0);
    container.set_margin_top(10);
    container.set_margin_bottom(10);
    container.set_margin_start(10);
    container.set_margin_end(10);

    let is_fan = folder.folder_view == FolderViewMode::Fan;
    let cols = 4usize;

    if folder.children.is_empty() {
        let empty = Label::new(Some(tr(TextKey::FolderEmpty)));
        empty.set_margin_top(12);
        empty.set_margin_bottom(12);
        container.append(&empty);
    } else if is_fan {
        // Линия (как классический macOS Stack): горизонтальный ряд значков.
        let row = GtkBox::new(Orientation::Horizontal, 8);
        for child in folder.children.iter() {
            let btn = make_app_button(child);
            let exec = child.exec.clone();
            let pop = popover.clone();
            btn.connect_clicked(move |_| {
                if !exec.is_empty() {
                    launch_command(&exec);
                }
                pop.popdown();
            });
            row.append(&btn);
        }
        container.append(&row);
    } else {
        // Квадрат (сетка, как macOS Launchpad) — режим по умолчанию.
        let grid = Grid::new();
        grid.set_row_spacing(8);
        grid.set_column_spacing(8);
        for (i, child) in folder.children.iter().enumerate() {
            let btn = make_app_button(child);
            let exec = child.exec.clone();
            let pop = popover.clone();
            btn.connect_clicked(move |_| {
                if !exec.is_empty() {
                    launch_command(&exec);
                }
                pop.popdown();
            });
            let row = (i / cols) as i32;
            let col = (i % cols) as i32;
            grid.attach(&btn, col, row, 1, 1);
        }
        container.append(&grid);
    }

    popover.set_child(Some(&container));

    // Привязываем popover к иконке папки (а не к центру дока): стрелка
    // указывает на значок, содержимое открывается над ним — как macOS Stack.
    if let Some(rect) = folder_rect {
        popover.set_pointing_to(Some(&rect));
    }

    // Помечаем состояние: папка открыта, меню активно — авто-скрытие
    // блокируется, док держится поверх окон (Smart Overlay) всё время,
    // пока popover жив. Без этого док уходит под окна, а popover «висит».
    {
        let mut st = state.borrow_mut();
        st.folder_popover = Some(popover.clone());
        st.menu_open = true;
        st.open_folder_id = Some(folder.id.clone());
        st.raised_over_windows = true;
        apply_layer_state(dock_window, trigger_window, &st);
    }

    popover.popup();
    area.queue_draw();
}

fn setup_context_menu(
    dock_window: &ApplicationWindow,
    trigger_window: &ApplicationWindow,
    trigger_area: &DrawingArea,
    area: &DrawingArea,
    app: &Application,
    state: Rc<RefCell<DockState>>,
) {
    let popover = Popover::new();
    popover.add_css_class("dock-menu");
    popover.set_has_arrow(true);
    popover.set_autohide(true);
    popover.set_parent(area);

    {
        let st_closed = state.clone();
        popover.connect_closed(move |_| {
            st_closed.borrow_mut().menu_open = false;
        });
    }

    let box_layout = GtkBox::new(Orientation::Vertical, 3);
    // Сюда динамически наполняем пункты при правом клике
    let menu_box = box_layout.clone();
    popover.set_child(Some(&box_layout));

    
fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn serialize_entries_json(entries: &[(String, String)]) -> String {
    let mut parts = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        parts.push(format!("[{},{}]", escape_json_str(k), escape_json_str(v)));
    }
    format!("[{}]", parts.join(","))
}

let right_click = GestureClick::new();
    right_click.set_button(3);
    let pop_click = popover.clone();
    let st_click = state.clone();
    let dock_win_rc = dock_window.clone();
    let trig_win_rc = trigger_window.clone();
    let trig_ar_rc = trigger_area.clone();
    let area_rc = area.clone();
    let app_rc = app.clone();
    let menu_box_rc = menu_box.clone();


    right_click.connect_released(move |_, _, x, y| {
        let mut st = st_click.borrow_mut();
        // Очищаем старое меню
        while let Some(child) = menu_box_rc.first_child() {
            menu_box_rc.remove(&child);
        }
        st.menu_open = true;
        let visible_config = effective_config(&st);
        let frame = compute_frame(
            &visible_config,
            &st.theme,
            st.smooth_pointer_along,
            st.zoom_strength,
            st.preview_insert_at,
        );
        let along = pointer_to_along(
            &area_rc,
            st.config.position.is_vertical(),
            frame.dock_length,
            x,
            y,
        );
        st.last_right_click_idx = hit_test_item(&frame, along);

        let visible_items = visible_config.items;
        let clicked = st
            .last_right_click_idx
            .and_then(|i| visible_items.get(i).cloned());
        let clicked_is_pinned = clicked.as_ref().map(|item| {
            st.config.items.iter().any(|pinned| pinned.id == item.id)
        }).unwrap_or(false);
        drop(st);

        // --- Docklet (корзина / батарея) — отдельное контекстное меню ---
        if let Some(ref item) = clicked {
            if item.is_docklet() {
                build_docklet_menu(
                    &item.docklet,
                    &menu_box_rc,
                    &pop_click,
                    st_click.clone(),
                    area_rc.clone(),
                );
                //Docklet не закреплён — «Убрать ярлык» не показываем,
                //но настройки и выход остаются общими (ниже).
            }
        }

        // --- Действия из .desktop ---
        if let Some(ref item) = clicked {
            if !item.is_separator && !item.is_folder {
                if let Some(desktop) = find_desktop_file_for_item(item) {
                    let actions = desktop_actions_from_file(&desktop);
                    let has_actions = !actions.is_empty();
                    for act in actions {
                        let btn = Button::with_label(&act.name);
                        btn.set_has_frame(false);
                        let exec = act.exec.clone();
                        let pop = pop_click.clone();
                        btn.connect_clicked(move |_| {
                            launch_command(&exec);
                            pop.popdown();
                        });
                        menu_box_rc.append(&btn);
                    }
                    if has_actions {
                        let sep = Label::new(Some(tr(TextKey::Separator)));
                        sep.set_opacity(0.4);
                        menu_box_rc.append(&sep);
                    }
                }

                // Открыть / сфокусировать (умный запуск / kdotool)
                let open_btn = Button::with_label(tr(TextKey::Open));
                open_btn.set_has_frame(false);
                let item_c = item.clone();
                let pop = pop_click.clone();
                open_btn.connect_clicked(move |_| {
                    smart_launch(&item_c);
                    pop.popdown();
                });
                menu_box_rc.append(&open_btn);

                // Всегда новое окно/процесс
                let new_btn = Button::with_label(tr(TextKey::NewWindow));
                new_btn.set_has_frame(false);
                let item_n = item.clone();
                let pop_n = pop_click.clone();
                new_btn.connect_clicked(move |_| {
                    launch_new_instance(&item_n);
                    pop_n.popdown();
                });
                menu_box_rc.append(&new_btn);

                // Закрыть окно запущенного приложения (kdotool/wmctrl/xdotool/
                // hyprctl/swaymsg). Показываем только когда индикатор горит.
                if item.running {
                    let close_btn = Button::with_label(tr(TextKey::CloseItem));
                    close_btn.set_has_frame(false);
                    let item_cl = item.clone();
                    let pop_cl = pop_click.clone();
                    let st_cl = st_click.clone();
                    let area_cl = area_rc.clone();
                    close_btn.connect_clicked(move |_| {
                        let _ = close_application(&item_cl);
                        // Снимаем индикатор сразу — фоновый скан подтвердит позже.
                        {
                            let mut st = st_cl.borrow_mut();
                            for it in st.config.items.iter_mut() {
                                if it.id == item_cl.id {
                                    it.running = false;
                                }
                            }
                            st.transient_running.retain(|i| i.id != item_cl.id);
                            let _ = st.config.save(&st.config_path);
                        }
                        area_cl.queue_draw();
                        pop_cl.popdown();
                    });
                    menu_box_rc.append(&close_btn);
                }

                // Незакреплённое обнаруженное окно должно иметь полноценные действия.
                if !clicked_is_pinned {
                    let pin_btn = Button::with_label(tr(TextKey::PinToDock));
                    pin_btn.set_has_frame(false);
                    let item_to_pin = item.clone();
                    let st_pin = st_click.clone();
                    let dock_win = dock_win_rc.clone();
                    let trig_win = trig_win_rc.clone();
                    let area_pin = area_rc.clone();
                    let trig_area_pin = trig_ar_rc.clone();
                    let pop_pin = pop_click.clone();
                    pin_btn.connect_clicked(move |_| {
                        let mut changed = false;
                        {
                            let mut st = st_pin.borrow_mut();
                            if !st.config.items.iter().any(|p| p.id == item_to_pin.id) {
                                let mut pinned = item_to_pin.clone();
                                pinned.running = true;
                                st.config.items.push(pinned);
                                st.transient_running.retain(|p| p.id != item_to_pin.id);
                                let _ = st.config.save(&st.config_path);
                                update_window_and_area_size(
                                    &dock_win, &trig_win, &area_pin, &trig_area_pin, &st,
                                );
                                changed = true;
                            }
                        }
                        if changed { area_pin.queue_draw(); }
                        pop_pin.popdown();
                    });
                    menu_box_rc.append(&pin_btn);
                }
            }
        }

        // Для папки доступно безопасное восстановление исходных ярлыков.
        if clicked.as_ref().map(|item| item.is_folder).unwrap_or(false) && clicked_is_pinned {
            let folder_item = clicked.clone().unwrap();
            let st_unfolder = st_click.clone();
            let dock_win = dock_win_rc.clone();
            let trig_win = trig_win_rc.clone();
            let area_unfolder = area_rc.clone();
            let trig_area = trig_ar_rc.clone();
            let pop_unfolder = pop_click.clone();
            let unfolder_btn = Button::with_label(tr(TextKey::UnpackAllIcons));
            unfolder_btn.set_has_frame(false);
            unfolder_btn.connect_clicked(move |_| {
                let mut changed = false;
                {
                    let mut st = st_unfolder.borrow_mut();
                    if let Some(index) = st.config.items.iter().position(|item| item.id == folder_item.id && item.is_folder) {
                        let folder = st.config.items.remove(index);
                        for (offset, child) in folder.children.into_iter().enumerate() {
                            st.config.items.insert(index + offset, child);
                        }
                        let _ = st.config.save(&st.config_path);
                        update_window_and_area_size(&dock_win, &trig_win, &area_unfolder, &trig_area, &st);
                        changed = true;
                    }
                }
                if changed { area_unfolder.queue_draw(); }
                pop_unfolder.popdown();
            });
            menu_box_rc.append(&unfolder_btn);
        }

        // Настройки
        let settings_btn = Button::with_label(tr(TextKey::Settings));
        settings_btn.set_has_frame(false);
        {
            let st_clone = st_click.clone();
            let dock_win = dock_win_rc.clone();
            let trig_win = trig_win_rc.clone();
            let trig_ar = trig_ar_rc.clone();
            let area_clone = area_rc.clone();
            let app_clone = app_rc.clone();
            let pop_clone = pop_click.clone();
            settings_btn.connect_clicked(move |_| {
                pop_clone.popdown();
                open_gtk_settings_window(
                    &dock_win,
                    &trig_win,
                    &trig_ar,
                    &area_clone,
                    &app_clone,
                    st_clone.clone(),
                );
            });
        }
        menu_box_rc.append(&settings_btn);

        // Убрать ярлык
        if clicked_is_pinned {
            let remove_btn = Button::with_label(tr(TextKey::RemoveFromDock));
            remove_btn.set_has_frame(false);
            {
                let st_clone = st_click.clone();
                let area_clone = area_rc.clone();
                let dw = dock_win_rc.clone();
                let tw = trig_win_rc.clone();
                let ta = trig_ar_rc.clone();
                let pop_clone = pop_click.clone();
                remove_btn.connect_clicked(move |_| {
                    pop_clone.popdown();
                    let idx_opt = st_clone.borrow().last_right_click_idx;
                    if let Some(idx) = idx_opt {
                        let mut st = st_clone.borrow_mut();
                        if idx < st.config.items.len() {
                            st.config.items.remove(idx);
                            let _ = st.config.save(&st.config_path);
                            update_window_and_area_size(&dw, &tw, &area_clone, &ta, &st);
                        }
                    }
                    area_clone.queue_draw();
                });
            }
            menu_box_rc.append(&remove_btn);
        }

        let quit_btn = Button::with_label(tr(TextKey::Quit));
        quit_btn.set_has_frame(false);
        {
            let app_clone = app_rc.clone();
            quit_btn.connect_clicked(move |_| {
                app_clone.quit();
            });
        }
        menu_box_rc.append(&quit_btn);

        // Позиционируем popover над кликнутой иконкой (а не по центру дока).
        // frame живёт до конца замыкания; индекс берём из состояния.
        let target_idx = st_click.borrow().last_right_click_idx;
        if let Some(idx) = target_idx {
            if let Some(rect) = item_rect_in_area(&area_rc, &frame, idx) {
                pop_click.set_pointing_to(Some(&rect));
            }
        }
        pop_click.popup();
    });
    area.add_controller(right_click);
}

#[cfg(feature = "x11")]
fn x11_init_and_sync(dock_window: &ApplicationWindow, state: &Rc<RefCell<DockState>>) {
    if state.borrow().x11_ctx.is_none() {
        match x11::imp::X11DockContext::from_gtk_window(dock_window) {
            Ok(ctx) => {
                let _ = ctx.enable_root_motion_events();
                state.borrow_mut().x11_ctx = Some(ctx);
                eprintln!("planker: X11-бэкенд активирован (edge-dock + struts + autohide).");
            }
            Err(err) => {
                eprintln!("planker x11 init: {err}");
                return;
            }
        }
    }
    x11_sync_layout(state);
}

#[cfg(feature = "x11")]
fn x11_sync_layout(state: &Rc<RefCell<DockState>>) {
    let (st_layer_ok_check, mode, pos, len, thick) = {
        let st = state.borrow();
        let cfg = effective_config(&st);
        let frame = compute_frame(&cfg, &st.theme, None, 0.0, None);
        let len = (frame.dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0).ceil() as i32;
        let thick = compute_total_thickness(&st).ceil() as i32;
        (st.layer_shell_ok, st.config.hide_mode, st.config.position, len, thick)
    };
    if st_layer_ok_check {
        return;
    }

    let always_on_top = matches!(mode, HideMode::AlwaysOnTop);
    let is_smart_overlay = matches!(mode, HideMode::SmartOverlay);
    // Концептуальный фикс: на X11 SmartOverlay ведёт себя как на Wayland —
    // док ПОСТОЯННО стоит на краю (reveal_offset=0), никогда не сдвигается
    // за пределы экрана. Окна просто перекрываются поверх него (hints=false,
    // без _NET_WM_STATE_ABOVE). Анимация сдвига — это поведение Autohide,
    // НЕ SmartOverlay. Раньше overlap-триггер запускал slide → качели.
    if let Some(ctx) = state.borrow_mut().x11_ctx.as_mut() {
        let _ = ctx.configure_dock_window_hints(always_on_top);
        ctx.reveal_offset = 0;
        ctx.hide_state = x11::X11HideState::Visible;
        // При входе в SmartOverlay док стартует опущенным (под окнами); poller
        // поднимет его по наведению курсора. При AlwaysOnTop — постоянно сверху.
        ctx.raised = always_on_top;
        if always_on_top {
            // AlwaysOnTop резервирует полосу экрана (strut) и держит окно сверху.
            let _ = ctx.set_strut(pos, len, thick);
        } else {
            // SmartOverlay и Autohide(вне poller) не занимают strut — окна могут
            // перекрывать док. Autohide дополнительно сдвигает окно в poller.
            let _ = ctx.clear_strut();
        }
        let _ = ctx.place_at_edge(pos, len, thick, 0);
    }

    // Poller нужен для Autohide (slide-hide) и SmartOverlay (raise/lower).
    // AlwaysOnTop стоит на краю постоянно поверх всего — poller не нужен.
    if matches!(mode, HideMode::Autohide | HideMode::SmartOverlay) {
        if state.borrow().x11_poll_src.is_none() {
            x11_start_autohide_poll(state);
        }
    } else {
        if let Some(src) = state.borrow_mut().x11_poll_src.take() {
            src.remove();
        }
        if let Some(src) = state.borrow_mut().x11_hide_delay_src.take() {
            src.remove();
        }
        if let Some(src) = state.borrow_mut().x11_anim_src.take() {
            src.remove();
        }
        // Гарантируем, что док стоит на месте (на случай если был в сдвинутом
        // состоянии в момент переключения режима на AlwaysOnTop).
        if let Some(ctx) = state.borrow().x11_ctx.as_ref() {
            let _ = ctx.place_at_edge(pos, len, thick, 0);
        }
    }
    let _ = is_smart_overlay;
}

#[cfg(feature = "x11")]
fn x11_animate_reveal(
    state: &Rc<RefCell<DockState>>,
    target_offset: i32,
    set_strut_on_finish: bool,
) {
    if let Some(src) = state.borrow_mut().x11_anim_src.take() {
        src.remove();
    }

    let (pos, len, thick, start_offset) = {
        let st = state.borrow();
        let cfg = effective_config(&st);
        let frame = compute_frame(&cfg, &st.theme, None, 0.0, None);
        let len = (frame.dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0).ceil() as i32;
        let thick = compute_total_thickness(&st).ceil() as i32;
        let cur = st
            .x11_ctx
            .as_ref()
            .map(|c| c.reveal_offset)
            .unwrap_or(if set_strut_on_finish { thick } else { 0 });
        (st.config.position, len, thick, cur)
    };

    if state.borrow().config.debug_logs {
        eprintln!(
            "planker x11 ANIMATE: start_offset={start_offset} -> target={target_offset} \
             set_strut_on_finish={set_strut_on_finish} pos={:?}",
            pos
        );
    }

    if start_offset == target_offset {
        if let Some(ctx) = state.borrow().x11_ctx.as_ref() {
            let _ = ctx.place_at_edge(pos, len, thick, target_offset);
            let _ = ctx.clear_strut();
        }
        return;
    }

    let state_cb = state.clone();
    let total_steps = 12_u32;
    let mut step = 0_u32;

    let src_id = glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        step += 1;
        let progress = x11::ease_out_cubic((step as f64) / (total_steps as f64));
        let delta = (target_offset - start_offset) as f64;
        let current_offset = (start_offset as f64 + delta * progress).round() as i32;

        let done = step >= total_steps;
        let final_offset = if done { target_offset } else { current_offset };

        {
            let mut st = state_cb.borrow_mut();
            if let Some(ctx) = st.x11_ctx.as_mut() {
                ctx.reveal_offset = final_offset;
                ctx.hide_state = if done {
                    if final_offset == 0 {
                        x11::X11HideState::Visible
                    } else {
                        x11::X11HideState::Hidden
                    }
                } else if target_offset == 0 {
                    x11::X11HideState::AnimatingShow
                } else {
                    x11::X11HideState::AnimatingHide
                };

                let _ = ctx.place_at_edge(pos, len, thick, final_offset);
                if done {
                    let _ = ctx.clear_strut();
                }
            }
            if done {
                st.x11_anim_src = None;
            }
        }

        if done {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });

    state.borrow_mut().x11_anim_src = Some(src_id);
}

#[cfg(feature = "x11")]
fn x11_start_autohide_poll(state: &Rc<RefCell<DockState>>) {
    if let Some(src) = state.borrow_mut().x11_poll_src.take() {
        src.remove();
    }

    let state_cb = state.clone();
    let src_id = glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
        let (should_run, pos, thick, _hovered, menu_open, dragging, settings_open) = {
            let st = state_cb.borrow();
            // Poller активен для Autohide (slide-hide) и SmartOverlay
            // (raise/lower поверх полноэкранных окон). AlwaysOnTop не нуждается
            // в poller'е — окно постоянно сверху.
            let auto_active = !st.layer_shell_ok
                && matches!(
                    st.config.hide_mode,
                    HideMode::Autohide | HideMode::SmartOverlay
                );
            let thick = compute_total_thickness(&st).ceil() as i32;
            (
                auto_active,
                st.config.position,
                thick,
                st.hovered,
                st.menu_open,
                st.active_drag.is_some(),
                false,
            )
        };

        if !should_run {
            state_cb.borrow_mut().x11_poll_src = None;
            return glib::ControlFlow::Break;
        }

        let (mode_now, _len_now, any_overlap) = {
            let st = state_cb.borrow();
            let cfg = effective_config(&st);
            let frame = compute_frame(&cfg, &st.theme, None, 0.0, None);
            let l = (frame.dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0).ceil() as i32;
            let ov = if matches!(st.config.hide_mode, HideMode::SmartOverlay) {
                st.x11_ctx
                    .as_ref()
                    .map(|c| c.any_window_overlaps_dock(pos, l, thick))
                    .unwrap_or(false)
            } else {
                true
            };
            (st.config.hide_mode, l, ov)
        };

        let pointer = {
            let st = state_cb.borrow();
            st.x11_ctx.as_ref().and_then(|c| c.query_pointer().ok())
        };

        // ── Защита от полноэкранных приложений (игры/Wine/видео) ──────
        // Если активно полноэкранное окно и галочка включена — полностью
        // подавляем show/raise: в играх мышь захвачена, выезжающий док
        // перехватит ввод и испортит сессию. SmartOverlay принудительно
        // опускается (raised=false), Autohide принудительно прячется.
        let fullscreen_block = {
            let st = state_cb.borrow();
            st.config.suppress_in_fullscreen
                && st.x11_ctx.as_ref().map(|c| c.is_fullscreen_active()).unwrap_or(false)
        };
        if fullscreen_block && state_cb.borrow().config.debug_logs {
            eprintln!("planker x11 poll: SUPPRESSED (fullscreen app active)");
        }

        if let Some((px, py)) = pointer {
            let anim_busy = state_cb.borrow().x11_anim_src.is_some();
            let mon = x11::query_primary_monitor_rect();
            // Прямоугольник дока при текущем reveal_offset — нужен, чтобы
            // определить, находится ли курсор над телом дока (а не только в
            // узкой краевой зоне). Без этого показанный док перекрывает свою
            // 10px зону активации, и poller не может понять, что мышь над ним.
            let dock_len = (|| {
                let st = state_cb.borrow();
                let cfg = effective_config(&st);
                let frame = compute_frame(&cfg, &st.theme, None, 0.0, None);
                Some((frame.dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0).ceil() as i32)
            })()
            .unwrap_or(mon.width);
            let reveal = state_cb.borrow().x11_ctx.as_ref().map(|c| c.reveal_offset).unwrap_or(thick);
            let (dx, dy) = x11::compute_edge_position(pos, mon, dock_len, thick, reveal);
            let in_zone = x11::cursor_in_activation_zone(px, py, pos, mon, 10);
            let over_dock = x11::cursor_over_dock(
                px,
                py,
                pos,
                mon,
                (dx, dy, dock_len, thick),
                thick,
                10,
            );
            let smart_stays_visible = matches!(mode_now, HideMode::SmartOverlay) && !any_overlap;
            // over_dock заменяет нестабильный in_zone+hovered: держим видимость,
            // пока курсор физически над доком или краевой зоной показа.
            // fullscreen_block глушит все триггеры показа (игры/видео).
            let keep_visible = !fullscreen_block
                && (smart_stays_visible || over_dock || menu_open || dragging || settings_open);

            if state_cb.borrow().config.debug_logs {
                eprintln!(
                    "planker x11 poll: ptr=({px},{py}) mon=({},{},{},{}) pos={:?} thick={thick} \
                     dock_rect=({dx},{dy},{dock_len},{thick}) reveal={reveal} anim_busy={anim_busy} \
                     in_zone={in_zone} over_dock={over_dock} smart_stays={smart_stays_visible} \
                     keep_visible={keep_visible} mode={:?} overlap={any_overlap}",
                    mon.x, mon.y, mon.width, mon.height, pos, mode_now
                );
            }

            // ── SmartOverlay: raise/lower вместо slide-анимации ──────────
            // Док ПОСТОЯННО стоит на краю (reveal_offset=0). Когда курсор в
            // краевой зоне / над доком / открыто меню — поднимаем окно поверх
            // полноэкранных (DOCK+ABOVE). Когда курсор ушёл и нет
            // взаимодействий — опускаем (TOOLBAR), окна снова перекрывают док.
            // Это эквивалент Wayland-переключения Layer::Overlay ↔ Layer::Bottom.
            if matches!(mode_now, HideMode::SmartOverlay) {
                let should_raise = !fullscreen_block
                    && (in_zone || over_dock || menu_open || dragging || settings_open);
                let prev_raised = state_cb.borrow().x11_ctx.as_ref().map(|c| c.raised).unwrap_or(false);
                if should_raise != prev_raised {
                    if state_cb.borrow().config.debug_logs {
                        eprintln!(
                            "planker x11 SMARTOVERLAY: raise {prev_raised} -> {should_raise}"
                        );
                    }
                    let mut st = state_cb.borrow_mut();
                    if let Some(ctx) = st.x11_ctx.as_mut() {
                        ctx.raised = should_raise;
                        let _ = ctx.configure_dock_window_hints(should_raise);
                        // reveal_offset всегда 0 в SmartOverlay — гарантируем.
                        ctx.reveal_offset = 0;
                        ctx.hide_state = x11::X11HideState::Visible;
                    }
                }
            }
            // ── Autohide: slide-анимация (исходная логика) ───────────────
            else if keep_visible {
                if let Some(delay_src) = state_cb.borrow_mut().x11_hide_delay_src.take() {
                    delay_src.remove();
                }
                if !anim_busy {
                    let need_show = state_cb
                        .borrow()
                        .x11_ctx
                        .as_ref()
                        .map(|c| c.reveal_offset > 0)
                        .unwrap_or(false);
                    if need_show {
                        x11_animate_reveal(&state_cb, 0, true);
                    }
                }
            } else {
                let already_scheduled = state_cb.borrow().x11_hide_delay_src.is_some();
                let is_visible_or_anim = state_cb
                    .borrow()
                    .x11_ctx
                    .as_ref()
                    .map(|c| c.reveal_offset < thick)
                    .unwrap_or(false);

                if !already_scheduled && !anim_busy && is_visible_or_anim {
                    if state_cb.borrow().config.debug_logs {
                        eprintln!("planker x11 poll: SCHEDULING HIDE in 550ms (cursor left dock)");
                    }
                    let st_delay = state_cb.clone();
                    let delay_id = glib::timeout_add_local_once(
                        std::time::Duration::from_millis(550),
                        move || {
                            st_delay.borrow_mut().x11_hide_delay_src = None;
                            let still_should_hide = {
                                let st = st_delay.borrow();
                                let cfg = effective_config(&st);
                                let frame = compute_frame(&cfg, &st.theme, None, 0.0, None);
                                let l = (frame.dock_length + (SIDE_MARGIN + ZOOM_LENGTH_PAD) * 2.0).ceil() as i32;
                                let t = compute_total_thickness(&st).ceil() as i32;
                                let ov = if matches!(st.config.hide_mode, HideMode::SmartOverlay) {
                                    st.x11_ctx
                                        .as_ref()
                                        .map(|c| c.any_window_overlaps_dock(st.config.position, l, t))
                                        .unwrap_or(false)
                                } else {
                                    true
                                };
                                let mon = x11::query_primary_monitor_rect();
                                let reveal = st.x11_ctx.as_ref().map(|c| c.reveal_offset).unwrap_or(t);
                                let (dx, dy) = x11::compute_edge_position(st.config.position, mon, l, t, reveal);
                                let over_dock = st
                                    .x11_ctx
                                    .as_ref()
                                    .and_then(|c| c.query_pointer().ok())
                                    .map(|(x, y)| {
                                        x11::cursor_over_dock(
                                            x,
                                            y,
                                            st.config.position,
                                            mon,
                                            (dx, dy, l, t),
                                            t,
                                            10,
                                        )
                                    })
                                    .unwrap_or(false);
                                let smart_vis = matches!(st.config.hide_mode, HideMode::SmartOverlay) && !ov;
                                // Скрываем, только если курсор НЕ над доком и нет
                                // активных взаимодействий. hovered здесь не учавствует
                                // намеренно: он нестабилен на X11 (сбрасывается
                                // safety-таймером), и именно он вызывал дребезг.
                                let hide = !(smart_vis || over_dock || st.menu_open || st.active_drag.is_some());
                                if st.config.debug_logs {
                                    let (cx, cy) = st
                                        .x11_ctx
                                        .as_ref()
                                        .and_then(|c| c.query_pointer().ok())
                                        .unwrap_or((-1, -1));
                                    eprintln!(
                                        "planker x11 HIDE-CHECK (550ms): ptr=({cx},{cy}) \
                                         over_dock={over_dock} smart_vis={smart_vis} \
                                         reveal={} hide={hide}",
                                        st.x11_ctx.as_ref().map(|c| c.reveal_offset).unwrap_or(-1)
                                    );
                                }
                                hide
                            };
                            if still_should_hide {
                                let t = compute_total_thickness(&st_delay.borrow()).ceil() as i32;
                                x11_animate_reveal(&st_delay, t, false);
                            }
                        },
                    );
                    state_cb.borrow_mut().x11_hide_delay_src = Some(delay_id);
                }
            }
        }

        glib::ControlFlow::Continue
    });

    state.borrow_mut().x11_poll_src = Some(src_id);
}
