use crate::{DockItem, FolderViewMode};
use gio::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn dock_item_from_dropped_path(path: &Path) -> Option<DockItem> {
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let id = format!(
        "drop-{}-{}",
        stem.to_lowercase().replace(' ', "-"),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );

    if path.extension().and_then(|e| e.to_str()) == Some("desktop") {
        if let Ok(content) = fs::read_to_string(path) {
            let mut name = stem.clone();
            let mut icon = "application-x-executable".to_string();
            let mut exec = path.display().to_string();
            // Читаем ТОЛЬКО секцию [Desktop Entry], иначе Actions
            // (Quit/Exit) перезаписывают Icon/Exec → красная иконка «выйти».
            let mut in_entry = false;
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_entry = line == "[Desktop Entry]";
                    continue;
                }
                if !in_entry {
                    continue;
                }
                if let Some(v) = line.strip_prefix("Name=") {
                    // Берём только Name=, без Name[ru]=
                    if !v.is_empty() && !line.contains("Name[") {
                        name = v.trim().to_string();
                    }
                } else if line.starts_with("Name[") {
                    // пропускаем локализованные, если уже есть Name
                } else if let Some(v) = line.strip_prefix("Icon=") {
                    if !v.trim().is_empty() {
                        icon = v.trim().to_string();
                    }
                } else if let Some(v) = line.strip_prefix("Exec=") {
                    let cleaned = clean_exec(v);
                    if !cleaned.is_empty() {
                        exec = cleaned;
                    }
                }
            }

            return Some(DockItem {
                id,
                name,
                icon,
                exec,
                is_separator: false,
                running: false,
                is_folder: false,
                children: Vec::new(),
                folder_view: FolderViewMode::Grid,
                docklet: String::new(),
            });
        }
    }

    let exec_str = path.display().to_string();
    Some(DockItem {
        id,
        name: stem,
        icon: "application-x-executable".to_string(),
        exec: exec_str,
        is_separator: false,
        running: false,
        is_folder: false,
        children: Vec::new(),
        folder_view: FolderViewMode::Grid,
        docklet: String::new(),
    })
}


/// Убирает field codes (%U, %F …) и висячий `--` после них.
fn clean_exec(raw: &str) -> String {
    let mut parts: Vec<&str> = raw
        .split_whitespace()
        .filter(|tok| !tok.starts_with('%'))
        .collect();
    while parts.last().map(|p| *p == "--").unwrap_or(false) {
        parts.pop();
    }
    parts.join(" ")
}

/// Для запуска: если Exec начинается с `env VAR=… cmd`, оставляем как есть
/// (нужно для AyuGram и подобных). Field codes уже вычищены.
fn launch_exec_line(raw: &str) -> String {
    clean_exec(raw)
}

pub fn launch_command(cmd: &str) {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return;
    }
    let _ = Command::new("sh")
        .arg("-c")
        .arg(trimmed)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Пропускает обёртки вроде `env VAR=val`, `flatpak run`, `snap run`
/// и возвращает реальный бинарник.
fn exec_command_token(exec: &str) -> &str {
    let mut tokens = exec.split_whitespace().peekable();
    while let Some(tok) = tokens.peek().copied() {
        if tok == "env" {
            tokens.next();
            // пропускаем VAR=value
            while tokens.peek().map(|t| t.contains('=')).unwrap_or(false) {
                tokens.next();
            }
            continue;
        }
        if tok == "flatpak" || tok == "snap" {
            tokens.next();
            if tokens.peek() == Some(&"run") {
                tokens.next();
            }
            // дальше обычно id приложения — его и берём
            break;
        }
        // VAR=value перед командой
        if tok.contains('=') && !tok.starts_with('/') {
            tokens.next();
            continue;
        }
        break;
    }
    tokens.next().unwrap_or(exec)
}

/// Извлекает «базовое» имя команды из Exec (без пути и аргументов).
fn exec_basename(exec: &str) -> String {
    let first = exec_command_token(exec);
    Path::new(first)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(first)
        .to_lowercase()
}

/// Обёртки, по которым нельзя решать, что «игра запущена».
fn is_shared_launcher(name: &str) -> bool {
    matches!(
        name,
        "lwrun"
            | "wine"
            | "wine64"
            | "wine-preloader"
            | "wine64-preloader"
            | "wineserver"
            | "proton"
            | "proton-run"
            | "xdg-open"
            | "env"
            | "flatpak"
            | "snap"
            | "bash"
            | "sh"
            | "python"
            | "python3"
    )
}

/// Слишком общие имена — сами по себе не доказывают запуск.
fn is_generic_proc_name(name: &str) -> bool {
    matches!(
        name,
        "launcher"
            | "main"
            | "client"
            | "app"
            | "game"
            | "start"
            | "run"
            | "bin"
            | "updater"
            | "update"
            | "helper"
            | "service"
            | "loader"
            | "host"
            | "runtime"
            | "node"
            | "java"
            | "electron"
    )
}

