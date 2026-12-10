use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_f64_rgba(self) -> (f64, f64, f64, f64) {
        (
            self.r as f64 / 255.0,
            self.g as f64 / 255.0,
            self.b as f64 / 255.0,
            self.a as f64 / 255.0,
        )
    }

    pub fn to_css_rgba(self) -> String {
        let (_, _, _, a) = self.to_f64_rgba();
        format!("rgba({}, {}, {}, {:.3})", self.r, self.g, self.b, a)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlankTheme {
    pub name: String,
    pub padding: f64,
    pub top_roundness: f64,
    pub bottom_roundness: f64,
    pub line_width: f64,
    pub indicator_size: f64,
    pub glow_size: f64,
    pub icon_shadow_size: f64,
    pub fill_start_color: RgbaColor,
    pub fill_end_color: RgbaColor,
    pub stroke_color: RgbaColor,
    pub glow_color: RgbaColor,
    pub badge_color: RgbaColor,
    // Оригинальные ключи Plank (dock.theme). Значения отступов — в «десятых от
    // IconSize» (как в upstream Plank); конвертируются в px через
    // normalize_for_icon_size. -1.0 = не задано темой.
    pub horiz_padding: f64,
    pub top_padding: f64,
    pub bottom_padding: f64,
    pub item_padding: f64,
    pub outer_stroke_color: RgbaColor,
    pub inner_stroke_color: RgbaColor,
}

impl Default for PlankTheme {
    fn default() -> Self {
        Self {
            name: "Default".to_string(),
            padding: 8.0,
            top_roundness: 14.0,
            bottom_roundness: 14.0,
            line_width: 1.0,
            indicator_size: 4.0,
            glow_size: 6.0,
            icon_shadow_size: 2.0,
            fill_start_color: RgbaColor::new(26, 29, 36, 225),
            fill_end_color: RgbaColor::new(18, 20, 26, 235),
            stroke_color: RgbaColor::new(255, 255, 255, 45),
            glow_color: RgbaColor::new(96, 165, 250, 90),
            badge_color: RgbaColor::new(96, 165, 250, 255),
            horiz_padding: -1.0,
            top_padding: -1.0,
            bottom_padding: -1.0,
            item_padding: -1.0,
            outer_stroke_color: RgbaColor::new(255, 255, 255, 45),
            inner_stroke_color: RgbaColor::new(255, 255, 255, 45),
        }
    }
}

impl PlankTheme {
    pub fn to_gtk_settings_css(&self) -> String {
        let bg = self.fill_start_color.to_css_rgba();
        let fg = "rgba(240, 244, 248, 0.96)";
        let border = self.stroke_color.to_css_rgba();
        let accent = self.badge_color.to_css_rgba();
        format!(
            "window.planker-settings-win {{ background-color: {bg}; color: {fg}; }}
             .settings-title {{ font-size: 15px; font-weight: 700; color: {fg}; }}
             .settings-subtitle {{ font-size: 12px; opacity: 0.78; color: {fg}; }}
             .settings-card {{ padding: 12px; border-radius: 10px; border: 1px solid {border}; background-color: rgba(255, 255, 255, 0.04); }}
             button.suggested-action {{ background-color: {accent}; color: #0b111a; font-weight: 600; }}"
        )
    }

    pub fn to_qt_stylesheet(&self) -> String {
        let bg = self.fill_start_color.to_css_rgba();
        let border = self.stroke_color.to_css_rgba();
        let accent = self.badge_color.to_css_rgba();
        format!(
            "QWidget {{ background-color: {bg}; color: #f0f4f8; }}
             QTabWidget::pane {{ border: 1px solid {border}; border-radius: 8px; }}
             QPushButton#primary {{ background-color: {accent}; color: #0b111a; border-radius: 6px; padding: 6px 14px; font-weight: bold; }}"
        )
    }

    /// CSS для popover папки: фон и обводка в тон активной теме дока,
    /// чтобы «стеклянный» квадрат и само окошко с иконками были одного
    /// оттенка с панелью. Используется и в GTK-, и в Qt-бэкенде (строка CSS).
    pub fn to_folder_popover_css(&self) -> String {
        // Полупрозрачный фон — градиент fill_start→fill_end темы, как у дока.
        let bg_start = self.fill_start_color.to_css_rgba();
        let bg_end = self.fill_end_color.to_css_rgba();
        let border = self.stroke_color.to_css_rgba();
        let fg = "rgba(240, 244, 248, 0.96)";
        let accent = self.badge_color.to_css_rgba();
        format!(
            "popover.folder-popover > contents {{
                 background-image: linear-gradient(to bottom, {bg_start}, {bg_end});
                 border: 1px solid {border};
                 border-radius: 12px;
                 padding: 6px;
             }}
             popover.folder-popover > arrow {{
                 background-color: {bg_start};
                 border-color: {border};
             }}
             popover.folder-popover button.folder-app {{
                 background-color: rgba(255, 255, 255, 0.04);
                 border: 1px solid {border};
                 border-radius: 10px;
                 color: {fg};
             }}
             popover.folder-popover button.folder-app:hover {{
                 background-color: {accent};
                 color: #0b111a;
             }}
             popover.folder-popover label.folder-app-name {{
                 color: {fg};
                 font-size: 11px;
             }}"
        )
    }

    /// Цвета для отрисовки иконки папки через Cairo (gtk-бэкенд): glass-фон
    /// в тон темы. Возвращает (fill_rgba, stroke_rgba) — готовые к set_source.
    /// Возвращаем как (r,g,b,a) в f64, чтобы бэкенд не зависел от RgbaColor.
    pub fn folder_icon_glass_colors(&self) -> (f64, f64, f64, f64, f64, f64, f64, f64) {
        let f = self.fill_start_color.to_f64_rgba();
        let s = self.stroke_color.to_f64_rgba();
        // fill — чуть прозрачнее (0.55), чтобы сквозь стекло виднелись миниатюры;
        // stroke — насыщеннее (0.9), чтобы рамка читалась.
        (f.0, f.1, f.2, f.3 * 0.55, s.0, s.1, s.2, s.3 * 0.9)
    }

    /// Конвертирует «сырые» значения отступов Plank (в десятых от IconSize) в px,
    /// используя известный размер иконки. Вызывается после load_dock_theme, когда
    /// config.icon_size уже известен. Если тема не задала отступы — padding
    /// остаётся как в Default (или из legacy-ключа Padding).
    pub fn normalize_for_icon_size(&mut self, icon_size: f64) {
        let raw = if self.item_padding >= 0.0 {
            Some(self.item_padding)
        } else if self.horiz_padding >= 0.0 {
            Some(self.horiz_padding)
        } else {
            None
        };
        if let Some(r) = raw {
            self.padding = r * icon_size / 10.0;
        }
    }
}

fn parse_rgba(val: &str) -> Option<RgbaColor> {
    let v = val.trim();
    if let Some(h) = v.strip_prefix('#') {
        let h = h.trim();
        return match h.len() {
            6 => Some(RgbaColor::new(
                u8::from_str_radix(&h[0..2], 16).ok()?,
                u8::from_str_radix(&h[2..4], 16).ok()?,
                u8::from_str_radix(&h[4..6], 16).ok()?,
                255,
            )),
            8 => Some(RgbaColor::new(
                u8::from_str_radix(&h[0..2], 16).ok()?,
                u8::from_str_radix(&h[2..4], 16).ok()?,
                u8::from_str_radix(&h[4..6], 16).ok()?,
                u8::from_str_radix(&h[6..8], 16).ok()?,
            )),
            _ => None,
        };
    }
    // Plank использует "r;g;b;a" (иногда "r;;g;;b;;a"); допускаем также запятую.
    let cleaned = v.replace(";;", ";");
    let parts: Vec<&str> = cleaned
        .split([';', ','])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    match parts.len() {
        3 | 4 => {
            let r = parts[0].parse::<u8>().ok()?;
            let g = parts[1].parse::<u8>().ok()?;
            let b = parts[2].parse::<u8>().ok()?;
            let a = parts.get(3).and_then(|s| s.parse::<u8>().ok()).unwrap_or(255);
            Some(RgbaColor::new(r, g, b, a))
        }
        _ => None,
    }
}

pub fn discover_themes() -> Vec<String> {
    let mut names = vec!["Default".to_string()];
    let mut dirs = vec![
        user_themes_dir(),
        PathBuf::from("/usr/share/plank/themes"),
        PathBuf::from("/usr/share/planker/themes"),
    ];
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        dirs.insert(0, home.join(".local/share/plank/themes"));
    }
    for dir in dirs {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() && p.join("dock.theme").is_file() {
                    if let Some(n) = entry.file_name().to_str() {
                        if !names.iter().any(|existing| existing.eq_ignore_ascii_case(n)) {
                            names.push(n.to_string());
                        }
                    }
                }
            }
        }
    }
    names
}

