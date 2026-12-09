#!/usr/bin/env bash
#
# Сборка .deb-пакета Planker для свежих Debian/Ubuntu (GTK 4.16+).
#
# Два режима:
#   packaging/build-deb.sh              # быстрый: из готового dist/planker через dpkg-deb
#   packaging/build-deb.sh --full       # полный: dpkg-buildpackage (нужен debhelper + dh-cargo)
#
# Быстрый режим (--deb) собирает пакет из предварительно собранного бинарника
# (./build.sh должен быть запущен). Зависимости пакета проставляются в control;
# сами libgtk-4-1 / libgtk4-layer-shell0 тянутся из репозитория дистрибутива.
#
# Полный режим (--full) требует: sudo apt install debhelper dh-cargo
#   libgtk-4-dev libgtk4-layer-shell-dev pkg-config — и собирает из исходников
#   «по-настоящему» через debian/rules (dh-cargo). Используется при поддержке
#   пакета в дистрибутиве.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEB_DIR="$ROOT/packaging/debian"
DIST="$ROOT/dist"
ARCH="$(dpkg-architecture -qDEB_HOST_ARCH 2>/dev/null || echo amd64)"
VERSION="0.8.0"
REVISION="1"
PKG="planker"

MODE="${1:---deb}"

case "$MODE" in
    --full)
        echo "==> Полная сборка через dpkg-buildpackage (нужен debhelper + dh-cargo)..."
        cd "$ROOT"
        # debian/ должен лежать в корне исходников для dpkg-buildpackage.
        if [ ! -d debian ]; then
            ln -s packaging/debian debian
        fi
        dpkg-buildpackage -us -uc -b
        echo "==> .deb собран в родительском каталоге"
        ;;
    --deb|"")
        echo "==> Быстрая сборка .deb из готового бинарника (dpkg-deb)..."
        if [ ! -x "$DIST/planker" ]; then
            echo "Сначала соберите бинарник: ./build.sh"; exit 1
        fi

        # Дерево пакета: planker_<ver>-<rev>_<arch>/{DEBIAN,usr/...}
        STAGE="$DIST/${PKG}_${VERSION}-${REVISION}_${ARCH}"
        rm -rf "$STAGE"
        mkdir -p "$STAGE/DEBIAN" \
                 "$STAGE/usr/bin" \
                 "$STAGE/usr/share/applications" \
                 "$STAGE/usr/share/metainfo" \
                 "$STAGE/usr/share/icons/hicolor/scalable/apps"

        # Файлы пакета.
        install -Dm755 "$DIST/planker" "$STAGE/usr/bin/planker"
        install -Dm644 "$ROOT/packaging/planker.desktop" \
                       "$STAGE/usr/share/applications/planker.desktop"
        install -Dm644 "$ROOT/packaging/org.planker.metainfo.xml" \
                       "$STAGE/usr/share/metainfo/org.planker.metainfo.xml"
        install -Dm644 "$ROOT/packaging/icons/hicolor/scalable/apps/planker.svg" \
                       "$STAGE/usr/share/icons/hicolor/scalable/apps/planker.svg"

        # DEBIAN/control (без полей Source/Vcs — для бинарного пакета).
        # Зависимости shlibs определяются через dpkg-shlibdeps при --full;
        # здесь проставляем вручную по известным линкуемым библиотекам.
        cat > "$STAGE/DEBIAN/control" <<EOF
Package: $PKG
Version: $VERSION-$REVISION
Architecture: $ARCH
Maintainer: Planker Maintainers <maintainers@planker.example>
Installed-Size: $(du -sk "$STAGE/usr" | cut -f1)
Depends: libgtk-4-1 (>= 4.16), libgtk4-layer-shell0 (>= 1.0), libc6
Recommends: wmctrl
Suggests: kdotool, hyprctl | swaymsg
Section: x11
Priority: optional
Homepage: https://github.com/planker/planker
Description: Lightweight dock for GTK4 / Wayland / X11
 Planker is a Plank-inspired dock written in Rust with a GTK4 backend.
 It runs on Wayland (via the gtk4-layer-shell protocol) and X11, and shows
 pinned and running applications with magnification, launch indicators,
 drag-and-drop reordering, folders, and docklets (Trash, Battery).
EOF

        # Опциональные скрипты: postinst обновляет кэш иконок.
        cat > "$STAGE/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ -x "$(command -v gtk-update-icon-cache)" ]; then
    gtk-update-icon-cache -q /usr/share/icons/hicolor 2>/dev/null || true
fi
if [ -x "$(command -v update-desktop-database)" ]; then
    update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi
exit 0
EOF
        chmod 755 "$STAGE/DEBIAN/postinst"

        # Собственно сборка .deb.
        DEB="$DIST/${PKG}_${VERSION}-${REVISION}_${ARCH}.deb"
        dpkg-deb --build --root-owner-group "$STAGE" "$DEB"
        rm -rf "$STAGE"
        echo "==> Готово: $DEB"
        echo "    Установка: sudo dpkg -i $DEB"
        echo "    (при отсутствии зависимостей: sudo apt install -f)"
        ;;
    *)
        echo "Использование: $0 [--deb|--full]" >&2; exit 2 ;;
esac
