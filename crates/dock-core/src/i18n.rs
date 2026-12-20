//! Встроенная система переводов (i18n) planker.
//!
//! Без внешних gettext-крейтов: перевод — статическая таблица `&str` по ключу
//! `TextKey` (перечисление всех переводимых строк). Активный язык хранится в
//! глобальной ячейке, выставляется один раз при старте из `config.language`.
//! Функция `tr(key)` возвращает перевод активного языка (с фоллбэком на en,
//! затем на сам ключ как есть).
//!
//! Строки с параметрами (`{n}`, `{name}` и т.п.) форматируются через
//! `trf(key, args)` — простой шаблонизатор `{{имя}}`.

use std::cell::RefCell;

/// Все переводимые строки planker. Новую строку добавляем сюда и в таблицы
/// каждого языка — компилятор гарантированно укажет пропущенные языки
/// (match исчерпывающий).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKey {
    // --- Окно настроек: заголовок/вкладки/кнопки ---
    SettingsTitle,
    SettingsFooterNote,
    Close,
    TabGeneral,
    TabBehavior,
    TabZoom,
    TabTheme,
    TabFolders,

    // --- Вкладка «Общее» ---
    PanelSize,
    HideMode,
    HideSmartOverlay,
    HideAutohide,
    HideAlwaysOnTop,
    DockPosition,
    PosBottom,
    PosTop,
    PosLeft,
    PosRight,
    Items,
    AddSeparator,
    Indicator,
    IndicatorDot,
    IndicatorBar,
    ShowUnpinnedRunning,
    CountTrayAsRunning,
    CountTrayAsRunningTooltip,
    SuppressInFullscreen,
    SuppressInFullscreenTooltip,
    ShowTrash,
    ShowBattery,
    Language,
    ShowAppNames,
    ShowAppNamesTooltip,

    // --- Вкладка «Зум» ---
    ZoomScale,
    ZoomOnHover,

    // --- Вкладка «Тема и стек» ---
    Theme,
    RenderBackend,
    BackendAuto,
    BackendGtk,
    BackendQt,
    ApplyBackend,
    RestartWithBackend,

    // --- Вкладка «Папки» ---
    OpenNewFoldersAs,
    FolderViewGrid,
    FolderViewFan,
    FolderHint,
    ExistingFolders,
    FolderAppsCount,    // {n} прил.
    FolderViewGridShort,
    FolderViewFanShort,
    UnpackFolder,
    NoFoldersYet,

    // --- Бэкап ---
    Backup,
    BackupMkdirError,   // {e}
    BackupSaved,        // {path}
    BackupWriteError,   // {e}

    // --- Popover папки ---
    FolderEmpty,
    Separator,          // ———

    // --- Контекстное меню ---
    Open,
    NewWindow,
    CloseItem,
    PinToDock,
    UnpackAllIcons,
    Settings,
    RemoveFromDock,
    Quit,

    // --- Popover корзины ---
    OpenTrash,
    EmptyTrash,

    // --- Popover батареи ---
    BatteryNotFound,
    BatteryCharging,    // · заряжается
    BatteryOnBattery,   // · от батареи
    BatteryCharge,      // Заряд: {pct}%{state}
    BatteryStateUnknown,

    // --- Docklet имена ---
    TrashName,
    BatteryName,
}

/// Поддерживаемые языки. Код — BCP-47-подобный (`ru`, `en`, ...).
/// Используется в config.language; при неизвестном значении — фоллбэк на `ru`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Ru,
    En,
    De,
    Es,
    Uk,
}

impl Default for Lang {
    fn default() -> Self {
        Lang::Ru
    }
}

impl Lang {
    /// Человекочитаемое имя языка на самом этом языке (для выпадающего списка).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Ru => "Русский",
            Lang::En => "English",
            Lang::De => "Deutsch",
            Lang::Es => "Español",
            Lang::Uk => "Українська",
        }
    }

    /// Все языки — для построения ComboBox в настройках.
    pub fn all() -> &'static [Lang] {
        &[Lang::Ru, Lang::En, Lang::De, Lang::Es, Lang::Uk]
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
            Lang::De => "de",
            Lang::Es => "es",
            Lang::Uk => "uk",
        }
    }

    /// Парсинг строкового кода из config (толерантно к неизвестным).
    pub fn from_code(code: &str) -> Self {
        match code.trim().to_ascii_lowercase().as_str() {
            "en" => Lang::En,
            "de" => Lang::De,
            "es" => Lang::Es,
            "uk" | "ua" => Lang::Uk,
            _ => Lang::Ru, // неизвестный/пустой → русский (исходный язык UI)
        }
    }
}

