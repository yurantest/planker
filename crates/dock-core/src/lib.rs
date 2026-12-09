pub mod animation;
pub mod config;
pub mod desktop;
pub mod docklets;
pub mod environment;
pub mod i18n;
pub mod theme;

// Реэкспорт часто используемых типов i18n, чтобы бэкенды писали
// `use dock_core::{Lang, tr, trf, TextKey};` без отдельного пути.
pub use i18n::{current_lang, set_lang, tr, trf, Lang, TextKey};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendKind {
    Auto,
    Gtk,
    Qt,
}

impl Default for BackendKind {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DockPosition {
    Bottom,
    Top,
    Left,
    Right,
}

impl Default for DockPosition {
    fn default() -> Self {
        Self::Bottom
    }
}

impl DockPosition {
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HideMode {
    SmartOverlay,
    Autohide,
    AlwaysOnTop,
}

impl Default for HideMode {
    fn default() -> Self {
        Self::SmartOverlay
    }
}

/// Режим отображения содержимого папки.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FolderViewMode {
    /// Сетка (как в macOS Launchpad) — режим по умолчанию.
    Grid,
    /// Веер / линейка (как классический macOS Stack).
    Fan,
}

impl Default for FolderViewMode {
    fn default() -> Self {
        Self::Grid
    }
}

/// Стиль индикатора запущенного приложения (как в оригинальном Plank).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IndicatorStyle {
    /// Кружок (текущий стиль planker).
    Circle,
    /// Полоска у края — классический вид старого Plank.
    Underline,
}

impl Default for IndicatorStyle {
    fn default() -> Self {
        Self::Circle
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockItem {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub exec: String,

    #[serde(default)]
    pub is_separator: bool,

    #[serde(default)]
    pub running: bool,

    // --- Папки ---
    #[serde(default)]
    pub is_folder: bool,

    #[serde(default)]
    pub children: Vec<DockItem>,

    #[serde(default)]
    pub folder_view: FolderViewMode,

    /// Docklet — специальный системный элемент (корзина, батарея).
    /// Пустая строка = обычный ярлык приложения. Возможные значения:
    /// "trash" — корзина; "battery" — индикатор заряда батареи.
    /// У docklet'ов exec пустой, а поведение определяется gtk/Qt-бэкендом.
    #[serde(default)]
    pub docklet: String,
}

impl DockItem {
    /// Обычный ярлык приложения.
    pub fn new_app(
        id: impl Into<String>,
        name: impl Into<String>,
        icon: impl Into<String>,
        exec: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            icon: icon.into(),
            exec: exec.into(),
            is_separator: false,
            running: false,
            is_folder: false,
            children: Vec::new(),
            folder_view: FolderViewMode::Grid,
            docklet: String::new(),
        }
    }

    /// Папка с дочерними элементами.
    pub fn new_folder(
        id: impl Into<String>,
        name: impl Into<String>,
        children: Vec<DockItem>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            icon: "folder".to_string(),
            exec: String::new(),
            is_separator: false,
            running: false,
            is_folder: true,
            children,
            folder_view: FolderViewMode::Grid,
            docklet: String::new(),
        }
    }

    /// Разделитель.
    pub fn new_separator(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: "Separator".to_string(),
            icon: String::new(),
            exec: String::new(),
            is_separator: true,
            running: false,
            is_folder: false,
            children: Vec::new(),
            folder_view: FolderViewMode::Grid,
            docklet: String::new(),
        }
    }

    /// Docklet «Корзина» (Trash). ЛКМ — открыть, ПКМ — очистить.
    pub fn new_trash() -> Self {
        Self {
            id: "docklet-trash".to_string(),
            name: "Корзина".to_string(),
            icon: "user-trash".to_string(),
            exec: String::new(),
            is_separator: false,
            running: false,
            is_folder: false,
            children: Vec::new(),
            folder_view: FolderViewMode::Grid,
            docklet: "trash".to_string(),
        }
    }

    /// Docklet «Батарея» (Battery). ЛКМ — popover с процентом заряда.
    pub fn new_battery() -> Self {
        Self {
            id: "docklet-battery".to_string(),
            name: "Батарея".to_string(),
            icon: "battery".to_string(),
            exec: String::new(),
            is_separator: false,
            running: false,
            is_folder: false,
            children: Vec::new(),
            folder_view: FolderViewMode::Grid,
            docklet: "battery".to_string(),
        }
    }

    pub fn is_folder(&self) -> bool {
        self.is_folder
    }

    pub fn is_app(&self) -> bool {
        !self.is_separator && !self.is_folder
    }

    /// True для системного docklet'а (корзина, батарея).
    pub fn is_docklet(&self) -> bool {
        !self.docklet.is_empty()
    }
}
