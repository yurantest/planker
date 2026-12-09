use dock_core::animation::compute_frame;
use dock_core::config::DockConfig;
use dock_core::desktop::{item_is_running, scan_procs_at, ProcSnapshot};
use dock_core::theme::PlankTheme;
use dock_core::DockItem;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

#[test]
fn frame_computes_items_and_length() {
    let cfg = DockConfig::default();
    let theme = PlankTheme::default();
    let frame = compute_frame(&cfg, &theme, Some(64.0), 1.0, None);
    assert_eq!(frame.items.len(), cfg.items.len());
    assert!(frame.dock_length > cfg.icon_size);
}

#[test]
fn folder_roundtrip() {
    let folder = DockItem::new_folder(
        "f1",
        "Games",
        vec![
            DockItem::new_app("a", "A", "icon-a", "exec-a"),
            DockItem::new_app("b", "B", "icon-b", "exec-b"),
        ],
    );
    assert!(folder.is_folder());
    assert_eq!(folder.children.len(), 2);

    let json = serde_json::to_string(&folder).unwrap();
    let back: DockItem = serde_json::from_str(&json).unwrap();
    assert!(back.is_folder());
    assert_eq!(back.children.len(), 2);
}

// ===== Wine / Lux Wine: индикатор игры =====
//
// Воссоздаём минимальную /proc-структуру во временной директории, чтобы
// детерминированно проверить логику item_is_running для wine-игр.
// Lux Wine (https://github.com/VHSgunzo/lux-wine) отличает «игра запущена»
// от «живёт контейнер lwrun» именно так: маркер .exe ищется только в
// cmdline настоящих wine-процессов (wine(64)?-preloader / wineserver),
// а не в cmdline самого лаунчера.

struct FakeProc {
    comm: &'static str,
    /// cmdline: argv, склеенный NUL-байтами (как в /proc/<pid>/cmdline).
    cmdline: &'static [&'static str],
    /// exe-симлинк: указывает на путь, чей basename = wine(64)?-preloader / wineserver
    /// для wine-процессов, либо None для обычного процесса.
    exe_target_basename: Option<&'static str>,
}

impl FakeProc {
    fn write(&self, pid_dir: &PathBuf) {
        fs::write(pid_dir.join("comm"), self.comm).unwrap();
        let mut bytes = Vec::new();
        for (i, arg) in self.cmdline.iter().enumerate() {
            if i > 0 {
                bytes.push(0u8);
            }
            bytes.extend_from_slice(arg.as_bytes());
        }
        fs::write(pid_dir.join("cmdline"), bytes).unwrap();
        if let Some(basename) = self.exe_target_basename {
            // /proc/<pid>/exe — symlink. read_link берёт basename цели;
            // для теста достаточно, чтобы цель оканчивалась на нужный basename.
            let target = format!("/opt/wine/bin/{basename}");
            std::os::unix::fs::symlink(&target, pid_dir.join("exe")).unwrap();
        }
    }
}

/// Строит фейковую /proc-структуру и возвращает путь-корень.
fn build_fake_proc(procs: &[FakeProc]) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "planker-test-proc-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    for (i, p) in procs.iter().enumerate() {
        let pid_dir = root.join((1000 + i).to_string());
        fs::create_dir_all(&pid_dir).unwrap();
        p.write(&pid_dir);
    }
    root
}

fn snap(procs: &[FakeProc]) -> ProcSnapshot {
    let root = build_fake_proc(procs);
    let snap = scan_procs_at(root.to_str().unwrap());
    let _ = fs::remove_dir_all(&root);
    snap
}

/// Lux Wine .desktop ярлык игры: Exec='/usr/bin/lux-wine' '/path/to/game.exe'
fn lw_game_item() -> DockItem {
    DockItem::new_app(
        "witcher3",
        "Witcher3",
        "witcher3",
        "'/usr/bin/lux-wine' '/home/user/Games/Witcher3.exe'",
    )
}

/// Сценарий 1: игра запущена — есть wine-preloader, чей cmdline содержит
/// путь к .exe. Точка должна гореть.
#[test]
fn wine_game_running_when_preloader_has_exe() {
    let s = snap(&[FakeProc {
        comm: "wine64-preloade",
        cmdline: &[
            "/opt/wine/bin/wine64-preloader",
            "Z:\\home\\user\\Games\\Witcher3.exe",
        ],
        exe_target_basename: Some("wine64-preloader"),
    }]);
    assert!(item_is_running(&lw_game_item(), &s), "игра запущена — точка должна гореть");
}