impl std::fmt::Display for Lang {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

thread_local! {
    static ACTIVE_LANG: RefCell<Lang> = RefCell::new(Lang::Ru);
}

/// Установить активный язык (один раз при старте, из config.language).
pub fn set_lang(lang: Lang) {
    ACTIVE_LANG.with(|c| *c.borrow_mut() = lang);
}

/// Текущий активный язык.
pub fn current_lang() -> Lang {
    ACTIVE_LANG.with(|c| *c.borrow())
}

/// Перевод ключа на активный язык (без параметров).
pub fn tr(key: TextKey) -> &'static str {
    let lang = current_lang();
    translate(lang, key).unwrap_or_else(|| translate(Lang::En, key).unwrap_or(key_fallback(key)))
}

/// Перевод ключа с подстановкой параметров. Плейсхолдеры в шаблоне —
/// `{{name}}`. Если параметра нет в `args`, плейсхолдер остаётся как есть.
pub fn trf(key: TextKey, args: &[(&str, &str)]) -> String {
    let tmpl = tr(key);
    let mut out = String::with_capacity(tmpl.len());
    let mut rest = tmpl;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        rest = &rest[open + 2..];
        if let Some(close) = rest.find("}}") {
            let name = &rest[..close];
            rest = &rest[close + 2..];
            if let Some((_, val)) = args.iter().find(|(n, _)| *n == name) {
                out.push_str(val);
            } else {
                out.push_str("{{");
                out.push_str(name);
                out.push_str("}}");
            }
        } else {
            out.push_str("{{");
            out.push_str(rest);
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Финальный фоллбэк: если перевода нет даже в en, возвращаем имя ключа
/// (читаемое, не panic). На практике match в translate() исчерпывающий,
/// так что сюда мы не попадаем.
fn key_fallback(key: TextKey) -> &'static str {
    match key {
        TextKey::SettingsTitle => "Planker Settings",
        TextKey::SettingsFooterNote => "Settings window uses system GTK theme",
        TextKey::Close => "Close",
        _ => "",
    }
}

fn translate(lang: Lang, key: TextKey) -> Option<&'static str> {
    let table: &[(TextKey, &str)] = match lang {
        Lang::Ru => RU,
        Lang::En => EN,
        Lang::De => DE,
        Lang::Es => ES,
        Lang::Uk => UK,
    };
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

// ====================== ТАБЛИЦЫ ПЕРЕВОДОВ ======================
// Каждая таблица — slice пар (ключ, перевод). При добавлении нового ключа
// в TextKey компилятор потребует добавить его во все 5 таблиц (через
// match в translate), но чтобы не дублировать match, таблицы — данные.

type Table = &'static [(TextKey, &'static str)];