/// Снимок /proc: точные имена процессов + полные cmdline + cmdline только
/// wine-процессов (wine(64)?-preloader / wineserver). Поле `wine_cmdlines`
/// нужно, чтобы отличить «игра запущена» от «живёт контейнер лаунчера»
/// (lwrun / lux-wine / proton): сам лаунчер тоже несёт путь к .exe в своём
/// cmdline, но он не wine-preloader. Это воспроизводит логику check_exes()
/// из Lux Wine (https://github.com/VHSgunzo/lux-wine).
pub struct ProcSnapshot {
    /// comm + basename(argv0) — только точные имена
    pub names: HashSet<String>,
    /// полные cmdline lower-case, склеенные через пробел — все процессы
    pub cmdlines: Vec<String>,
    /// cmdline (lower-case) только тех процессов, чей /proc/*/exe указывает
    /// на wine(64)?-preloader или wineserver. Здесь, и только здесь, может
    /// лежать маркер реально запущенной .exe игры.
    pub wine_cmdlines: Vec<String>,
}

/// True, если basename /proc/*/exe или comm указывает на wine-процесс.
/// comm ядро обрезает до 15 символов: "wine64-preloader" (16) → "wine64-preloade".
fn is_wine_runtime(exe_basename: &str, comm: &str) -> bool {
    if exe_basename == "wineserver"
        || exe_basename == "wine-preloader"
        || exe_basename == "wine64-preloader"
        || (exe_basename.starts_with("wine") && exe_basename.ends_with("-preloader"))
    {
        return true;
    }
    comm == "wineserver"
        || comm == "wine-preloader"
        || comm == "wine64-preloade"
        || (comm.starts_with("wine") && comm.ends_with("preloader"))
}

pub fn scan_procs() -> ProcSnapshot {
    scan_procs_at("/proc")
}

/// То же, что scan_procs(), но с заданным корнем /proc — для тестов.
pub fn scan_procs_at(root: &str) -> ProcSnapshot {
    let mut names = HashSet::new();
    let mut cmdlines = Vec::new();
    let mut wine_cmdlines = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return ProcSnapshot { names, cmdlines, wine_cmdlines };
    };
    for entry in entries.flatten() {
        let name_str = entry.file_name().to_string_lossy().to_string();
        if !name_str.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let pid_path = entry.path();
        let comm_raw = fs::read_to_string(pid_path.join("comm"))
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        if !comm_raw.is_empty() && !is_shared_launcher(&comm_raw) && !is_generic_proc_name(&comm_raw) {
            names.insert(comm_raw.clone());
        }

        // /proc/<pid>/exe — symlink на реальный бинарник. basename скажет,
        // wine ли это. readlink может упасть без прав — тогда fallback на comm.
        let exe_basename = fs::read_link(pid_path.join("exe"))
            .ok()
            .and_then(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.to_lowercase()))
            .unwrap_or_default();
        let is_wine = is_wine_runtime(&exe_basename, &comm_raw);

        if let Ok(cmdline) = fs::read(pid_path.join("cmdline")) {
            if cmdline.is_empty() || cmdline.iter().all(|b| *b == 0) {
                continue;
            }
            let raw = String::from_utf8_lossy(&cmdline);
            let joined = raw.replace('\0', " ").to_lowercase();
            let joined = joined.trim().to_string();
            if joined.is_empty() {
                continue;
            }
            // basename первого аргумента
            if let Some(first) = raw.split('\0').next() {
                let base = exec_basename(first);
                if !base.is_empty() && !is_shared_launcher(&base) && !is_generic_proc_name(&base) {
                    names.insert(base);
                }
            }
            cmdlines.push(joined.clone());
            if is_wine {
                wine_cmdlines.push(joined);
            }
        }
    }
    ProcSnapshot { names, cmdlines, wine_cmdlines }
}

/// Маркеры для Wine/путевых Exec: только .exe имя или хвост parent/file.
fn exec_path_markers(exec: &str) -> Vec<String> {
    let mut markers = Vec::new();
    for tok in exec.split_whitespace() {
        let t = tok.trim_matches('\'').trim_matches('"');
        if t.is_empty() {
            continue;
        }
        let lower = t.to_lowercase();
        let base = Path::new(&lower)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&lower);

        if is_shared_launcher(base) || is_generic_proc_name(base) {
            continue;
        }

        if lower.ends_with(".exe")
            || lower.ends_with(".msi")
            || lower.ends_with(".bat")
            || lower.ends_with(".cmd")
        {
            // Только имя файла: witcher3.exe
            if base.len() >= 5 {
                markers.push(base.to_string());
            }
            continue;
        }

        // Абсолютный/длинный путь к бинарнику (WarThunder/launcher)
        if lower.starts_with('/') && lower.len() > 16 {
            let parts: Vec<&str> = lower.split('/').filter(|s| !s.is_empty()).collect();
            if parts.len() >= 2 {
                let tail = format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]);
                // warthunder/launcher — достаточно уникально
                if tail.len() >= 8 {
                    markers.push(tail);
                }
            }
        }
    }
    markers.sort();
    markers.dedup();
    markers
}

/// Совместимость: старый API, кто-то может звать.
pub fn running_process_names() -> HashSet<String> {
    scan_procs().names
}