pub fn resolve_theme_file(theme_name: &str) -> Option<PathBuf> {
    if theme_name.eq_ignore_ascii_case("default") {
        return None;
    }
    let mut dirs = vec![
        user_themes_dir(),
        PathBuf::from("/usr/share/plank/themes"),
        PathBuf::from("/usr/share/planker/themes"),
    ];
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        dirs.insert(0, home.join(".local/share/plank/themes"));
    }
    for dir in &dirs {
        let exact = dir.join(theme_name).join("dock.theme");
        if exact.is_file() {
            return Some(exact);
        }
    }
    for dir in &dirs {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    if let Some(n) = entry.file_name().to_str() {
                        if n.eq_ignore_ascii_case(theme_name) {
                            let tf = p.join("dock.theme");
                            if tf.is_file() {
                                return Some(tf);
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn load_dock_theme(path: &Path) -> PlankTheme {
    let mut theme = PlankTheme::default();
    if let Some(parent) = path.parent() {
        if let Some(name) = parent.file_name().and_then(|s| s.to_str()) {
            theme.name = name.to_string();
        }
    }
    let Ok(content) = fs::read_to_string(path) else {
        return theme;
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
                "TopRoundness" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.top_roundness = n;
                    }
                }
                "BottomRoundness" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.bottom_roundness = n;
                    }
                }
                "LineWidth" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.line_width = n;
                    }
                }
                "IndicatorSize" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.indicator_size = n;
                    }
                }
                "Padding" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.padding = n;
                    }
                }
                "HorizPadding" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.horiz_padding = n;
                    }
                }
                "TopPadding" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.top_padding = n;
                    }
                }
                "BottomPadding" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.bottom_padding = n;
                    }
                }
                "ItemPadding" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.item_padding = n;
                    }
                }
                "GlowSize" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.glow_size = n;
                    }
                }
                "IconShadowSize" => {
                    if let Ok(n) = val.parse::<f64>() {
                        theme.icon_shadow_size = n;
                    }
                }
                "FillStartColor" => {
                    if let Some(c) = parse_rgba(val) {
                        theme.fill_start_color = c;
                    }
                }
                "FillEndColor" => {
                    if let Some(c) = parse_rgba(val) {
                        theme.fill_end_color = c;
                    }
                }
                "StrokeColor" => {
                    if let Some(c) = parse_rgba(val) {
                        theme.stroke_color = c;
                        theme.outer_stroke_color = c;
                    }
                }
                "OuterStrokeColor" => {
                    if let Some(c) = parse_rgba(val) {
                        theme.outer_stroke_color = c;
                        theme.stroke_color = c;
                    }
                }
                "InnerStrokeColor" => {
                    if let Some(c) = parse_rgba(val) {
                        theme.inner_stroke_color = c;
                    }
                }
                "GlowColor" => {
                    if let Some(c) = parse_rgba(val) {
                        theme.glow_color = c;
                    }
                }
                "BadgeColor" => {
                    if let Some(c) = parse_rgba(val) {
                        theme.badge_color = c;
                    }
                }
                _ => {}
            }
        }
    }
    theme
}

