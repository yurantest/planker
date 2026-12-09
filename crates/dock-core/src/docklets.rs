//! Docklet'ы — системные элементы дока (корзина, батарея).
//!
//! Логика, не зависящая от GUI-бэкенда: пути к корзине, очистка, чтение
//! заряда батареи. GTK/Qt-бэкенды используют эти функции для отрисовки
//! иконки и обработки кликов.

use crate::config::DockConfig;
use crate::DockItem;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Возвращает путь к корзине по XDG (Trash Can spec).
/// ~/.local/share/Trash для пользовательских файлов.
pub fn trash_dir() -> PathBuf {
    if let Some(xdh) = std::env::var_os("XDG_DATA_HOME") {
        PathBuf::from(xdh).join("Trash")
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".local/share/Trash")
    } else {
        PathBuf::from(".local/share/Trash")
    }
}

/// True, если в корзине есть файлы (files/ непуст).
pub fn trash_has_items() -> bool {
    let files = trash_dir().join("files");
    if let Ok(rd) = fs::read_dir(&files) {
        for entry in rd.flatten() {
            if entry.path().exists() {
                return true;
            }
        }
    }
    false
}

/// Открывает корзину в файловом менеджере пользователя (gio open / xdg-open).
pub fn open_trash() {
    let path = trash_dir();
    // gio open — умеет открывать trash:// URI; иначе открываем папку Trash.
    let uri = "trash:///";
    let ok = Command::new("gio")
        .args(["open", uri])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok();
    if ok {
        return;
    }
    // Fallback: открыть каталог Trash напрямую.
    let _ = Command::new("xdg-open")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Очищает корзину. Использует `gio trash --empty` (gio ≥ 2.70), иначе
/// удаляет содержимое files/ и info/ напрямую.
/// Возвращает true при успехе.
pub fn empty_trash() -> bool {
    // gio trash --empty — канонический способ (GLib 2.70+).
    let ok = Command::new("gio")
        .args(["trash", "--empty"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        return true;
    }

    // Ручной fallback: очистить files/ и info/.
    let trash = trash_dir();
    let mut cleaned = false;
    for sub in ["files", "info"] {
        let dir = trash.join(sub);
        if let Ok(rd) = fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let _ = fs::remove_dir_all(&p);
                    cleaned = true;
                } else if p.exists() {
                    let _ = fs::remove_file(&p);
                    cleaned = true;
                }
            }
        }
    }
    cleaned
}

/// Состояние батареи.
#[derive(Debug, Clone)]
pub struct BatteryState {
    /// 0.0..=100.0 — процент заряда. None, если батареи нет.
    pub percent: Option<f64>,
    /// true, если сейчас заряжается от сети.
    pub charging: bool,
    /// true, если система вообще имеет батарею.
    pub present: bool,
}

impl BatteryState {
    pub fn unavailable() -> Self {
        Self {
            percent: None,
            charging: false,
            present: false,
        }
    }
}

/// Читает заряд батареи через upower (предпочтительно) с fallback на
/// классическую sysfs (/sys/class/power_supply/BAT*/uevent).
pub fn read_battery() -> BatteryState {
    // upower — самый надёжный путь на любом современном Linux.
    if let Ok(out) = Command::new("upower")
        .args(["-i", "/org/freedesktop/UPower/devices/battery_BAT0"])
        .output()
    {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            let mut percent = None;
            let mut state = String::new();
            for line in txt.lines() {
                let line = line.trim();
                if let Some(v) = line.strip_prefix("percentage:") {
                    let v = v.trim().trim_end_matches('%');
                    percent = v.parse::<f64>().ok();
                } else if let Some(v) = line.strip_prefix("state:") {
                    state = v.trim().to_lowercase();
                }
            }
            if percent.is_some() {
                return BatteryState {
                    percent,
                    charging: state == "charging" || state == "fully-charged",
                    present: true,
                };
            }
        }
    }

    // sysfs fallback — читаем /sys/class/power_supply/BAT0/uevent.
    let mut percent = None;
    let mut charging = false;
    let mut present = false;
    for idx in 0..=3 {
        let base = format!("/sys/class/power_supply/BAT{idx}");
        let uevent = std::path::Path::new(&base).join("uevent");
        if !uevent.exists() {
            continue;
        }
        present = true;
        if let Ok(txt) = fs::read_to_string(&uevent) {
            let mut energy_now: Option<f64> = None;
            let mut energy_full: Option<f64> = None;
            let mut cap: Option<f64> = None;
            for line in txt.lines() {
                if let Some(v) = line.strip_prefix("POWER_SUPPLY_CAPACITY=") {
                    cap = v.parse::<f64>().ok();
                } else if let Some(v) = line.strip_prefix("POWER_SUPPLY_ENERGY_NOW=") {
                    energy_now = v.parse::<f64>().ok();
                } else if let Some(v) = line.strip_prefix("POWER_SUPPLY_ENERGY_FULL=") {
                    energy_full = v.parse::<f64>().ok();
                } else if let Some(v) = line.strip_prefix("POWER_SUPPLY_STATUS=") {
                    let s = v.to_lowercase();
                    charging = s == "charging" || s == "full";
                }
            }
            if let Some(c) = cap {
                percent = Some(c.clamp(0.0, 100.0));
            } else if let (Some(now), Some(full)) = (energy_now, energy_full) {
                if full > 0.0 {
                    percent = Some((now / full * 100.0).clamp(0.0, 100.0));
                }
            }
            if percent.is_some() {
                break;
            }
        }
    }

    if present {
        BatteryState {
            percent,
            charging,
            present: true,
        }
    } else {
        BatteryState::unavailable()
    }
}

/// Имя иконки GTK-темы для текущего состояния батареи (battery-full/low/...).
pub fn battery_icon_name(state: &BatteryState) -> String {
    if !state.present {
        return "battery-missing".to_string();
    }
    let pct = state.percent.unwrap_or(0.0);
    let level = if pct >= 95.0 {
        "full"
    } else if pct >= 60.0 {
        "good"
    } else if pct >= 30.0 {
        "low"
    } else {
        "caution"
    };
    if state.charging {
        format!("battery-{level}-charging")
    } else {
        format!("battery-{level}")
    }
}

/// Возвращает список docklet-элементов, которые нужно показать в конце дока
/// по текущему конфигу. Порядок: батарея (если есть), затем корзина.
/// Батарея добавляется только если система реально имеет батарею — иначе
/// иконка «battery-missing» будет только сбивать с толку.
pub fn docklet_items(config: &DockConfig) -> Vec<DockItem> {
    let mut out = Vec::new();
    if config.show_battery {
        let state = read_battery();
        if state.present {
            let mut item = DockItem::new_battery();
            item.icon = battery_icon_name(&state);
            out.push(item);
        }
    }
    if config.show_trash {
        out.push(DockItem::new_trash());
    }
    out
}