pub fn item_is_running(item: &DockItem, snap: &ProcSnapshot) -> bool {
    // 1) Wine / путь к .exe игры — маркер ищем ТОЛЬКО в cmdline настоящих
    //    wine-процессов (wine(64)?-preloader / wineserver), а не во всех
    //    процессах. Это воспроизводит логику check_exes() из Lux Wine:
    //    сам лаунчер (lwrun / lux-wine / proton) тоже несёт путь к .exe в
    //    своём cmdline, но он не wine-preloader, и после закрытия игры его
    //    маркер не должен зажигать точку. Дополнительно пропускаем служебный
    //    запускатель `start.exe /exec`, который Lux Wine использует как
    //    прокси для старта .exe (он живёт, пока жив контейнер).
    let path_markers = exec_path_markers(&item.exec);
    if !path_markers.is_empty() {
        return wine_marker_running(&path_markers, &snap.wine_cmdlines);
    }

    // 2) Обычное приложение — ТОЛЬКО точное имя процесса
    let base = exec_basename(&item.exec);
    if base.len() >= 3 && !is_shared_launcher(&base) && !is_generic_proc_name(&base) {
        if snap.names.contains(&base) {
            return true;
        }
    }

    // StartupWMClass-подобные: иконка если выглядит как app id
    let icon = item.icon.to_lowercase();
    if icon.len() >= 5
        && !is_generic_proc_name(&icon)
        && !is_shared_launcher(&icon)
        && icon.contains('.')
        && snap.names.iter().any(|n| n == &icon || icon.ends_with(&format!(".{n}")) || n.ends_with(&icon))
    {
        return true;
    }

    false
}

/// Ищет маркеры .exe игры в cmdline wine-процессов. Пропускает служебный
/// запускатель `start.exe /exec` (Lux Wine) — он не является самой игрой.
fn wine_marker_running(markers: &[String], wine_cmdlines: &[String]) -> bool {
    markers.iter().any(|m| {
        wine_cmdlines.iter().any(|cmd| {
            // Пропускаем прокси-запускатель Lux Wine: cmdline вида
            // "...\start.exe /exec ...". После закрытия игры он может
            // оставаться живым в контейнере и не должен зажигать точку.
            if cmd.contains("start.exe /exec") {
                return false;
            }
            // сегмент пути или токен
            cmd.split_whitespace().any(|tok| {
                let tok = tok.trim_matches('\'').trim_matches('"');
                tok == m || tok.ends_with(&format!("/{m}")) || tok.ends_with(m)
            }) || (m.contains('/') && cmd.contains(m.as_str()))
        })
    })
}

/// Обновляет поле `running` у элементов дока по списку процессов.
/// Возвращает true, если что-то изменилось.
///
/// `show_tray_as_running` — если false, трей-приложения (процессы без окон)
/// не считаются запущенными: индикатор горит только при наличии реального
/// окна. Закреплённая иконка при этом остаётся на доке, просто без точки.
pub fn refresh_running_flags(items: &mut [DockItem], show_tray_as_running: bool) -> bool {
    let snap = scan_procs();
    let windows = if show_tray_as_running {
        None
    } else {
        Some(desktop_window_ids())
    };
    let mut changed = false;
    for item in items.iter_mut() {
        if item.is_separator || item.is_folder {
            continue;
        }
        let mut is_run = item_is_running(item, &snap);
        // Трей-режим выключен: дополнительно требуем, чтобы у приложения
        // было окно. Иначе фоновые/трей-процессы зажигают индикатор.
        if is_run && !show_tray_as_running {
            if let Some(ref win_ids) = windows {
                if !item_has_window(item, win_ids) {
                    is_run = false;
                }
            }
        }
        if item.running != is_run {
            item.running = is_run;
            changed = true;
        }
    }
    changed
}

/// Ищет .desktop-файлы в стандартных путях.
fn desktop_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    dirs.push(PathBuf::from("/usr/share/applications"));
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs
}

/// Парсит один .desktop в DockItem (без running).
fn parse_desktop_file(path: &Path) -> Option<DockItem> {
    let content = fs::read_to_string(path).ok()?;
    let mut name = path.file_stem()?.to_string_lossy().to_string();
    let mut icon = "application-x-executable".to_string();
    let mut exec = String::new();
    let mut no_display = false;
    let mut app_type_ok = false;

    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') && line != "[Desktop Entry]" {
            break;
        }
        if let Some(v) = line.strip_prefix("Type=") {
            app_type_ok = v.trim().eq_ignore_ascii_case("Application");
        } else if let Some(v) = line.strip_prefix("Name=") {
            if !v.trim().is_empty() && !v.contains('[') {
                name = v.trim().to_string();
            }
        } else if let Some(v) = line.strip_prefix("Icon=") {
            if !v.trim().is_empty() {
                icon = v.trim().to_string();
            }
        } else if let Some(v) = line.strip_prefix("Exec=") {
            let cleaned = clean_exec(v);
            if !cleaned.is_empty() {
                exec = cleaned;
            }
        } else if let Some(v) = line.strip_prefix("NoDisplay=") {
            no_display = v.trim().eq_ignore_ascii_case("true");
        }
    }

    if exec.is_empty() || no_display {
        return None;
    }
    // Type=Application желателен, но не обязателен для совместимости
    let _ = app_type_ok;

    let id = format!(
        "run-{}",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("app")
            .to_lowercase()
    );

    Some(DockItem {
        id,
        name,
        icon,
        exec,
        is_separator: false,
        running: true,
        is_folder: false,
        children: Vec::new(),
        folder_view: FolderViewMode::Grid,
        docklet: String::new(),
    })
}


