#!/usr/bin/env bash
set -euo pipefail
# Папки отключены по умолчанию: обычный drag-and-drop только переставляет иконки.
# Для экспериментального включения папок: cargo build --release -p planker --features folder-creation
cargo build --release -p planker
mkdir -p dist
cp -f target/release/planker dist/planker
echo "Готово: dist/planker"

# Опциональная установка системных данных (.desktop + иконка):
#   ./build.sh install        — в /usr (нужен sudo)
#   ./build.sh install --user — в ~/.local/share (без sudo)
if [ "${1:-}" = "install" ]; then--features dock-backend-gtk/x11
    PREFIX="/usr"
    [ "${2:-}" = "--user" ] && PREFIX="${HOME}/.local/share"
    install -Dm755 dist/planker "$PREFIX/bin/planker"
    install -Dm644 packaging/planker.desktop "$PREFIX/applications/planker.desktop"
    install -Dm644 packaging/org.planker.metainfo.xml \
        "${PREFIX}/share/metainfo/org.planker.metainfo.xml"
    install -Dm644 packaging/icons/hicolor/scalable/apps/planker.svg \
        "${PREFIX}/share/icons/hicolor/scalable/apps/planker.svg"
    # Обновим кэш иконок, если gtk-update-icon-cache есть.
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q "${PREFIX}/share/icons/hicolor" 2>/dev/null || true
    fi
    echo "Установлено в $PREFIX (бинарник + .desktop + metainfo + иконка)"
fi