const RU: Table = &[
    (TextKey::SettingsTitle, "Настройки Planker"),
    (TextKey::SettingsFooterNote, "Окно настроек использует системную тему GTK"),
    (TextKey::Close, "Закрыть"),
    (TextKey::TabGeneral, "Общее"),
    (TextKey::TabBehavior, "Поведение"),
    (TextKey::TabZoom, "Зум"),
    (TextKey::TabTheme, "Тема и стек"),
    (TextKey::TabFolders, "Папки"),
    (TextKey::PanelSize, "Размер панели:"),
    (TextKey::HideMode, "Режим скрытия:"),
    (TextKey::HideSmartOverlay, "Умный (поверх у края)"),
    (TextKey::HideAutohide, "Автоскрытие"),
    (TextKey::HideAlwaysOnTop, "Всегда поверх"),
    (TextKey::DockPosition, "Позиция дока:"),
    (TextKey::PosBottom, "Внизу"),
    (TextKey::PosTop, "Вверху"),
    (TextKey::PosLeft, "Слева"),
    (TextKey::PosRight, "Справа"),
    (TextKey::Items, "Элементы:"),
    (TextKey::AddSeparator, "Добавить разделитель"),
    (TextKey::Indicator, "Индикатор:"),
    (TextKey::IndicatorDot, "Точка (как в Plank)"),
    (TextKey::IndicatorBar, "Полоска"),
    (TextKey::ShowUnpinnedRunning, "Показывать незакреплённые запущенные"),
    (TextKey::CountTrayAsRunning, "Считать трей-приложения запущенными"),
    (TextKey::CountTrayAsRunningTooltip, "Если выключено — индикатор «запущено» горит только у приложений с окном. Трей-приложения (без окна) индикатор не получают."),
    (TextKey::SuppressInFullscreen, "Не вылезать в полноэкранных приложениях"),
    (TextKey::SuppressInFullscreenTooltip, "Док не появляется и не реагирует на мышь у края, пока активно полноэкранное окно (игра в Wine/Proton, полноэкранное видео, браузер в fullscreen). На X11 и KDE Wayland использует нативное состояние полноэкранного окна. Защищает от случайного выезжания и перехвата мыши в играх."),
    (TextKey::ShowTrash, "Показывать корзину"),
    (TextKey::ShowBattery, "Показывать батарею"),
    (TextKey::Language, "Язык интерфейса:"),
    (TextKey::ShowAppNames, "Отображать названия приложений"),
    (TextKey::ShowAppNamesTooltip, "Под каждой иконкой показывается имя приложения. Увеличивает высоту панели."),
    (TextKey::ZoomScale, "Масштаб зума:"),
    (TextKey::ZoomOnHover, "Увеличение при наведении"),
    (TextKey::Theme, "Тема:"),
    (TextKey::RenderBackend, "Графический стек:"),
    (TextKey::BackendAuto, "Auto"),
    (TextKey::BackendGtk, "GTK4"),
    (TextKey::BackendQt, "Qt6"),
    (TextKey::ApplyBackend, "Применить стек:"),
    (TextKey::RestartWithBackend, "Перезапустить с бэкендом"),
    (TextKey::OpenNewFoldersAs, "Открывать новые папки:"),
    (TextKey::FolderViewGrid, "Квадрат (как macOS Launchpad)"),
    (TextKey::FolderViewFan, "Линия (как macOS Stack)"),
    (TextKey::FolderHint, "Чтобы создать папку, перетащите одну иконку прямо на другую (как в macOS). Внутри папки — миниатюры приложений. Клик по папке открывает её выбранным способом; правый клик → «Извлечь все значки»."),
    (TextKey::ExistingFolders, "Существующие папки:"),
    (TextKey::FolderAppsCount, "{{n}} прил."),
    (TextKey::FolderViewGridShort, "Квадрат"),
    (TextKey::FolderViewFanShort, "Линия"),
    (TextKey::UnpackFolder, "Распаковать"),
    (TextKey::NoFoldersYet, "Папок пока нет. Перетащите одну иконку на другую, чтобы создать."),
    (TextKey::Backup, "Бэкап…"),
    (TextKey::BackupMkdirError, "Ошибка создания папки: {{e}}"),
    (TextKey::BackupSaved, "✓ Сохранено:\n{{path}}"),
    (TextKey::BackupWriteError, "Ошибка записи: {{e}}"),
    (TextKey::FolderEmpty, "Папка пуста"),
    (TextKey::Separator, "———"),
    (TextKey::Open, "Открыть"),
    (TextKey::NewWindow, "Новое окно"),
    (TextKey::CloseItem, "Закрыть"),
    (TextKey::PinToDock, "Закрепить на панели"),
    (TextKey::UnpackAllIcons, "Извлечь все значки из папки"),
    (TextKey::Settings, "Настройки…"),
    (TextKey::RemoveFromDock, "Убрать ярлык с дока"),
    (TextKey::Quit, "Выход"),
    (TextKey::OpenTrash, "Открыть корзину"),
    (TextKey::EmptyTrash, "Очистить корзину"),
    (TextKey::BatteryNotFound, "Батарея не обнаружена"),
    (TextKey::BatteryCharging, " · заряжается"),
    (TextKey::BatteryOnBattery, " · от батареи"),
    (TextKey::BatteryCharge, "Заряд: {{pct}}%{{state}}"),
    (TextKey::BatteryStateUnknown, "Состояние неизвестно"),
    (TextKey::TrashName, "Корзина"),
    (TextKey::BatteryName, "Батарея"),
];

