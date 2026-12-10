use crate::{BackendKind, DockItem, DockPosition, FolderViewMode, HideMode, IndicatorStyle};
use crate::i18n::Lang;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockConfig {
    #[serde(default)]
    pub backend: BackendKind,
    #[serde(default)]
    pub position: DockPosition,
    #[serde(default)]
    pub hide_mode: HideMode,
    #[serde(default = "default_icon_size")]
    pub icon_size: f64,
    #[serde(default = "default_zoom_enabled")]
    pub zoom_enabled: bool,
    #[serde(default = "default_max_zoom_scale")]
    pub max_zoom_scale: f64,
    #[serde(default = "default_theme_name")]
    pub theme_name: String,
    #[serde(default)]
    pub indicator_style: IndicatorStyle,
    /// Показывать на доке незакреплённые, но «запущенные» приложения.
    /// По умолчанию выкл. — иначе в док попадают трей/фоновые процессы.
    #[serde(default)]
    pub show_unpinned_running: bool,
    /// Режим открытия новых папок: квадрат (Grid, как macOS Launchpad,
    /// по умолчанию) или линия/веер (Fan, как классический macOS Stack).
    /// Применяется к папкам, создаваемым перетаскиванием app→app; у каждой
    /// папки есть собственное поле folder_view, оно приоритетнее.
    #[serde(default)]
    pub default_folder_view: FolderViewMode,
    /// Считать приложения в трее (без окон) «запущенными» — у закреплённой
    /// иконки горит индикатор, даже если у программы нет окна. По умолчанию
    /// вкл.: так удобно добавлять трей-приложения, не разыскивая их в меню.
    /// Галочка в настройках отключает это поведение.
    #[serde(default = "default_show_tray_as_running")]
    pub show_tray_as_running: bool,
    /// Показывать docklet «Корзина» в конце дока.
    #[serde(default)]
    pub show_trash: bool,
    /// Показывать docklet «Батарея» в конце дока (только если батарея есть).
    #[serde(default)]
    pub show_battery: bool,
    /// Язык интерфейса (переводы строк в окне настроек, меню, popover'ах).
    /// Хранится как код ("ru"/"en"/...); при загрузке толерантно парсится.
    #[serde(default = "default_language")]
    pub language: Lang,
    /// Показывать названия приложений под иконками на панели. Увеличивает
    /// высоту панели на строку текста.
    #[serde(default)]
    pub show_app_names: bool,
    /// Включать диагностический вывод и запись debug.log. По умолчанию выключено.
    #[serde(default)]
    pub debug_logs: bool,
    /// Не вылезать доком, когда активно полноэкранное приложение (игра в
    /// Wine/Proton, полноэкранное видео, браузер в fullscreen). Полноэкранное
    /// окно захватывает весь монитор, и выезжающий док мешает / перехватывает
    /// мышь. По умолчанию вкл. — стандартное поведение десктопных панелей
    /// (KDE/GNOME тоже не показывают панель в fullscreen).
    #[serde(default = "default_suppress_in_fullscreen")]
    pub suppress_in_fullscreen: bool,
    #[serde(default = "default_items")]
    pub items: Vec<DockItem>,
}

fn default_icon_size() -> f64 {
    48.0
}

fn default_zoom_enabled() -> bool {
    true
}

fn default_max_zoom_scale() -> f64 {
    1.45
}

fn default_theme_name() -> String {
    "Default".to_string()
}

fn default_show_tray_as_running() -> bool {
    true
}

fn default_suppress_in_fullscreen() -> bool {
    true
}

fn default_language() -> Lang {
    Lang::Ru
}

fn default_items() -> Vec<DockItem> {
    vec![
        DockItem::new_app("terminal", "Terminal", "utilities-terminal", "foot"),
        DockItem::new_app("files", "Files", "system-file-manager", "thunar"),
    ]
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            backend: BackendKind::Auto,
            position: DockPosition::Bottom,
            hide_mode: HideMode::SmartOverlay,
            icon_size: default_icon_size(),
            zoom_enabled: default_zoom_enabled(),
            max_zoom_scale: default_max_zoom_scale(),
            theme_name: default_theme_name(),
            indicator_style: IndicatorStyle::default(),
            show_unpinned_running: false,
            show_tray_as_running: default_show_tray_as_running(),
            show_trash: false,
            show_battery: false,
            language: default_language(),
            show_app_names: false,
            debug_logs: false,
            suppress_in_fullscreen: default_suppress_in_fullscreen(),
            default_folder_view: FolderViewMode::default(),
            items: default_items(),
        }
    }
}

impl DockConfig {
    pub fn default_path() -> PathBuf {
        let base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("planker").join("config.json")
    }

    pub fn load_or_default(path: &Path) -> Self {
        if let Ok(content) = fs::read_to_string(path) {
            if let Ok(parsed) = serde_json::from_str::<Self>(&content) {
                return parsed;
            }
        }
        Self::default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| e.to_string())
    }
}