/// Путь к пользовательской папке тем planker: $XDG_DATA_HOME/planker/themes
/// (по умолчанию ~/.local/share/planker/themes). Создаётся при первом запуске.
pub fn user_themes_dir() -> PathBuf {
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("planker").join("themes")
}

/// Гарантирует, что пользовательская папка тем существует, и при первом запуске
/// кладёт туда несколько встроенных тем в формате Plank `dock.theme`. Без этого
/// на машине без оригинального Plank `discover_themes()` вернёт только «Default»,
/// а цикл, читающий ~/.local/share/plank/themes, ничего не найдёт.
///
/// Идемпотентно: существующие темы не перезаписываются — пользовательские правки
/// сохраняются. Возвращает путь к папке (для логов).
pub fn ensure_user_themes_dir() -> PathBuf {
    let dir = user_themes_dir();
    // Создаём саму папку тем (и все родительские).
    let _ = fs::create_dir_all(&dir);
    // Сиём встроенные темы только при их отсутствии.
    for (name, content) in builtin_themes() {
        let theme_dir = dir.join(name);
        if theme_dir.join("dock.theme").exists() {
            continue;
        }
        let _ = fs::create_dir_all(&theme_dir);
        let _ = fs::write(theme_dir.join("dock.theme"), content);
    }
    dir
}