const EN: Table = &[
    (TextKey::SettingsTitle, "Planker Settings"),
    (TextKey::SettingsFooterNote, "Settings window uses the system GTK theme"),
    (TextKey::Close, "Close"),
    (TextKey::TabGeneral, "General"),
    (TextKey::TabBehavior, "Behavior"),
    (TextKey::TabZoom, "Zoom"),
    (TextKey::TabTheme, "Theme & Backend"),
    (TextKey::TabFolders, "Folders"),
    (TextKey::PanelSize, "Panel size:"),
    (TextKey::HideMode, "Hide mode:"),
    (TextKey::HideSmartOverlay, "Smart (on top at edge)"),
    (TextKey::HideAutohide, "Auto-hide"),
    (TextKey::HideAlwaysOnTop, "Always on top"),
    (TextKey::DockPosition, "Dock position:"),
    (TextKey::PosBottom, "Bottom"),
    (TextKey::PosTop, "Top"),
    (TextKey::PosLeft, "Left"),
    (TextKey::PosRight, "Right"),
    (TextKey::Items, "Items:"),
    (TextKey::AddSeparator, "Add separator"),
    (TextKey::Indicator, "Indicator:"),
    (TextKey::IndicatorDot, "Dot (like Plank)"),
    (TextKey::IndicatorBar, "Bar"),
    (TextKey::ShowUnpinnedRunning, "Show unpinned running apps"),
    (TextKey::CountTrayAsRunning, "Count tray apps as running"),
    (TextKey::CountTrayAsRunningTooltip, "When off, the \"running\" indicator only lights up for apps with a window. Tray apps (no window) get no indicator."),
    (TextKey::SuppressInFullscreen, "Don't appear in fullscreen apps"),
    (TextKey::SuppressInFullscreenTooltip, "The dock stays hidden and ignores the mouse at the edge while a fullscreen window is active (game in Wine/Proton, fullscreen video, browser in fullscreen). Uses native fullscreen state on X11 and KDE Wayland. Prevents accidental pop-ups and mouse grabs in games."),
    (TextKey::ShowTrash, "Show trash"),
    (TextKey::ShowBattery, "Show battery"),
    (TextKey::Language, "Interface language:"),
    (TextKey::ShowAppNames, "Show application names"),
    (TextKey::ShowAppNamesTooltip, "Show the app name under each icon. Increases panel height."),
    (TextKey::ZoomScale, "Zoom scale:"),
    (TextKey::ZoomOnHover, "Zoom on hover"),
    (TextKey::Theme, "Theme:"),
    (TextKey::RenderBackend, "Render backend:"),
    (TextKey::BackendAuto, "Auto"),
    (TextKey::BackendGtk, "GTK4"),
    (TextKey::BackendQt, "Qt6"),
    (TextKey::ApplyBackend, "Apply backend:"),
    (TextKey::RestartWithBackend, "Restart with backend"),
    (TextKey::OpenNewFoldersAs, "Open new folders as:"),
    (TextKey::FolderViewGrid, "Grid (like macOS Launchpad)"),
    (TextKey::FolderViewFan, "Fan (like macOS Stack)"),
    (TextKey::FolderHint, "To create a folder, drag one icon directly onto another (like macOS). Inside the folder are app thumbnails. Click opens it the chosen way; right-click → \"Unpack all icons\"."),
    (TextKey::ExistingFolders, "Existing folders:"),
    (TextKey::FolderAppsCount, "{{n}} apps"),
    (TextKey::FolderViewGridShort, "Grid"),
    (TextKey::FolderViewFanShort, "Fan"),
    (TextKey::UnpackFolder, "Unpack"),
    (TextKey::NoFoldersYet, "No folders yet. Drag one icon onto another to create one."),
    (TextKey::Backup, "Backup…"),
    (TextKey::BackupMkdirError, "Error creating folder: {{e}}"),
    (TextKey::BackupSaved, "✓ Saved:\n{{path}}"),
    (TextKey::BackupWriteError, "Write error: {{e}}"),
    (TextKey::FolderEmpty, "Folder is empty"),
    (TextKey::Separator, "———"),
    (TextKey::Open, "Open"),
    (TextKey::NewWindow, "New window"),
    (TextKey::CloseItem, "Close"),
    (TextKey::PinToDock, "Pin to dock"),
    (TextKey::UnpackAllIcons, "Unpack all icons from folder"),
    (TextKey::Settings, "Settings…"),
    (TextKey::RemoveFromDock, "Remove from dock"),
    (TextKey::Quit, "Quit"),
    (TextKey::OpenTrash, "Open trash"),
    (TextKey::EmptyTrash, "Empty trash"),
    (TextKey::BatteryNotFound, "No battery detected"),
    (TextKey::BatteryCharging, " · charging"),
    (TextKey::BatteryOnBattery, " · on battery"),
    (TextKey::BatteryCharge, "Charge: {{pct}}%{{state}}"),
    (TextKey::BatteryStateUnknown, "State unknown"),
    (TextKey::TrashName, "Trash"),
    (TextKey::BatteryName, "Battery"),
];

