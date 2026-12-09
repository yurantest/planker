#!/usr/bin/env bash
#
# Сборка Planker во Flatpak. Требует: flatpak + flatpak-builder.
#
# Использование:
#   packaging/flatpak/build-flatpak.sh             # собрать + установить локально (--user)
#   packaging/flatpak/build-flatpak.sh --bundle    # то же + .flatpak single-file bundle
#   packaging/flatpak/build-flatpak.sh --repo PATH # собрать в репозиторий PATH (для публикации)
#
# Что делает скрипт:
#   1. Ставит runtime org.gnome.Platform//47 + SDK + rust-stable extension.
#   2. Генерирует generated-sources.json (offline-источники Rust) из Cargo.lock
#      через flatpak-builder-tools/cargo/flatpak-cargo-generator.py.
#   3. Запускает flatpak-builder: meson-модуль libgtk4-layer-shell 1.0.4
#      (shared, в GNOME runtime его нет), затем сам Planker (cargo --offline).
#   4. (опц.) собирает .flatpak bundle / репозиторий для распространения.
#
# Зависимости: flatpak, flatpak-builder, python3 (>=3.11 — tomllib встроен;
#   на 3.10 и ниже: pip install tomli), git.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
MANIFEST="$ROOT/packaging/flatpak/org.planker.json"
BUILD_DIR="$ROOT/packaging/flatpak/build"
APP_ID="org.planker"
RUNTIME_VERSION="47"
RUST_EXTENSION_VERSION="24.08"

MODE="${1:-local}"

# --- 1. runtime + sdk + rust extension -------------------------------------
echo "==> Установка runtime org.gnome.Platform//$RUNTIME_VERSION и SDK..."
flatpak install -y --user flathub \
    "org.gnome.Platform//$RUNTIME_VERSION" \
    "org.gnome.Sdk//$RUNTIME_VERSION" \
    "org.freedesktop.Sdk.Extension.rust-stable//$RUST_EXTENSION_VERSION" || true

# --- 2. генератор cargo-источников ------------------------------------------
GEN="$BUILD_DIR/flatpak-builder-tools"
if [ ! -d "$GEN" ]; then
    echo "==> Качаю flatpak-builder-tools..."
    mkdir -p "$BUILD_DIR"
    git clone --depth 1 https://github.com/flatpak/flatpak-builder-tools.git "$GEN"
fi

echo "==> Генерирую generated-sources.json из Cargo.lock..."
# python >= 3.11 имеет встроенный tomllib; на 3.10 потребуется tomli (pip install tomli).
python3 "$GEN/cargo/flatpak-cargo-generator.py" \
    "$ROOT/Cargo.lock" \
    -o "$ROOT/packaging/flatpak/generated-sources.json"

# --- 3. flatpak-builder ------------------------------------------------------
echo "==> Сборка $APP_ID..."
case "$MODE" in
    --bundle)
        flatpak-builder --user --install --force-clean \
            "$BUILD_DIR/repo" "$MANIFEST"
        echo "==> Сборка .flatpak bundle..."
        BUNDLE="$ROOT/packaging/flatpak/${APP_ID}.flatpak"
        flatpak build-bundle ~/.local/share/flatpak/repo "$BUNDLE" "$APP_ID"
        echo "Готово bundle: $BUNDLE"
        ;;
    --repo)
        REPO_PATH="${2:?укажите путь репозитория: --repo /path/to/repo}"
        flatpak-builder --force-clean --repo="$REPO_PATH" \
            "$BUILD_DIR/repo" "$MANIFEST"
        echo "Готово репозиторий: $REPO_PATH"
        echo "Установка оттуда: flatpak install --user $REPO_PATH $APP_ID"
        ;;
    local|*)
        flatpak-builder --user --install --force-clean \
            "$BUILD_DIR/repo" "$MANIFEST"
        echo "==> Готово. Запуск: flatpak run $APP_ID"
        ;;
esac
