Name:           planker
Version:        0.8.0
Release:        1%{?dist}
Summary:        Lightweight dock for GTK4 / Wayland / X11

License:        GPL-3.0-or-later
URL:            https://github.com/planker/planker
Source0:        %{url}/archive/v%{version}/%{name}-%{version}.tar.gz

BuildRequires:  rust >= 1.70
BuildRequires:  cargo
BuildRequires:  pkgconfig(gtk4) >= 4.16
BuildRequires:  pkgconfig(gtk4-layer-shell) >= 1.0
Requires:       gtk4 >= 4.16
Requires:       gtk4-layer-shell >= 1.0
Recommends:     wmctrl
Suggests:       kdotool

%description
Planker is a Plank-inspired dock written in Rust with a GTK4 backend. It runs
on Wayland (via the gtk4-layer-shell protocol) and X11, and shows pinned and
running applications with magnification, launch indicators, drag-and-drop
reordering, folders, and docklets (Trash, Battery).

%prep
%setup -q

%build
cargo build --release

%install
install -Dpm755 target/release/planker %{buildroot}%{_bindir}/planker
install -Dpm644 packaging/planker.desktop \
                %{buildroot}%{_datadir}/applications/planker.desktop
install -Dpm644 packaging/org.planker.metainfo.xml \
                %{buildroot}%{_metainfodir}/org.planker.metainfo.xml
install -Dpm644 packaging/icons/hicolor/scalable/apps/planker.svg \
                %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/planker.svg

%check
cargo test --release --package dock-core

%files
%{_bindir}/planker
%{_datadir}/applications/planker.desktop
%{_metainfodir}/org.planker.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/planker.svg

%changelog
* Mon Dec 08 2026 Planker Maintainers <maintainers@planker.example> - 0.8.0-1
- Initial RPM package.
- Trash icon cross-fade animation, tray-app toggle, docklets, settings window.