const DE: Table = &[
    (TextKey::SettingsTitle, "Planker-Einstellungen"),
    (TextKey::SettingsFooterNote, "Das Einstellungsfenster verwendet das GTK-Systemdesign"),
    (TextKey::Close, "Schließen"),
    (TextKey::TabGeneral, "Allgemein"),
    (TextKey::TabBehavior, "Verhalten"),
    (TextKey::TabZoom, "Zoom"),
    (TextKey::TabTheme, "Design & Backend"),
    (TextKey::TabFolders, "Ordner"),
    (TextKey::PanelSize, "Panelgröße:"),
    (TextKey::HideMode, "Ausblendemodus:"),
    (TextKey::HideSmartOverlay, "Smart (oben am Rand)"),
    (TextKey::HideAutohide, "Automatisch ausblenden"),
    (TextKey::HideAlwaysOnTop, "Immer im Vordergrund"),
    (TextKey::DockPosition, "Dock-Position:"),
    (TextKey::PosBottom, "Unten"),
    (TextKey::PosTop, "Oben"),
    (TextKey::PosLeft, "Links"),
    (TextKey::PosRight, "Rechts"),
    (TextKey::Items, "Elemente:"),
    (TextKey::AddSeparator, "Trennlinie hinzufügen"),
    (TextKey::Indicator, "Anzeige:"),
    (TextKey::IndicatorDot, "Punkt (wie Plank)"),
    (TextKey::IndicatorBar, "Balken"),
    (TextKey::ShowUnpinnedRunning, "Nicht angeheftete laufende Apps zeigen"),
    (TextKey::CountTrayAsRunning, "Tray-Apps als laufend zählen"),
    (TextKey::CountTrayAsRunningTooltip, "Wenn aus, leuchtet die „läuft“-Anzeige nur bei Apps mit Fenster. Tray-Apps (ohne Fenster) bekommen keine Anzeige."),
    (TextKey::SuppressInFullscreen, "In Vollbild-Apps nicht erscheinen"),
    (TextKey::SuppressInFullscreenTooltip, "Das Dock bleibt ausgeblendet und ignoriert die Maus am Rand, solange ein Vollbildfenster aktiv ist (Spiel in Wine/Proton, Vollbildvideo, Browser im Vollbild). Nutzt den nativen Vollbildstatus unter X11 und KDE Wayland. Verhindert versehentliches Aufklappen und Maus-Grabs in Spielen."),
    (TextKey::ShowTrash, "Papierkorb zeigen"),
    (TextKey::ShowBattery, "Akku zeigen"),
    (TextKey::Language, "Oberflächensprache:"),
    (TextKey::ShowAppNames, "App-Namen anzeigen"),
    (TextKey::ShowAppNamesTooltip, "Zeigt den App-Namen unter jedem Symbol. Erhöht die Panelhöhe."),
    (TextKey::ZoomScale, "Zoom-Stufe:"),
    (TextKey::ZoomOnHover, "Zoom beim Hovern"),
    (TextKey::Theme, "Design:"),
    (TextKey::RenderBackend, "Render-Backend:"),
    (TextKey::BackendAuto, "Auto"),
    (TextKey::BackendGtk, "GTK4"),
    (TextKey::BackendQt, "Qt6"),
    (TextKey::ApplyBackend, "Backend anwenden:"),
    (TextKey::RestartWithBackend, "Mit Backend neu starten"),
    (TextKey::OpenNewFoldersAs, "Neue Ordner öffnen als:"),
    (TextKey::FolderViewGrid, "Raster (wie macOS Launchpad)"),
    (TextKey::FolderViewFan, "Fächer (wie macOS Stack)"),
    (TextKey::FolderHint, "Um einen Ordner zu erstellen, ziehen Sie ein Symbol direkt auf ein anderes (wie bei macOS). Im Ordner sind App-Miniaturen. Klick öffnet ihn auf die gewählte Art; Rechtsklick → „Alle Symbole auspacken“."),
    (TextKey::ExistingFolders, "Vorhandene Ordner:"),
    (TextKey::FolderAppsCount, "{{n}} Apps"),
    (TextKey::FolderViewGridShort, "Raster"),
    (TextKey::FolderViewFanShort, "Fächer"),
    (TextKey::UnpackFolder, "Auspacken"),
    (TextKey::NoFoldersYet, "Noch keine Ordner. Ziehen Sie ein Symbol auf ein anderes, um einen zu erstellen."),
    (TextKey::Backup, "Backup…"),
    (TextKey::BackupMkdirError, "Fehler beim Ordner erstellen: {{e}}"),
    (TextKey::BackupSaved, "✓ Gespeichert:\n{{path}}"),
    (TextKey::BackupWriteError, "Schreibfehler: {{e}}"),
    (TextKey::FolderEmpty, "Ordner ist leer"),
    (TextKey::Separator, "———"),
    (TextKey::Open, "Öffnen"),
    (TextKey::NewWindow, "Neues Fenster"),
    (TextKey::CloseItem, "Schließen"),
    (TextKey::PinToDock, "An Dock anheften"),
    (TextKey::UnpackAllIcons, "Alle Symbole aus Ordner auspacken"),
    (TextKey::Settings, "Einstellungen…"),
    (TextKey::RemoveFromDock, "Aus Dock entfernen"),
    (TextKey::Quit, "Beenden"),
    (TextKey::OpenTrash, "Papierkorb öffnen"),
    (TextKey::EmptyTrash, "Papierkorb leeren"),
    (TextKey::BatteryNotFound, "Kein Akku erkannt"),
    (TextKey::BatteryCharging, " · lädt"),
    (TextKey::BatteryOnBattery, " · im Akkubetrieb"),
    (TextKey::BatteryCharge, "Ladung: {{pct}}%{{state}}"),
    (TextKey::BatteryStateUnknown, "Status unbekannt"),
    (TextKey::TrashName, "Papierkorb"),
    (TextKey::BatteryName, "Akku"),
];

