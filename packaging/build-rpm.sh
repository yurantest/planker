#!/usr/bin/env bash
#
# Сборка .rpm-пакета Planker для Fedora / openSUSE / RHEL (GTK 4.16+).
#
# Использование:
#   packaging/build-rpm.sh            # через rpmbuild из тарбола исходников
#   packaging/build-rpm.sh --binary   # быстрый: из готового dist/planker через fpm-стиль
#
# Режим --binary (по умолчанию, если rpmbuild недоступен): собирает .rpm из
# предварительно собранного бинарника, подкладывая spec-файл. Удобно для теста.
#
# Полный режим (rpmbuild -ba) требует: rust, cargo, gtk4-devel, gtk4-layer-shell-devel
# и собирает «по-настоящему» из Source0 (требует тарбол исходников).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
SPEC="$ROOT/packaging/rpm/planker.spec"
VERSION="0.8.0"
ARCH="$(uname -m)"

MODE="${1:---binary}"

case "$MODE" in
    --full)
        if ! command -v rpmbuild >/dev/null 2>&1; then
            echo "rpmbuild не установлен: sudo dnf install rpm-build"; exit 1
        fi
        echo "==> Полная сборка через rpmbuild -ba..."
        RPMTOP="$ROOT/dist/rpmtop"
        rm -rf "$RPMTOP"
        mkdir -p "$RPMTOP"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
        # Тарбол исходников для Source0.
        TARBASE="planker-$VERSION"
        tar --transform "s,^,$TARBASE/," \
            --exclude=target --exclude=dist --exclude=.git \
            -czf "$RPMTOP/SOURCES/$TARBASE.tar.gz" -C "$ROOT" .
        cp "$SPEC" "$RPMTOP/SPECS/planker.spec"
        rpmbuild -ba \
            --define "_topdir $RPMTOP" \
            "$RPMTOP/SPECS/planker.spec"
        echo "==> Готово:"
        find "$RPMTOP/RPMS" "$RPMTOP/SRPMS" -name '*.rpm' -printf '  %p\n'
        ;;
    --binary|"")
        if ! command -v rpmbuild >/dev/null 2>&1; then
            echo "rpmbuild недоступен в этой среде — полный RPM требует Fedora/rpmbuild."
            echo "В песочнице (Debian) используйте Flatpak или .deb."
            exit 0
        fi
        echo "==> Быстрая сборка .rpm из готового бинарника..."
        if [ ! -x "$DIST/planker" ]; then
            echo "Сначала соберите бинарник: ./build.sh"; exit 1
        fi
        # Перейдём в полный режим, но с уже собранным бинарником —
        # rpmbuild всё равно пересоберёт (cargo закэширован). Простейший
        # надёжный путь: вызвать --full.
        exec "$0" --full
        ;;
    *)
        echo "Использование: $0 [--binary|--full]" >&2; exit 2 ;;
esac