/// Сценарий 2 (главный баг): игра закрыта, но живёт контейнер lwrun/lux-wine,
/// в чьём cmdline упоминается путь к .exe. Точка должна ПОГАСНУТЬ.
#[test]
fn wine_game_not_running_when_only_launcher_has_exe() {
    let s = snap(&[FakeProc {
        comm: "lwrun",
        cmdline: &["/usr/bin/lwrun", "/home/user/Games/Witcher3.exe"],
        exe_target_basename: Some("lwrun"),
    }]);
    assert!(
        !item_is_running(&lw_game_item(), &s),
        "lwrun живёт без wine-preloader → игра закрыта, точка должна погаснуть"
    );
}

/// Сценарий 3: живёт только служебный запускатель `start.exe /exec` (Lux Wine
/// прокси для старта .exe). Он wine-preloader, но это не сама игра — точка
/// должна погаснуть.
#[test]
fn wine_game_not_running_when_only_start_exe_proxy() {
    let s = snap(&[FakeProc {
        comm: "wine64-preloade",
        cmdline: &[
            "/opt/wine/bin/wine64-preloader",
            "C:\\windows\\system32\\start.exe",
            "/exec",
            "Z:\\home\\user\\Games\\Witcher3.exe",
        ],
        exe_target_basename: Some("wine64-preloader"),
    }]);
    assert!(
        !item_is_running(&lw_game_item(), &s),
        "start.exe /exec — прокси запускатель, не сама игра"
    );
}

/// Сценарий 4: смесь — контейнер lwrun И wine-preloader с .exe одновременно
/// (нормальное состояние во время игры). Точка горит.
#[test]
fn wine_game_running_with_launcher_and_preloader() {
    let s = snap(&[
        FakeProc {
            comm: "lwrun",
            cmdline: &["/usr/bin/lwrun", "/home/user/Games/Witcher3.exe"],
            exe_target_basename: Some("lwrun"),
        },
        FakeProc {
            comm: "wine64-preloade",
            cmdline: &[
                "/opt/wine/bin/wine64-preloader",
                "Z:\\home\\user\\Games\\Witcher3.exe",
            ],
            exe_target_basename: Some("wine64-preloader"),
        },
    ]);
    assert!(item_is_running(&lw_game_item(), &s));
}

/// Сценарий 5: wineserver без .exe-маркера (служба, не игра) — точка не горит.
#[test]
fn wineserver_alone_is_not_the_game() {
    let s = snap(&[FakeProc {
        comm: "wineserver",
        cmdline: &["/opt/wine/bin/wineserver", "--foreground"],
        exe_target_basename: Some("wineserver"),
    }]);
    assert!(!item_is_running(&lw_game_item(), &s));
}

/// Сценарий 6: обычное нативное приложение (не wine) — точка по basename процесса.
#[test]
fn native_app_running_by_basename() {
    let s = snap(&[FakeProc {
        comm: "firefox",
        cmdline: &["/usr/lib/firefox/firefox"],
        exe_target_basename: Some("firefox"),
    }]);
    let item = DockItem::new_app("firefox", "Firefox", "firefox", "firefox");
    assert!(item_is_running(&item, &s));
}

/// Сценарий 7: обычное приложение закрыто — точка гаснет.
#[test]
fn native_app_not_running() {
    let s = snap(&[FakeProc {
        comm: "ls",
        cmdline: &["/bin/ls"],
        exe_target_basename: Some("ls"),
    }]);
    let item = DockItem::new_app("firefox", "Firefox", "firefox", "firefox");
    assert!(!item_is_running(&item, &s));
}

/// Снимок должен заполнять wine_cmdlines только wine-процессами.
#[test]
fn snapshot_separates_wine_cmdlines() {
    let s = snap(&[
        FakeProc {
            comm: "lwrun",
            cmdline: &["/usr/bin/lwrun", "x.exe"],
            exe_target_basename: Some("lwrun"),
        },
        FakeProc {
            comm: "wine64-preloade",
            cmdline: &["/opt/wine/bin/wine64-preloader", "x.exe"],
            exe_target_basename: Some("wine64-preloader"),
        },
    ]);
    let names: HashSet<&str> = s.names.iter().map(|s| s.as_str()).collect();
    // lwrun — разделяемый лаунчер (в чёрном списке is_shared_launcher),
    // поэтому в names его быть не должно: именно поэтому он не зажигает
    // точку у wine-игр как «обычное приложение».
    assert!(!names.contains("lwrun"), "lwrun должен фильтроваться из names");
    assert_eq!(s.wine_cmdlines.len(), 1, "только wine-preloader попадает в wine_cmdlines");
    assert!(s.wine_cmdlines[0].contains("wine64-preloader"));
}