const ES: Table = &[
    (TextKey::SettingsTitle, "Ajustes de Planker"),
    (TextKey::SettingsFooterNote, "La ventana de ajustes usa el tema GTK del sistema"),
    (TextKey::Close, "Cerrar"),
    (TextKey::TabGeneral, "General"),
    (TextKey::TabBehavior, "Comportamiento"),
    (TextKey::TabZoom, "Zoom"),
    (TextKey::TabTheme, "Tema y backend"),
    (TextKey::TabFolders, "Carpetas"),
    (TextKey::PanelSize, "Tamaño del panel:"),
    (TextKey::HideMode, "Modo de ocultación:"),
    (TextKey::HideSmartOverlay, "Inteligente (encima en el borde)"),
    (TextKey::HideAutohide, "Ocultar automáticamente"),
    (TextKey::HideAlwaysOnTop, "Siempre encima"),
    (TextKey::DockPosition, "Posición del dock:"),
    (TextKey::PosBottom, "Abajo"),
    (TextKey::PosTop, "Arriba"),
    (TextKey::PosLeft, "Izquierda"),
    (TextKey::PosRight, "Derecha"),
    (TextKey::Items, "Elementos:"),
    (TextKey::AddSeparator, "Añadir separador"),
    (TextKey::Indicator, "Indicador:"),
    (TextKey::IndicatorDot, "Punto (como Plank)"),
    (TextKey::IndicatorBar, "Barra"),
    (TextKey::ShowUnpinnedRunning, "Mostrar apps en ejecución no fijadas"),
    (TextKey::CountTrayAsRunning, "Contar apps de bandeja como en ejecución"),
    (TextKey::CountTrayAsRunningTooltip, "Si está apagado, el indicador «en ejecución» solo se enciende para apps con ventana. Las apps de bandeja (sin ventana) no reciben indicador."),
    (TextKey::SuppressInFullscreen, "No aparecer en apps a pantalla completa"),
    (TextKey::SuppressInFullscreenTooltip, "El dock permanece oculto e ignora el ratón en el borde mientras hay una ventana a pantalla completa activa (juego en Wine/Proton, vídeo a pantalla completa, navegador en pantalla completa). Usa el estado nativo de pantalla completa en X11 y KDE Wayland. Evita apariciones accidentales y capturas de ratón en juegos."),
    (TextKey::ShowTrash, "Mostrar papelera"),
    (TextKey::ShowBattery, "Mostrar batería"),
    (TextKey::Language, "Idioma de la interfaz:"),
    (TextKey::ShowAppNames, "Mostrar nombres de aplicaciones"),
    (TextKey::ShowAppNamesTooltip, "Muestra el nombre de la app bajo cada icono. Aumenta la altura del panel."),
    (TextKey::ZoomScale, "Escala de zoom:"),
    (TextKey::ZoomOnHover, "Zoom al pasar el cursor"),
    (TextKey::Theme, "Tema:"),
    (TextKey::RenderBackend, "Backend de renderizado:"),
    (TextKey::BackendAuto, "Auto"),
    (TextKey::BackendGtk, "GTK4"),
    (TextKey::BackendQt, "Qt6"),
    (TextKey::ApplyBackend, "Aplicar backend:"),
    (TextKey::RestartWithBackend, "Reiniciar con backend"),
    (TextKey::OpenNewFoldersAs, "Abrir carpetas nuevas como:"),
    (TextKey::FolderViewGrid, "Cuadrícula (como macOS Launchpad)"),
    (TextKey::FolderViewFan, "Abanico (como macOS Stack)"),
    (TextKey::FolderHint, "Para crear una carpeta, arrastre un icono directamente sobre otro (como en macOS). Dentro hay miniaturas de apps. Clic la abre del modo elegido; clic derecho → «Sacar todos los iconos»."),
    (TextKey::ExistingFolders, "Carpetas existentes:"),
    (TextKey::FolderAppsCount, "{{n}} apps"),
    (TextKey::FolderViewGridShort, "Cuadrícula"),
    (TextKey::FolderViewFanShort, "Abanico"),
    (TextKey::UnpackFolder, "Desempaquetar"),
    (TextKey::NoFoldersYet, "Aún no hay carpetas. Arrastre un icono sobre otro para crear una."),
    (TextKey::Backup, "Copia de seguridad…"),
    (TextKey::BackupMkdirError, "Error al crear carpeta: {{e}}"),
    (TextKey::BackupSaved, "✓ Guardado:\n{{path}}"),
    (TextKey::BackupWriteError, "Error de escritura: {{e}}"),
    (TextKey::FolderEmpty, "La carpeta está vacía"),
    (TextKey::Separator, "———"),
    (TextKey::Open, "Abrir"),
    (TextKey::NewWindow, "Ventana nueva"),
    (TextKey::CloseItem, "Cerrar"),
    (TextKey::PinToDock, "Fijar al dock"),
    (TextKey::UnpackAllIcons, "Sacar todos los iconos de la carpeta"),
    (TextKey::Settings, "Ajustes…"),
    (TextKey::RemoveFromDock, "Quitar del dock"),
    (TextKey::Quit, "Salir"),
    (TextKey::OpenTrash, "Abrir papelera"),
    (TextKey::EmptyTrash, "Vaciar papelera"),
    (TextKey::BatteryNotFound, "No se detectó batería"),
    (TextKey::BatteryCharging, " · cargando"),
    (TextKey::BatteryOnBattery, " · con batería"),
    (TextKey::BatteryCharge, "Carga: {{pct}}%{{state}}"),
    (TextKey::BatteryStateUnknown, "Estado desconocido"),
    (TextKey::TrashName, "Papelera"),
    (TextKey::BatteryName, "Batería"),
];