/// Возвращает идентификаторы приложений, у которых действительно есть
/// клиентское окно. Список процессов /proc здесь намеренно не используется:
/// фоновые службы и приложения только с иконкой в трее не являются окнами дока.
fn desktop_window_ids() -> HashSet<String> {
    let mut ids = HashSet::new();
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default().to_lowercase();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();

    // Вызываем только API текущего композитора. Запускать все четыре утилиты
    // на каждом сканировании было дорого и могло подвешивать GTK-поток.
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        if let Ok(output) = Command::new("hyprctl").args(["clients", "-j"]).output() {
            if output.status.success() {
                if let Ok(clients) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
                    if let Some(clients) = clients.as_array() {
                        for client in clients {
                            if client.get("mapped").and_then(|v| v.as_bool()).unwrap_or(true) == false { continue; }
                            for key in ["class", "initialClass"] {
                                if let Some(value) = client.get(key).and_then(|v| v.as_str()) {
                                    if !value.is_empty() { ids.insert(value.to_lowercase()); }
                                }
                            }
                        }
                    }
                }
            }
        }
        return ids;
    }

    if std::env::var_os("SWAYSOCK").is_some() {
        if let Ok(output) = Command::new("swaymsg").args(["-t", "get_tree", "-r"]).output() {
            if output.status.success() {
                if let Ok(tree) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
                    fn walk(node: &serde_json::Value, ids: &mut HashSet<String>) {
                        if node.get("type").and_then(|v| v.as_str()) == Some("con") {
                            if let Some(app) = node.get("app_id").and_then(|v| v.as_str()) {
                                if !app.is_empty() { ids.insert(app.to_lowercase()); }
                            }
                            if let Some(class) = node.pointer("/window_properties/class").and_then(|v| v.as_str()) {
                                if !class.is_empty() { ids.insert(class.to_lowercase()); }
                            }
                        }
                        for key in ["nodes", "floating_nodes"] {
                            if let Some(children) = node.get(key).and_then(|v| v.as_array()) {
                                for child in children { walk(child, ids); }
                            }
                        }
                    }
                    walk(&tree, &mut ids);
                }
            }
        }
        return ids;
    }

    if session == "wayland" && (desktop.contains("kde") || std::env::var_os("KDE_FULL_SESSION").is_some()) {
        if let Ok(output) = Command::new("kdotool").args(["search", "--name", ".*"]).output() {
            if output.status.success() {
                for id in String::from_utf8_lossy(&output.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Ok(class) = Command::new("kdotool").args(["getwindowclassname", id]).output() {
                        if class.status.success() {
                            let value = String::from_utf8_lossy(&class.stdout).trim().to_lowercase();
                            if !value.is_empty() { ids.insert(value); }
                        }
                    }
                }
            }
        }
        return ids;
    }

    // X11 и совместимые окружения.
    if let Ok(output) = Command::new("wmctrl").args(["-lx"]).output() {
        if output.status.success() {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if let Some(class) = fields.get(2) {
                    let value = class.to_lowercase();
                    if !value.is_empty() { ids.insert(value); }
                }
            }
        }
    }
    ids
}

fn desktop_startup_class(item: &DockItem) -> Option<String> {
    let desktop = find_desktop_file_for_item(item)?;
    let content = fs::read_to_string(desktop).ok()?;
    let mut in_entry = false;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if in_entry {
            if let Some(value) = line.strip_prefix("StartupWMClass=") {
                let value = value.trim();
                if !value.is_empty() { return Some(value.to_lowercase()); }
            }
        }
    }
    None
}

/// Есть ли у элемента дока реальное окно рабочего стола. Используется в
/// режиме «не считать трей-приложения запущенными»: индикатор горит, только
/// если WM_CLASS/app_id окна совпадает с идентификаторами элемента.
fn item_has_window(item: &DockItem, windows: &HashSet<String>) -> bool {
    if windows.is_empty() {
        // Компоновщик не ответил (нет hyprctl/swaymsg/kdotool/wmctrl) —
        // не подавляем индикатор, чтобы не терять его на окружениях без
        // интроспекции окон. Иначе все приложения казались бы «не запущенными».
        return true;
    }
    let base = exec_basename(&item.exec);
    let mut candidates: Vec<String> = vec![base];
    if let Some(class) = desktop_startup_class(item) {
        candidates.push(class);
    }
    if let Some(stem) = item.id.strip_prefix("drop-").or_else(|| item.id.strip_prefix("run-")) {
        candidates.push(stem.to_lowercase());
    } else {
        candidates.push(item.id.to_lowercase());
    }
    candidates.iter().any(|candidate| {
        !candidate.is_empty()
            && (windows.contains(candidate)
                || windows
                    .iter()
                    .any(|window| window.split('.').any(|part| part == candidate)))
    })
}

