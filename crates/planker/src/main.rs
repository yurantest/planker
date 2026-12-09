use dock_backend_gtk::GtkDockBackend;
use dock_core::config::DockConfig;
use dock_core::environment::{resolve_backend, restart_process, ResolvedBackend};
use dock_core::theme::{ensure_user_themes_dir, load_dock_theme, resolve_theme_file, PlankTheme};
use dock_core::BackendKind;
use std::env;
use std::path::PathBuf;

fn parse_args(args: &[String]) -> (Option<BackendKind>, Option<PathBuf>, bool, bool) {
    let mut backend_override = None;
    let mut config_path = None;
    let mut restart = false;
    let mut help = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => help = true,
            "--restart" => restart = true,
            "--backend" if i + 1 < args.len() => {
                backend_override = match args[i + 1].to_ascii_lowercase().as_str() {
                    "auto" => Some(BackendKind::Auto),
                    "gtk" | "gtk4" => Some(BackendKind::Gtk),
                    "qt" | "qt6" => Some(BackendKind::Qt),
                    other => {
                        eprintln!("Неизвестный бэкенд: {other} (ожидается auto|gtk|qt)");
                        None
                    }
                };
                i += 1;
            }
            "--config" if i + 1 < args.len() => {
                config_path = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }

    (backend_override, config_path, restart, help)
}

fn main() {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let (backend_override, config_path, restart, help) = parse_args(&raw_args);

    if help {
        println!(
            "planker v0.8.0-dev\n\
             Опции:\n\
               --backend <auto|gtk|qt>   Выбрать стек рендеринга\n\
               --config <путь>           Путь к config.json\n\
               --restart                 Перезапустить процесс\n\
               -h, --help                Показать справку"
        );
        return;
    }

    let cfg_file = config_path.unwrap_or_else(DockConfig::default_path);
    let mut config = DockConfig::load_or_default(&cfg_file);

    // Устанавливаем активный язык переводов из config — до построения UI,
    // чтобы все строки (настройки, меню, popover) сразу были на нужном языке.
    dock_core::set_lang(config.language);

    // Гарантируем, что пользовательская папка тем существует и содержит
    // встроенные темы (Default/Light/Glass/Mono). Без этого на машине без
    // оригинального Plank список тем пуст, и resolve_theme_file всегда
    // откатывается на дефолт. Идемпотентно — пользовательские темы не трогает.
    let _themes_dir = ensure_user_themes_dir();

    if let Some(b) = backend_override {
        config.backend = b;
        let _ = config.save(&cfg_file);
    }

    if restart {
        let clean_args: Vec<String> = raw_args
            .into_iter()
            .filter(|a| a != "--restart")
            .collect();
        if let Err(e) = restart_process(&clean_args) {
            eprintln!("Ошибка перезапуска: {e}");
        }
        return;
    }

    let mut theme = resolve_theme_file(&config.theme_name)
        .map(|p| load_dock_theme(&p))
        .unwrap_or_else(PlankTheme::default);
    // Конвертация «сырых» отступов Plank (десятые от IconSize) в px.
    theme.normalize_for_icon_size(config.icon_size);

    let active = resolve_backend(config.backend, backend_override);

    let res = match active {
        ResolvedBackend::Gtk => GtkDockBackend::run(config, cfg_file, theme),
        ResolvedBackend::Qt => {
            // Qt-рендеринг дока пока не реализован (см. технический обзор, раздел 6).
            // Чтобы переключение --backend qt не ломало док, прозрачно используем GTK4.
            eprintln!(
                "planker: Qt-бэкенд не реализован как док; используется GTK4 + gtk4-layer-shell."
            );
            GtkDockBackend::run(config, cfg_file, theme)
        }
    };

    if let Err(err) = res {
        eprintln!("Ошибка запуска бэкенда: {err}");
        std::process::exit(1);
    }
}
