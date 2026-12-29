# SPDX-License-Identifier: GPL-3.0-only
#
# Builds from the source archive that packaging/make-source.sh writes: this
# tree with the three forks (cosmic-comp, smithay, cosmic-settings) inside it.
#   sh packaging/make-source.sh 1.12.0+hdr2 ~/rpmbuild/SOURCES
#   rpmbuild -bb packaging/rpm/cosmic-hdr.spec
# Cargo downloads the crates, so the build needs the network (mock:
# --enable-network).
#
# Only the binaries differ from stock COSMIC; everything else (data files,
# the session, the libraries loaded at run time) comes from the stock
# packages this one requires. No upper bound on those: an update of stock
# COSMIC must never be held back by this package.

# The binaries are what `cosmic-hdr report` identifies by content; no
# separate debug packages.
%global debug_package %{nil}

Name:           cosmic-hdr
Version:        1.12.0+hdr2
Release:        1%{?dist}
Summary:        COSMIC desktop with native HDR, as a login entry beside stock COSMIC

# cosmic-comp, cosmic-settings and this tree: GPL-3.0-only. smithay: MIT.
License:        GPL-3.0-only AND MIT
URL:            https://github.com/FisiFla/cosmic-hdr
Source0:        %{name}-%{version}.tar.gz

ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo >= 1.95
BuildRequires:  rust >= 1.95
BuildRequires:  gcc
BuildRequires:  pkgconfig
BuildRequires:  pkgconfig(dav1d)
BuildRequires:  pkgconfig(egl)
BuildRequires:  pkgconfig(fontconfig)
BuildRequires:  pkgconfig(gbm)
BuildRequires:  pkgconfig(libdisplay-info)
BuildRequires:  pkgconfig(libinput)
BuildRequires:  pkgconfig(libseat)
BuildRequires:  pkgconfig(libsystemd)
BuildRequires:  pkgconfig(libudev)
BuildRequires:  pkgconfig(pixman-1)
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  pkgconfig(wayland-server)
BuildRequires:  pkgconfig(xcb)
BuildRequires:  pkgconfig(xkbcommon)

Requires:       cosmic-comp >= 1.12.0
Requires:       cosmic-session >= 1.12.0
Requires:       cosmic-settings >= 1.12.0
Suggests:       mpv

%description
A build of the COSMIC compositor that drives displays as HDR10: an SDR
desktop at a brightness you choose, HDR video and games through the Wayland
colour management protocol, and an HDR switch per display in Settings.

It is installed beside stock COSMIC and replaces none of its files. Pick
"COSMIC (HDR)" at the login screen to use it; the stock entry stays as it is.

%prep
%autosetup -n %{name}-%{version}

%build
# The binaries keep source paths for their panic messages: not the builder's
# directories. (%%check runs in a shell of its own and builds test binaries
# only, which are not packaged.)
# No debug information: there are no debug packages for it to go to, and
# linking the compositor with it takes more memory than a small builder has.
# The last -Cdebuginfo is the one that counts.
export RUSTFLAGS="${RUSTFLAGS:-} -Cdebuginfo=0 --remap-path-prefix=$PWD=/usr/src/cosmic-hdr --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/usr/src/cargo"
cargo build --locked --release --manifest-path cosmic-comp/Cargo.toml \
    -p cosmic-comp -p cosmic-hdr
cargo build --locked --release --manifest-path cosmic-settings/Cargo.toml \
    -p cosmic-settings
# By itself: built together with cosmic-settings, both would get the union of
# their libcosmic features, and the settings app is tested as it is.
cargo build --locked --release --manifest-path cosmic-settings/Cargo.toml \
    -p cosmic-hdr-applet

%check
cargo test --locked --manifest-path cosmic-comp/Cargo.toml \
    -p cosmic-hdr -p cosmic-comp-color -p cosmic-comp-config

%install
# /usr/lib, not %%{_libdir}: cosmic-hdr looks for the compositor in
# ../lib/cosmic-hdr beside itself.
COMP=cosmic-comp/target/release/cosmic-comp \
CLI=cosmic-comp/target/release/cosmic-hdr \
SETTINGS=cosmic-settings/target/release/cosmic-settings \
APPLET=cosmic-settings/target/release/cosmic-hdr-applet \
DESTDIR=%{buildroot} \
BINDIR=%{_bindir} \
LIBDIR=%{_prefix}/lib/cosmic-hdr \
SESSIONDIR=%{_datadir}/wayland-sessions \
DATADIR=%{_datadir} \
    sh packaging/install-files.sh

%files
%license LICENSE
%doc README.md
%{_bindir}/cosmic-hdr
%{_bindir}/start-cosmic-hdr
%{_bindir}/cosmic-hdr-applet
%dir %{_prefix}/lib/cosmic-hdr
%{_prefix}/lib/cosmic-hdr/cosmic-comp
%{_prefix}/lib/cosmic-hdr/cosmic-settings
%{_datadir}/wayland-sessions/cosmic-hdr.desktop
%{_datadir}/applications/cosmic-hdr-applet.desktop
%{_datadir}/icons/hicolor/scalable/apps/cosmic-hdr-applet-symbolic.svg
%{_mandir}/man1/cosmic-hdr.1*
%{_mandir}/man1/start-cosmic-hdr.1*
%{_datadir}/bash-completion/completions/cosmic-hdr
%{_datadir}/zsh/site-functions/_cosmic-hdr
%{_datadir}/fish/vendor_completions.d/cosmic-hdr.fish

%changelog
* Tue Dec 29 2026 COSMIC HDR packaging <178667469+FisiFla@users.noreply.github.com> - 1.12.0+hdr2-1
- Crash, mouse pointer and display settings fixes; see CHANGELOG.md.

* Wed Dec 02 2026 COSMIC HDR packaging <flavio@fisicaro.xyz> - 1.12.0+hdr1-1
- First packaged build: COSMIC epoch 1.12.0 with native HDR.