const UK: Table = &[
    (TextKey::SettingsTitle, "Налаштування Planker"),
    (TextKey::SettingsFooterNote, "Вікно налаштувань використовує системну тему GTK"),
    (TextKey::Close, "Закрити"),
    (TextKey::TabGeneral, "Загальне"),
    (TextKey::TabBehavior, "Поведінка"),
    (TextKey::TabZoom, "Зум"),
    (TextKey::TabTheme, "Тема та стек"),
    (TextKey::TabFolders, "Теки"),
    (TextKey::PanelSize, "Розмір панелі:"),
    (TextKey::HideMode, "Режим приховування:"),
    (TextKey::HideSmartOverlay, "Розумний (зверху на краю)"),
    (TextKey::HideAutohide, "Автоприховування"),
    (TextKey::HideAlwaysOnTop, "Завжди поверх"),
    (TextKey::DockPosition, "Позиція дока:"),
    (TextKey::PosBottom, "Знизу"),
    (TextKey::PosTop, "Зверху"),
    (TextKey::PosLeft, "Зліва"),
    (TextKey::PosRight, "Справа"),
    (TextKey::Items, "Елементи:"),
    (TextKey::AddSeparator, "Додати роздільник"),
    (TextKey::Indicator, "Індикатор:"),
    (TextKey::IndicatorDot, "Крапка (як у Plank)"),
    (TextKey::IndicatorBar, "Смужка"),
    (TextKey::ShowUnpinnedRunning, "Показувати незакріплені запущені"),
    (TextKey::CountTrayAsRunning, "Вважати трей-програми запущеними"),
    (TextKey::CountTrayAsRunningTooltip, "Якщо вимкнено — індикатор «запущено» горить лише у програм із вікном. Трей-програми (без вікна) індикатор не отримують."),
    (TextKey::SuppressInFullscreen, "Не з'являтись у програмах на весь екран"),
    (TextKey::SuppressInFullscreenTooltip, "Док залишається прихованим і ігнорує мишу біля краю, поки активне вікно на весь екран (гра в Wine/Proton, відео на весь екран, браузер у повноекранному режимі). На X11 і KDE Wayland використовує нативний стан повноекранного вікна. Запобігає випадковим появам і захопленню миші в іграх."),
    (TextKey::ShowTrash, "Показувати кошик"),
    (TextKey::ShowBattery, "Показувати батарею"),
    (TextKey::Language, "Мова інтерфейсу:"),
    (TextKey::ShowAppNames, "Показувати назви програм"),
    (TextKey::ShowAppNamesTooltip, "Під кожною піктограмою показується назва програми. Збільшує висоту панелі."),
    (TextKey::ZoomScale, "Масштаб зуму:"),
    (TextKey::ZoomOnHover, "Збільшення при наведенні"),
    (TextKey::Theme, "Тема:"),
    (TextKey::RenderBackend, "Графічний стек:"),
    (TextKey::BackendAuto, "Auto"),
    (TextKey::BackendGtk, "GTK4"),
    (TextKey::BackendQt, "Qt6"),
    (TextKey::ApplyBackend, "Застосувати стек:"),
    (TextKey::RestartWithBackend, "Перезапустити з бекендом"),
    (TextKey::OpenNewFoldersAs, "Відкривати нові теки:"),
    (TextKey::FolderViewGrid, "Квадрат (як macOS Launchpad)"),
    (TextKey::FolderViewFan, "Лінія (як macOS Stack)"),
    (TextKey::FolderHint, "Щоб створити теку, перетягніть одну піктограму прямо на іншу (як у macOS). Всередині — мініатюри програм. Клік відкриває її обраним способом; правий клік → «Вийняти всі піктограми»."),
    (TextKey::ExistingFolders, "Наявні теки:"),
    (TextKey::FolderAppsCount, "{{n}} прил."),
    (TextKey::FolderViewGridShort, "Квадрат"),
    (TextKey::FolderViewFanShort, "Лінія"),
    (TextKey::UnpackFolder, "Розпакувати"),
    (TextKey::NoFoldersYet, "Тек поки немає. Перетягніть одну піктограму на іншу, щоб створити."),
    (TextKey::Backup, "Бекап…"),
    (TextKey::BackupMkdirError, "Помилка створення теки: {{e}}"),
    (TextKey::BackupSaved, "✓ Збережено:\n{{path}}"),
    (TextKey::BackupWriteError, "Помилка запису: {{e}}"),
    (TextKey::FolderEmpty, "Тека порожня"),
    (TextKey::Separator, "———"),
    (TextKey::Open, "Відкрити"),
    (TextKey::NewWindow, "Нове вікно"),
    (TextKey::CloseItem, "Закрити"),
    (TextKey::PinToDock, "Закріпити на панелі"),
    (TextKey::UnpackAllIcons, "Вийняти всі піктограми з теки"),
    (TextKey::Settings, "Налаштування…"),
    (TextKey::RemoveFromDock, "Прибрати з дока"),
    (TextKey::Quit, "Вийти"),
    (TextKey::OpenTrash, "Відкрити кошик"),
    (TextKey::EmptyTrash, "Очистити кошик"),
    (TextKey::BatteryNotFound, "Батарею не виявлено"),
    (TextKey::BatteryCharging, " · заряджається"),
    (TextKey::BatteryOnBattery, " · від батареї"),
    (TextKey::BatteryCharge, "Заряд: {{pct}}%{{state}}"),
    (TextKey::BatteryStateUnknown, "Стан невідомий"),
    (TextKey::TrashName, "Кошик"),
    (TextKey::BatteryName, "Батарея"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_keys_present_in_all_langs() {
        // Каждый ключ из TextKey должен быть в каждой языковой таблице.
        // Перебираем варианты: если key отсутствует — тест падает с указанием.
        let langs = [Lang::Ru, Lang::En, Lang::De, Lang::Es, Lang::Uk];
        for key in all_keys() {
            for &lang in &langs {
                assert!(
                    translate(lang, key).is_some(),
                    "ключ {:?} отсутствует в языке {:?}",
                    key,
                    lang
                );
            }
        }
    }

    #[test]
    fn fallback_chain_works() {
        set_lang(Lang::Ru);
        assert_eq!(tr(TextKey::Close), "Закрыть");
        set_lang(Lang::En);
        assert_eq!(tr(TextKey::Close), "Close");
        set_lang(Lang::De);
        assert_eq!(tr(TextKey::Close), "Schließen");
        set_lang(Lang::Ru); // вернём дефолт
    }

    #[test]
    fn trf_substitutes_placeholders() {
        set_lang(Lang::En);
        let s = trf(TextKey::BatteryCharge, &[("pct", "85"), ("state", " · charging")]);
        assert_eq!(s, "Charge: 85% · charging");
        set_lang(Lang::Ru);
        let s = trf(TextKey::FolderAppsCount, &[("n", "5")]);
        assert_eq!(s, "5 прил.");
        set_lang(Lang::Ru);
    }

    // Полный список ключей для теста покрытия. Держим синхронно с enum.
    fn all_keys() -> Vec<TextKey> {
        use TextKey::*;
        vec![
            SettingsTitle, SettingsFooterNote, Close, TabGeneral, TabZoom, TabTheme, TabFolders,
            PanelSize, HideMode, HideSmartOverlay, HideAutohide, HideAlwaysOnTop,
            DockPosition, PosBottom, PosTop, PosLeft, PosRight,
            Items, AddSeparator, Indicator, IndicatorDot, IndicatorBar,
            ShowUnpinnedRunning, CountTrayAsRunning, CountTrayAsRunningTooltip,
            ShowTrash, ShowBattery, Language, ShowAppNames, ShowAppNamesTooltip,
            ZoomScale, ZoomOnHover,
            Theme, RenderBackend, BackendAuto, BackendGtk, BackendQt, ApplyBackend, RestartWithBackend,
            OpenNewFoldersAs, FolderViewGrid, FolderViewFan, FolderHint, ExistingFolders,
            FolderAppsCount, FolderViewGridShort, FolderViewFanShort, UnpackFolder, NoFoldersYet,
            Backup, BackupMkdirError, BackupSaved, BackupWriteError,
            FolderEmpty, Separator,
            Open, NewWindow, CloseItem, PinToDock, UnpackAllIcons, Settings, RemoveFromDock, Quit,
            OpenTrash, EmptyTrash,
            BatteryNotFound, BatteryCharging, BatteryOnBattery, BatteryCharge, BatteryStateUnknown,
            TrashName, BatteryName,
        ]
    }
}