/// Сопоставляет незакреплённые приложения с реальными окнами рабочего стола.
/// Процессы без окон (tray-only/background) намеренно не добавляются.
pub fn discover_unpinned_running(pinned: &[DockItem]) -> Vec<DockItem> {
    let windows = desktop_window_ids();
    if windows.is_empty() {
        return Vec::new();
    }

    let mut pinned_keys = HashSet::new();
    for item in pinned {
        if item.is_separator || item.is_folder { continue; }
        pinned_keys.insert(exec_basename(&item.exec));
        pinned_keys.insert(item.id.to_lowercase());
        pinned_keys.insert(item.icon.to_lowercase());
    }

    let mut found = Vec::new();
    let mut seen_exec = HashSet::new();

    for dir in desktop_search_dirs() {
        let Ok(entries) = fs::read_dir(dir) else { continue; };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") { continue; }
            let Some(mut item) = parse_desktop_file(&path) else { continue; };
            let base = exec_basename(&item.exec);
            if base.is_empty() || seen_exec.contains(&base) { continue; }

            // Сравниваем только идентификаторы окон (WM_CLASS/app_id/StartupWMClass).
            // Имя процесса, заголовок окна и частичные совпадения не используются:
            // это предотвращает случайное добавление служб и посторонних программ.
            let mut candidates = vec![base.clone()];
            if let Some(class) = desktop_startup_class(&item) {
                candidates.push(class);
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                candidates.push(stem.to_lowercase());
            }
            let matches_window = candidates.iter().any(|candidate| {
                windows.contains(candidate)
                    || windows.iter().any(|window| window.split('.').any(|part| part == candidate))
            });
            if !matches_window { continue; }

            if pinned_keys.iter().any(|key| {
                !key.is_empty() && (key == &base || key == &item.id.to_lowercase())
            }) { continue; }

            item.running = true;
            seen_exec.insert(base);
            found.push(item);
            if found.len() >= 12 { return found; }
        }
    }
    found
}

/// Действие из секции [Desktop Action Xxx] файла .desktop
#[derive(Debug, Clone)]
pub struct DesktopAction {
    pub id: String,
    pub name: String,
    pub exec: String,
}

fn desktop_search_dirs_pub() -> Vec<PathBuf> {
    desktop_search_dirs()
}

/// Ищет .desktop файл, подходящий под DockItem (по basename Exec / id / имени файла).
pub fn find_desktop_file_for_item(item: &DockItem) -> Option<PathBuf> {
    let base = exec_basename(&item.exec);
    let icon_low = item.icon.to_lowercase();
    let id_low = item.id.to_lowercase();
    // Убираем префиксы drop-/run-
    let id_clean = id_low
        .strip_prefix("drop-")
        .or_else(|| id_low.strip_prefix("run-"))
        .unwrap_or(&id_low);

    let mut best: Option<(i32, PathBuf)> = None;

    for dir in desktop_search_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();

            let mut score = 0i32;
            // Точное совпадение с Icon= (часто = desktop id, напр. com.ayugram.desktop)
            if !icon_low.is_empty() && (stem == icon_low || stem.ends_with(&format!(".{icon_low}")) || icon_low.ends_with(&stem)) {
                score += 100;
            }
            if !base.is_empty() && stem == base {
                score += 80;
            }
            if !base.is_empty() && (stem.contains(&base) || base.contains(&stem)) {
                score += 20;
            }
            if !id_clean.is_empty() && stem.contains(id_clean.split('-').next().unwrap_or(id_clean)) {
                score += 10;
            }

            // Совпадение по реальному бинарнику в Exec=
            if let Ok(content) = fs::read_to_string(&path) {
                let mut in_entry = false;
                for line in content.lines() {
                    let line = line.trim();
                    if line.starts_with('[') {
                        in_entry = line == "[Desktop Entry]";
                        continue;
                    }
                    if !in_entry {
                        continue;
                    }
                    if let Some(v) = line.strip_prefix("Exec=") {
                        let exec_base = exec_basename(v);
                        if !base.is_empty() && exec_base == base {
                            score += 90;
                        }
                    }
                    if let Some(v) = line.strip_prefix("StartupWMClass=") {
                        if !base.is_empty() && v.trim().eq_ignore_ascii_case(&base) {
                            score += 70;
                        }
                    }
                }
            }

            if score > 0 {
                if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                    best = Some((score, path));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Читает Actions= и соответствующие [Desktop Action …] секции.
pub fn desktop_actions_from_file(path: &Path) -> Vec<DesktopAction> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };

    let mut action_ids: Vec<String> = Vec::new();
    for line in content.lines() {
        if let Some(v) = line.trim().strip_prefix("Actions=") {
            action_ids = v
                .split(';')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            break;
        }
    }
    if action_ids.is_empty() {
        return Vec::new();
    }

    let mut result = Vec::new();
    for aid in &action_ids {
        let header = format!("[Desktop Action {aid}]");
        let mut in_section = false;
        let mut name = String::new();
        let mut exec = String::new();
        for line in content.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_section = line == header;
                continue;
            }
            if !in_section {
                continue;
            }
            if let Some(v) = line.strip_prefix("Name=") {
                // Без локали Name[ru]= пока пропускаем предпочтительно Name=
                if !v.contains('[') {
                    name = v.trim().to_string();
                }
            } else if let Some(v) = line.strip_prefix("Exec=") {
                let cleaned = clean_exec(v);
                if !cleaned.is_empty() {
                    exec = cleaned;
                }
            }
        }
        if !exec.is_empty() {
            if name.is_empty() {
                name = aid.clone();
            }
            result.push(DesktopAction {
                id: aid.clone(),
                name,
                exec,
            });
        }
    }
    result
}


