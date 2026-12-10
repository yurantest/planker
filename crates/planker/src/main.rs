use dock_backend_gtk::GtkDockBackend;
use dock_core::config::DockConfig;
use dock_core::environment::restart_process;
use dock_core::theme::{ensure_user_themes_dir, load_dock_theme, resolve_theme_file, PlankTheme};
use std::env;
use std::path::PathBuf;

fn parse_args(args: &[String]) -> (Option<PathBuf>, bool, bool) {
    let mut config_path = None;
    let mut restart = false;
    let mut help = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => help = true,
            "--restart" => restart = true,
            "--config" if i + 1 < args.len() => {
                config_path = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }

    (config_path, restart, help)
}

fn main() {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let (config_path, restart, help) = parse_args(&raw_args);

    if help {
        println!(
            "planker\n\
             Опции:\n\
               --config <путь>           Путь к config.json\n\
               --restart                 Перезапустить процесс\n\
               -h, --help                Показать справку"
        );
        return;
    }

    let cfg_file = config_path.unwrap_or_else(DockConfig::default_path);
    let config = DockConfig::load_or_default(&cfg_file);

    dock_core::set_lang(config.language);
    let _themes_dir = ensure_user_themes_dir();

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

    let requested_theme = {
        let tn = config.theme_name.trim();
        let low = tn.to_ascii_lowercase();
        if tn.is_empty() || low == "system" || low == "auto" {
            "Default".to_string()
        } else {
            tn.to_string()
        }
    };

    let mut theme = resolve_theme_file(&requested_theme)
        .map(|p| load_dock_theme(&p))
        .unwrap_or_else(PlankTheme::default);
    theme.normalize_for_icon_size(config.icon_size);

    if let Err(err) = GtkDockBackend::run(config, cfg_file, theme) {
        eprintln!("Ошибка запуска GTK-бэкенда: {err}");
        std::process::exit(1);
    }
}
