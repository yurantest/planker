        use dock_core::animation::compute_frame;
        use dock_core::config::DockConfig;
        use dock_core::theme::PlankTheme;
        use std::path::{Path, PathBuf};
        use std::process::Command;

        pub struct QtDockBackend;

        impl QtDockBackend {
            pub fn run(config: DockConfig, config_path: PathBuf, theme: PlankTheme) -> Result<(), String> {
                let sample_frame = compute_frame(&config, &theme, Some(80.0), 1.0, None);
                println!(
                    "[Qt6 + LayerShellQt backend] позиция={:?}, элементов={}, длина={:.0}px",
                    sample_frame.position,
                    sample_frame.items.len(),
                    sample_frame.dock_length
                );

                Self::launch_qt6_settings_or_dock(&config, &config_path, &theme)
            }

            pub fn launch_qt6_settings_or_dock(
                config: &DockConfig,
                config_path: &Path,
                theme: &PlankTheme,
            ) -> Result<(), String> {
                let qss = theme.to_qt_stylesheet();
                let cfg_str = config_path.display().to_string();
                let py_script = format!(
                    r#"
import json, os, sys
os.environ.setdefault("QT_LOGGING_RULES", "kf.iconthemes.warning=false")
try:
    from PyQt6.QtWidgets import (
        QApplication, QWidget, QVBoxLayout, QHBoxLayout, QLabel,
        QPushButton, QTabWidget, QComboBox, QSlider, QCheckBox
    )
    from PyQt6.QtGui import QIcon
    from PyQt6.QtCore import Qt
except ImportError:
    from PySide6.QtWidgets import (
        QApplication, QWidget, QVBoxLayout, QHBoxLayout, QLabel,
        QPushButton, QTabWidget, QComboBox, QSlider, QCheckBox
    )
    from PySide6.QtGui import QIcon
    from PySide6.QtCore import Qt

CFG_PATH = {cfg_path:?}
QSS = {qss:?}

app = QApplication(sys.argv)
if QIcon.themeName() in ("", "default"):
    QIcon.setThemeName("hicolor")
app.setStyleSheet(QSS)

with open(CFG_PATH, "r", encoding="utf-8") as f:
    cfg = json.load(f)

def save_cfg():
    with open(CFG_PATH, "w", encoding="utf-8") as f:
        json.dump(cfg, f, indent=2, ensure_ascii=False)

class SettingsWindow(QWidget):
    def __init__(self):
        super().__init__()
        self.setWindowTitle("Настройки Plank · Qt6")
        self.setFixedSize(460, 340)
        root = QVBoxLayout(self)
        root.setContentsMargins(14, 14, 14, 14)
        root.setSpacing(10)

        header = QLabel("Настройки Plank")
        header.setStyleSheet("font-size: 15px; font-weight: bold;")
        root.addWidget(header)

        tabs = QTabWidget()

        p_gen = QWidget()
        l_gen = QVBoxLayout(p_gen)

        row_mode = QHBoxLayout()
        row_mode.addWidget(QLabel("Режим скрытия:"))
        cb_mode = QComboBox()
        modes = [("smart-overlay", "Умный"), ("autohide", "Автоскрытие"), ("always-on-top", "Всегда поверх")]
        for k, txt in modes:
            cb_mode.addItem(txt, k)
        idx_m = [k for k, _ in modes].index(cfg.get("hide_mode", "smart-overlay")) if cfg.get("hide_mode", "smart-overlay") in [k for k, _ in modes] else 0
        cb_mode.setCurrentIndex(idx_m)
        cb_mode.currentIndexChanged.connect(lambda i: (cfg.update({{"hide_mode": cb_mode.itemData(i)}}), save_cfg()))
        row_mode.addWidget(cb_mode)
        l_gen.addLayout(row_mode)

        row_pos = QHBoxLayout()
        row_pos.addWidget(QLabel("Позиция дока:"))
        cb_pos = QComboBox()
        positions = [("bottom", "Внизу"), ("top", "Вверху"), ("left", "Слева"), ("right", "Справа")]
        for k, txt in positions:
            cb_pos.addItem(txt, k)
        cur_p = cfg.get("position", "bottom")
        cb_pos.setCurrentIndex([k for k, _ in positions].index(cur_p) if cur_p in [k for k, _ in positions] else 0)
        cb_pos.currentIndexChanged.connect(lambda i: (cfg.update({{"position": cb_pos.itemData(i)}}), save_cfg()))
        row_pos.addWidget(cb_pos)
        l_gen.addLayout(row_pos)
        l_gen.addStretch()
        tabs.addTab(p_gen, "Общее")

        p_zoom = QWidget()
        l_zoom = QVBoxLayout(p_zoom)

        chk = QCheckBox("Увеличение при наведении")
        chk.setChecked(bool(cfg.get("zoom_enabled", True)))
        chk.toggled.connect(lambda v: (cfg.update({{"zoom_enabled": v}}), save_cfg()))
        l_zoom.addWidget(chk)

        row_sz = QHBoxLayout()
        row_sz.addWidget(QLabel("Размер иконок (px):"))
        val_sz = QLabel(str(int(cfg.get("icon_size", 48))))
        slider = QSlider(Qt.Orientation.Horizontal)
        slider.setRange(32, 96)
        slider.setValue(int(cfg.get("icon_size", 48)))
        slider.valueChanged.connect(lambda v: (val_sz.setText(str(v)), cfg.update({{"icon_size": float(v)}}), save_cfg()))
        row_sz.addWidget(slider)
        row_sz.addWidget(val_sz)
        l_zoom.addLayout(row_sz)
        l_zoom.addStretch()
        tabs.addTab(p_zoom, "Зум")

        p_th = QWidget()
        l_th = QVBoxLayout(p_th)
        row_b = QHBoxLayout()
        row_b.addWidget(QLabel("Графический стек:"))
        cb_b = QComboBox()
        backends = [("auto", "Auto"), ("gtk", "GTK4"), ("qt", "Qt6")]
        for k, txt in backends:
            cb_b.addItem(txt, k)
        cur_b = cfg.get("backend", "auto")
        cb_b.setCurrentIndex([k for k, _ in backends].index(cur_b) if cur_b in [k for k, _ in backends] else 0)
        cb_b.currentIndexChanged.connect(lambda i: (cfg.update({{"backend": cb_b.itemData(i)}}), save_cfg()))
        row_b.addWidget(cb_b)
        l_th.addLayout(row_b)
        l_th.addStretch()
        tabs.addTab(p_th, "Тема и стек")

        root.addWidget(tabs)

        btn_row = QHBoxLayout()
        btn_row.addStretch()
        close_btn = QPushButton("Закрыть")
        close_btn.setObjectName("primary")
        close_btn.clicked.connect(self.close)
        btn_row.addWidget(close_btn)
        root.addLayout(btn_row)

win = SettingsWindow()
win.show()
sys.exit(app.exec())
"#,
                    cfg_path = cfg_str,
                    qss = qss
                );

                let _ = config;
                match Command::new("python3")
                    .env("QT_LOGGING_RULES", "kf.iconthemes.warning=false")
                    .arg("-c")
                    .arg(&py_script)
                    .status()
                {
                    Ok(st) if st.success() => Ok(()),
                    _ => Err(
                        "Для Qt6-бэкенда установите python3-pyqt6 или python3-pyside6 (либо используйте --backend gtk)".to_string(),
                    ),
                }
            }
        }