/// Собирает ключи для поиска окна: basename, StartupWMClass, icon, name.
fn window_match_keys(item: &DockItem) -> Vec<String> {
    let mut keys = Vec::new();
    let base = exec_basename(&item.exec);
    // lwrun/wine сами по себе — бесполезный class для всех игр сразу
    if !base.is_empty() && !is_shared_launcher(&base) {
        keys.push(base.clone());
    }
    for m in exec_path_markers(&item.exec) {
        // basename .exe без пути — часто WM_CLASS у Wine
        let b = Path::new(&m)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&m)
            .to_string();
        if !b.is_empty() {
            keys.push(b);
        }
    }
    // Типичные имена Brave/Chrome
    for k in [
        "brave-browser",
        "brave",
        "Brave-browser",
        "google-chrome",
        "chromium",
        "firefox",
        "navigator",
    ] {
        if base.contains(&k.to_lowercase()) || k.to_lowercase().contains(&base) {
            keys.push(k.to_string());
        }
    }
    if !item.icon.is_empty() {
        keys.push(item.icon.clone());
    }
    if !item.name.is_empty() {
        keys.push(item.name.clone());
    }
    if let Some(desktop) = find_desktop_file_for_item(item) {
        if let Ok(content) = fs::read_to_string(&desktop) {
            let mut in_entry = false;
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_entry = line == "[Desktop Entry]";
                    continue;
                }
                if !in_entry {
                    continue;
                }
                if let Some(v) = line.strip_prefix("StartupWMClass=") {
                    let v = v.trim();
                    if !v.is_empty() {
                        keys.push(v.to_string());
                    }
                }
            }
        }
        if let Some(stem) = desktop.file_stem().and_then(|s| s.to_str()) {
            keys.push(stem.to_string());
        }
    }
    keys.sort();
    keys.dedup();
    keys
}

/// Пытается найти и активировать уже открытое окно (в т.ч. свёрнутое).


/// Нативная активация окна в KDE Plasma через KWin WindowsRunner (D-Bus).
/// Не требует kdotool/qdbus/dbus-send: используем Gio D-Bus API напрямую.
/// Match возвращает ID окна, Run(id, "") активирует его, включая minimized.
fn kwin_activate_existing(keys: &[String]) -> bool {
    let is_kde = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .split(':')
        .any(|part| part.contains("kde") || part.contains("plasma"))
        || std::env::var_os("KDE_FULL_SESSION").is_some();
    if !is_kde {
        return false;
    }

    let connection = match gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) {
        Ok(bus) => bus,
        Err(err) => {
            eprintln!("planker: KWin D-Bus unavailable: {err}");
            return false;
        }
    };

    for key in keys {
        let query = (key.as_str(),).to_variant();
        let reply = connection.call_sync(
            Some("org.kde.KWin"),
            "/WindowsRunner",
            "org.kde.krunner1",
            "Match",
            Some(&query),
            None,
            gio::DBusCallFlags::NONE,
            1200,
            None::<&gio::Cancellable>,
        );
        let Ok(reply) = reply else { continue };

        // call_sync() возвращает tuple, содержащий единственный out-параметр
        // a(sssuda{sv}). Проверяем структуру до child_value(), чтобы неожиданный
        // ответ D-Bus не мог вызвать panic внутри GTK callback.
        if !reply.is_container() || reply.n_children() < 1 {
            eprintln!("planker: KWin Match returned an unexpected D-Bus reply");
            continue;
        }
        let matches = reply.child_value(0);
        if !matches.is_container() {
            eprintln!("planker: KWin Match result is not an array");
            continue;
        }

        let mut best: Option<(String, f64)> = None;
        for index in 0..matches.n_children() {
            let entry = matches.child_value(index);
            if !entry.is_container() || entry.n_children() < 5 {
                continue;
            }
            let id = entry.child_value(0).str().unwrap_or_default().to_string();
            let text = entry.child_value(1).str().unwrap_or_default().to_string();
            let relevance = entry.child_value(4).get::<u32>().unwrap_or(0) as f64;
            if id.is_empty() {
                continue;
            }
            // Avoid activating a coincidental result returned by another runner.
            let needle = key.to_lowercase();
            if !text.to_lowercase().contains(&needle)
                && !id.to_lowercase().contains(&needle)
            {
                continue;
            }
            if best.as_ref().map(|(_, score)| relevance > *score).unwrap_or(true) {
                best = Some((id, relevance));
            }
        }

        if let Some((id, _)) = best {
            let params = (id.as_str(), "").to_variant();
            if connection.call_sync(
                Some("org.kde.KWin"),
                "/WindowsRunner",
                "org.kde.krunner1",
                "Run",
                Some(&params),
                None,
                gio::DBusCallFlags::NONE,
                1200,
                None::<&gio::Cancellable>,
            ).is_ok() {
                eprintln!("planker: native KWin activated window for '{key}'");
                return true;
            }
        }
    }
    false
}