/// Встроенные темы в формате Plank `dock.theme`. Кладутся в пользовательскую
/// папку при первом запуске, чтобы был выбор хотя бы из нескольких оттенков
/// стекла панели без необходимости ставить оригинальный Plank.
fn builtin_themes() -> Vec<(&'static str, &'static str)> {
    vec![
        // Default — тёмное стекло, как Plank по умолчанию.
        ("Default", "\
# Платформа темы Plank (встроенная в planker)
[PlankDockItem]
TopRoundness=14
BottomRoundness=14
LineWidth=1
IndicatorSize=4
GlowSize=6
IconShadowSize=2
Padding=8
HorizPadding=4
TopPadding=2
BottomPadding=2
ItemPadding=2
FillStartColor=26;29;36;225
FillEndColor=18;20;26;235
StrokeColor=255;255;255;45
OuterStrokeColor=255;255;255;45
InnerStrokeColor=255;255;255;45
GlowColor=96;165;250;90
BadgeColor=96;165;250;255
"),
        // Light — светлое стекло.
        ("Light", "\
[PlankDockItem]
TopRoundness=14
BottomRoundness=14
LineWidth=1
IndicatorSize=4
GlowSize=6
IconShadowSize=2
Padding=8
HorizPadding=4
TopPadding=2
BottomPadding=2
ItemPadding=2
FillStartColor=245;247;250;220
FillEndColor=232;236;240;230
StrokeColor=60;70;84;60
OuterStrokeColor=60;70;84;60
InnerStrokeColor=255;255;255;90
GlowColor=96;165;250;90
BadgeColor=96;165;250;255
"),
        // Glass — сильная прозрачность, акцент бирюзовый.
        ("Glass", "\
[PlankDockItem]
TopRoundness=16
BottomRoundness=16
LineWidth=1
IndicatorSize=4
GlowSize=8
IconShadowSize=2
Padding=8
HorizPadding=4
TopPadding=2
BottomPadding=2
ItemPadding=2
FillStartColor=30;40;52;150
FillEndColor=22;30;42;170
StrokeColor=125;211;252;70
OuterStrokeColor=125;211;252;70
InnerStrokeColor=255;255;255;55
GlowColor=45;212;191;100
BadgeColor=45;212;191;255
"),
        // Mono — почти чёрный мат.
        ("Mono", "\
[PlankDockItem]
TopRoundness=12
BottomRoundness=12
LineWidth=1
IndicatorSize=4
GlowSize=4
IconShadowSize=2
Padding=8
HorizPadding=4
TopPadding=2
BottomPadding=2
ItemPadding=2
FillStartColor=10;12;16;240
FillEndColor=6;8;12;245
StrokeColor=255;255;255;30
OuterStrokeColor=255;255;255;30
InnerStrokeColor=255;255;255;30
GlowColor=250;204;21;80
BadgeColor=250;204;21;255
"),
    ]
}

/// Пытается определить имя текущей системной темы (например, `Nordic Dark`, `Breeze-Dark`, `Adwaita`)
/// из переменных окружения, `gsettings` или конфигов GTK/XFCE/KDE.
pub fn detect_system_theme_name() -> Option<String> {
    for var in ["GTK_THEME", "PLANK_SYSTEM_THEME"] {
        if let Ok(v) = env::var(var) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                let base = trimmed.split(':').next().unwrap_or(trimmed).trim();
                if !base.is_empty() {
                    return Some(base.to_string());
                }
            }
        }
    }

    if let Ok(out) = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "gtk-theme"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout)
                .trim()
                .trim_matches('\'')
                .trim_matches('"')
                .trim()
                .to_string();
            if !s.is_empty() && s != "default" {
                return Some(s);
            }
        }
    }

    if let Ok(out) = Command::new("xfconf-query")
        .args(["-c", "xsettings", "-p", "/Net/ThemeName"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }

    if let Some(home) = env::var_os("HOME") {
        let home_path = PathBuf::from(home);
        for gtk_cfg in [
            home_path.join(".config/gtk-4.0/settings.ini"),
            home_path.join(".config/gtk-3.0/settings.ini"),
        ] {
            if let Ok(content) = fs::read_to_string(&gtk_cfg) {
                for line in content.lines() {
                    let line = line.trim();
                    if let Some(rest) = line.strip_prefix("gtk-theme-name") {
                        let val = rest.trim_start_matches([' ', '=']).trim().trim_matches('"');
                        if !val.is_empty() {
                            return Some(val.to_string());
                        }
                    }
                }
            }
        }

        let kdeglobals = home_path.join(".config/kdeglobals");
        if let Ok(content) = fs::read_to_string(&kdeglobals) {
            for line in content.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix("LookAndFeelPackage=") {
                    let val = rest.trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
                if let Some(rest) = line.strip_prefix("Name=") {
                    let val = rest.trim();
                    if !val.is_empty()
                        && (val.to_ascii_lowercase().contains("nordic")
                            || val.to_ascii_lowercase().contains("breeze"))
                    {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }

    None
}
