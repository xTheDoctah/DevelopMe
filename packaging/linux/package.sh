#!/bin/sh
# Crea .tar.gz, .deb e .rpm in dist/, da target/release/fucina già compilato.
set -eu
cd "$(dirname "$0")/../.."
version="$1"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p dist
dist="$PWD/dist"

files() {
    install -Dm755 target/release/fucina "$1/usr/bin/fucina"
    install -Dm644 packaging/linux/fucina.desktop "$1/usr/share/applications/fucina.desktop"
    install -Dm644 packaging/linux/fucina.svg "$1/usr/share/icons/hicolor/scalable/apps/fucina.svg"
    install -Dm644 LICENSE "$1/usr/share/doc/fucina/LICENSE"
    install -Dm644 crates/app/assets/JetBrainsMono-OFL.txt "$1/usr/share/doc/fucina/JetBrainsMono-OFL.txt"
}

name="fucina-$version-linux-x64"
files "$work/tar/$name"
tar -C "$work/tar" --owner=0 --group=0 -czf "$dist/$name.tar.gz" "$name"

files "$work/deb"
mkdir -p "$work/deb/DEBIAN"
cat > "$work/deb/DEBIAN/control" <<CONTROL
Package: fucina
Version: $version
Architecture: amd64
Maintainer: xTheDoctah
Section: devel
Priority: optional
Installed-Size: $(du -sk "$work/deb/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libfontconfig1, libvulkan1 | libegl1
Recommends: git, mesa-vulkan-drivers
Description: Editor di codice nativo
CONTROL
dpkg-deb --root-owner-group --build "$work/deb" "$dist/fucina_${version}_amd64.deb"

files "$work/rpm"
# Le librerie collegate le trova rpmbuild; queste si caricano solo all'avvio.
cat > "$work/fucina.spec" <<SPEC
Name: fucina
Version: $version
Release: 1
Summary: Editor di codice nativo
License: MIT AND OFL-1.1
Requires: fontconfig
Requires: (libvulkan.so.1()(64bit) or libEGL.so.1()(64bit))
Recommends: git
%description
Editor di codice nativo per Linux, Windows e macOS.
%files
/usr/bin/fucina
/usr/share/applications/fucina.desktop
/usr/share/icons/hicolor/scalable/apps/fucina.svg
/usr/share/doc/fucina
SPEC
rpmbuild -bb --target x86_64 --buildroot "$work/rpm" \
    --define "_topdir $work/rpmbuild" --define "_rpmdir $dist" \
    --define "_rpmfilename fucina-$version-1.x86_64.rpm" \
    --define "__spec_install_pre %{nil}" --define "__os_install_post %{nil}" \
    --define "debug_package %{nil}" --define "_build_id_links none" \
    "$work/fucina.spec"