/// Временный переключатель для тестирования без изменения пользовательской
/// конфигурации:
/// auto (default) = встроенный KWin, затем внешние инструменты;
/// native = только встроенный механизм;
/// external = только прежние внешние инструменты.
fn activation_mode() -> &'static str {
    match std::env::var("PLANKER_WINDOW_ACTIVATION").as_deref() {
        Ok("native") => "native",
        Ok("external") => "external",
        _ => "auto",
    }
}

fn which_cmd(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn try_activate_existing(item: &DockItem) -> bool {
    let keys = window_match_keys(item);
    if keys.is_empty() {
        return false;
    }

    let mode = activation_mode();
    if mode != "external" && kwin_activate_existing(&keys) {
        return true;
    }
    if mode == "native" {
        return false;
    }

    // --- KDE Plasma: kdotool (Wayland и X11), резервный путь ---
    // kdotool search --class <class> → UUID, затем windowactivate
    if which_cmd("kdotool") {
        for k in &keys {
            if let Ok(output) = Command::new("kdotool")
                .args(["search", "--class", k])
                .output()
            {
                if !output.status.success() {
                    continue;
                }
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(id) = stdout.lines().map(str::trim).find(|l| !l.is_empty()) {
                    if Command::new("kdotool")
                        .args(["windowactivate", id])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                    {
                        eprintln!("planker: kdotool activated '{id}' (class={k})");
                        return true;
                    }
                }
            }
            // По имени окна
            if let Ok(output) = Command::new("kdotool")
                .args(["search", "--name", k])
                .output()
            {
                if output.status.success() {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    if let Some(id) = stdout.lines().map(str::trim).find(|l| !l.is_empty()) {
                        if Command::new("kdotool")
                            .args(["windowactivate", id])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .map(|s| s.success())
                            .unwrap_or(false)
                        {
                            eprintln!("planker: kdotool activated '{id}' (name={k})");
                            return true;
                        }
                    }
                }
            }
        }
    }

    // --- X11: wmctrl -lx ---
    if let Ok(output) = Command::new("wmctrl").args(["-lx"]).output() {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                let lower = line.to_lowercase();
                let matched = keys.iter().any(|k| lower.contains(&k.to_lowercase()));
                if !matched {
                    continue;
                }
                let win_id = line.split_whitespace().next().unwrap_or("");
                if win_id.starts_with("0x") {
                    // Разворачиваем (на случай minimized) + активируем
                    let _ = Command::new("wmctrl")
                        .args(["-i", "-r", win_id, "-b", "remove,hidden,shaded"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    let _ = Command::new("wmctrl")
                        .args(["-i", "-r", win_id, "-b", "add,demands_attention"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    if Command::new("wmctrl")
                        .args(["-i", "-a", win_id])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                    {
                        return true;
                    }
                }
            }
            // По классу целиком
            for k in &keys {
                if Command::new("wmctrl")
                    .args(["-xa", k])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
                {
                    return true;
                }
            }
        }
    }

    // --- xdotool ---
    for k in &keys {
        for (flag, val) in [("--class", k.as_str()), ("--name", k.as_str())] {
            if let Ok(output) = Command::new("xdotool")
                .args(["search", flag, val])
                .output()
            {
                if !output.status.success() {
                    continue;
                }
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(id) = stdout.lines().next() {
                    let id = id.trim();
                    if id.is_empty() {
                        continue;
                    }
                    let _ = Command::new("xdotool")
                        .args(["windowmap", id])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    let _ = Command::new("xdotool")
                        .args(["windowactivate", "--sync", id])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    let _ = Command::new("xdotool")
                        .args(["windowraise", id])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    return true;
                }
            }
        }
    }

    // --- Hyprland (Wayland) ---
    if let Ok(output) = Command::new("hyprctl").args(["clients", "-j"]).output() {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let lower = stdout.to_lowercase();
            for k in &keys {
                let kk = k.to_lowercase();
                if !lower.contains(&kk) {
                    continue;
                }
                // focuswindow class:Class
                if Command::new("hyprctl")
                    .args(["dispatch", "focuswindow", &format!("class:{k}")])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
                {
                    return true;
                }
            }
        }
    }

    // --- Sway (Wayland) ---
    for k in &keys {
        let crit = format!("[app_id=\"{k}\"]");
        if Command::new("swaymsg")
            .args([crit.as_str(), "focus"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return true;
        }
        let crit2 = format!("[class=\"{k}\"]");
        if Command::new("swaymsg")
            .args([crit2.as_str(), "focus"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return true;
        }
    }

    false
}

/// Умный запуск / фокус:
/// если процесс уже есть — ТОЛЬКО активируем окно (не запускаем новую копию);
/// иначе gio/gtk-launch → Exec.
/// Принудительно новое окно/процесс (пункт «Новое окно» в меню).
pub fn launch_new_instance(item: &DockItem) {
    if let Some(desktop) = find_desktop_file_for_item(item) {
        let path_str = desktop.display().to_string();
        // Некоторые .desktop имеют Action "NewWindow" — но надёжнее просто Exec
        let _ = Command::new("gio")
            .args(["launch", &path_str])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        // gio у single-instance может снова сфокусировать — для Brave
        // дополнительно дергаем Exec напрямую.
    }
    launch_command(&item.exec);
}

/// Закрывает окна приложения по тем же ключам, что и try_activate_existing
/// (WM_CLASS / app_id / StartupWMClass). Используется пунктом «Закрыть»
/// в контекстном меню: корректно работает на KDE (kdotool), X11 (wmctrl),
/// Hyprland и Sway. Возвращает true, если хотя бы одну команду закрытия
/// удалось выполнить (не гарантирует, что приложение реально завершилось —
/// оно может перехватить close или остаться в трее).
pub fn close_application(item: &DockItem) -> bool {
    let keys = window_match_keys(item);
    if keys.is_empty() {
        return false;
    }
    let mut closed_any = false;

    // --- KDE Plasma: kdotool (Wayland и X11) ---
    if which_cmd("kdotool") {
        for k in &keys {
            // search --class → список window-id → windowclose для каждого
            if let Ok(output) = Command::new("kdotool")
                .args(["search", "--class", k])
                .output()
            {
                if output.status.success() {
                    for id in String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let ok = Command::new("kdotool")
                            .args(["windowclose", id])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .map(|s| s.success())
                            .unwrap_or(false);
                        if ok {
                            closed_any = true;
                            eprintln!("planker: kdotool closed '{id}' (class={k})");
                        }
                    }
                }
            }
            // search --name — для приложений, у которых class не матчится
            if let Ok(output) = Command::new("kdotool")
                .args(["search", "--name", k])
                .output()
            {
                if output.status.success() {
                    for id in String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let ok = Command::new("kdotool")
                            .args(["windowclose", id])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .map(|s| s.success())
                            .unwrap_or(false);
                        if ok {
                            closed_any = true;
                        }
                    }
                }
            }
        }
        if closed_any {
            return true;
        }
    }

    // --- X11: wmctrl -lx → -c (close) ---
    if let Ok(output) = Command::new("wmctrl").args(["-lx"]).output() {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                let lower = line.to_lowercase();
                let matched = keys.iter().any(|k| lower.contains(&k.to_lowercase()));
                if !matched {
                    continue;
                }
                let win_id = line.split_whitespace().next().unwrap_or("");
                if win_id.starts_with("0x") {
                    let ok = Command::new("wmctrl")
                        .args(["-i", "-c", win_id])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if ok {
                        closed_any = true;
                    }
                }
            }
        }
    }

    // --- xdotool (X11) ---
    for k in &keys {
        for (flag, val) in [("--class", k.as_str()), ("--name", k.as_str())] {
            if let Ok(output) = Command::new("xdotool")
                .args(["search", flag, val])
                .output()
            {
                if !output.status.success() {
                    continue;
                }
                for id in String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let ok = Command::new("xdotool")
                        .args(["windowclose", id])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if ok {
                        closed_any = true;
                    }
                }
            }
        }
    }

    // --- Hyprland (Wayland) ---
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        for k in &keys {
            // closewindow class:Class — закрывает все окна с этим class
            let ok = Command::new("hyprctl")
                .args(["dispatch", "closewindow", &format!("class:{k}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                closed_any = true;
            }
        }
    }

    // --- Sway (Wayland) ---
    if std::env::var_os("SWAYSOCK").is_some() {
        for k in &keys {
            // kill — закрывает (предпочтительный путь Sway для закрытия окна)
            let crit = format!("[app_id=\"{k}\"]");
            let ok = Command::new("swaymsg")
                .args([crit.as_str(), "kill"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                closed_any = true;
            }
            let crit2 = format!("[class=\"{k}\"]");
            let ok2 = Command::new("swaymsg")
                .args([crit2.as_str(), "kill"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok2 {
                closed_any = true;
            }
        }
    }

    closed_any
}

pub fn smart_launch(item: &DockItem) {
    // Сначала ищем именно управляемое окно, а не процесс.
    // Процесс может оставаться живым после закрытия окна или скрытия приложения
    // в системный трей. В таком состоянии повторный запуск через .desktop-файл
    // обычно передаёт запрос уже работающему single-instance приложению
    // (D-Bus/активация приложения) и позволяет ему показать окно снова.
    if try_activate_existing(item) {
        eprintln!("planker: focused existing window for '{}'", item.name);
        return;
    }

    // Не блокируем запуск только потому, что процесс уже существует:
    // отсутствие найденного окна не означает, что приложение уже отображено.
    if let Some(desktop) = find_desktop_file_for_item(item) {
        let path_str = desktop.display().to_string();
        if Command::new("gio")
            .args(["launch", &path_str])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            return;
        }
        if let Some(stem) = desktop.file_name().and_then(|s| s.to_str()) {
            if Command::new("gtk-launch")
                .arg(stem)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                return;
            }
        }
    }

    launch_command(&item.exec);
}
