#!/bin/sh
# Packs a release build of Bridgey for Linux as a .deb (Debian, Ubuntu, Mint, Pop!_OS) and an .rpm (Fedora, openSUSE,
# RHEL-likes) that install it system-wide on the distribution's own GTK 4 and libadwaita:
#
#   linux/packaging/packages.sh BINARY VERSION OUTPUT_PREFIX
#
# writes OUTPUT_PREFIX.deb and OUTPUT_PREFIX.rpm. VERSION is the edition's name (1.1.0, 1.1.0-beta.2,
# 1.1.0-nightly.20261116); the packages carry it with a tilde (1.1.0~beta.2), which both formats sort before 1.1.0.
#
# Files: /usr/bin/bridgey-linux, /usr/share/bridgey (fonts, icons, licence, package-format: how the self-updater knows
# which package to fetch), the desktop entry, the AppStream metadata, the polkit action the Account page asks the
# person's password with, and the icon. Build on the oldest system the
# packages support (linux/build/Dockerfile, Ubuntu 24.04): the binary needs glibc 2.39, GTK 4.14 and libadwaita 1.5.
set -eu

BIN=$1
VERSION=$2
OUT=$3
ROOT=$(cd "$(dirname -- "$0")/../.." && pwd)
NAME=bridgey-rr
PKG_VERSION=$(printf '%s' "$VERSION" | sed 's/-/~/')
ARCH=$(uname -m)
case "$ARCH" in
  x86_64) DEB_ARCH=amd64 ;;
  aarch64) DEB_ARCH=arm64 ;;
  *) echo "packages: no package architecture for $ARCH" >&2; exit 2 ;;
esac
SUMMARY="Clipboard, files and notifications between your devices"

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# The installed tree, shared by both formats; FORMAT is written per package.
stage() {
  root=$1
  format=$2
  mkdir -p "$root/usr/bin" "$root/usr/share/bridgey" "$root/usr/share/applications" "$root/usr/share/metainfo" \
    "$root/usr/share/icons/hicolor/scalable/apps" "$root/usr/share/polkit-1/actions" "$root/usr/share/doc/$NAME"
  install -m 755 "$BIN" "$root/usr/bin/bridgey-linux"
  strip --strip-unneeded "$root/usr/bin/bridgey-linux" 2>/dev/null || true
  cp -r "$ROOT/linux/data/icons" "$ROOT/linux/data/fonts" "$root/usr/share/bridgey/"
  # The symbolic icons Bridgey uses, from GNOME's Adwaita theme (CC BY-SA 3.0 or LGPL 3), so desktops with another icon
  # theme (KDE's Breeze, Xfce's) still show every one.
  for icon in $(grep -rhoE '"[a-z-]+-symbolic"' "$ROOT/linux/src" | tr -d '"' | sort -u) \
    window-close-symbolic window-maximize-symbolic window-minimize-symbolic window-restore-symbolic system-search-symbolic \
    edit-find-symbolic go-previous-symbolic pan-down-symbolic pan-end-symbolic pan-start-symbolic document-edit-symbolic \
    object-select-symbolic edit-clear-symbolic edit-copy-symbolic folder-symbolic user-home-symbolic; do
    src=$(find /usr/share/icons/Adwaita/symbolic -name "$icon.svg" 2>/dev/null | head -n 1)
    [ -n "$src" ] && cp "$src" "$root/usr/share/bridgey/icons/"
  done
  cp /usr/share/doc/adwaita-icon-theme/copyright "$root/usr/share/bridgey/icons/ADWAITA-COPYRIGHT" 2>/dev/null || true
  printf '%s\n' "$format" > "$root/usr/share/bridgey/package-format"
  cp "$ROOT/LICENSE" "$ROOT/NOTICE" "$root/usr/share/doc/$NAME/"
  cp "$ROOT/linux/data/in.roundrobin.bridgey.metainfo.xml" "$root/usr/share/metainfo/"
  cp "$ROOT/linux/data/in.roundrobin.bridgey.policy" "$root/usr/share/polkit-1/actions/"
  cp "$ROOT/linux/data/icons/hicolor/scalable/apps/in.roundrobin.bridgey.svg" "$root/usr/share/icons/hicolor/scalable/apps/"
  cat > "$root/usr/share/applications/in.roundrobin.bridgey.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Bridgey by Round Robin
Comment=Clipboard, files and notifications between your devices
Comment[ru]=Буфер обмена, файлы и уведомления между вашими устройствами
Exec=/usr/bin/bridgey-linux %U
Icon=in.roundrobin.bridgey
Terminal=false
Categories=Network;Utility;
MimeType=x-scheme-handler/tel;
StartupWMClass=in.roundrobin.bridgey
X-GNOME-UsesNotifications=true
EOF
  find "$root" -type d -exec chmod 755 {} +
  find "$root/usr/share" -type f -exec chmod 644 {} +
}

# .deb
DEB="$WORK/deb"
stage "$DEB" deb
mkdir -p "$DEB/DEBIAN"
cat > "$DEB/DEBIAN/control" <<EOF
Package: $NAME
Version: $PKG_VERSION
Architecture: $DEB_ARCH
Maintainer: Round Robin <info@roundrobin.in>
Installed-Size: $(du -sk "$DEB/usr" | cut -f1)
Depends: libc6 (>= 2.39), libgtk-4-1 (>= 4.14), libadwaita-1-0 (>= 1.5), libgstreamer1.0-0 (>= 1.20), libgstreamer-plugins-base1.0-0 (>= 1.20)
Recommends: polkitd | policykit-1, wl-clipboard, xclip, gstreamer1.0-plugins-base, gstreamer1.0-plugins-bad, gstreamer1.0-libav
Section: net
Priority: optional
Homepage: https://github.com/round-robin-solutions/bridgey
Description: $SUMMARY
 Bridgey by Round Robin links this computer with your phones, other computers
 and servers: a shared clipboard, files both ways and phone notifications.
EOF
dpkg-deb --root-owner-group -Zxz --build "$DEB" "$OUT.deb" >/dev/null

# .rpm (rpmbuild finds the library dependencies itself, glibc 2.39 included, under each distribution's names)
RPM="$WORK/rpm"
stage "$RPM/root" rpm
mkdir -p "$RPM/SPECS" "$RPM/RPMS"
cat > "$RPM/SPECS/$NAME.spec" <<EOF
Name: $NAME
Version: $PKG_VERSION
Release: 1
Summary: $SUMMARY
License: MIT
URL: https://github.com/round-robin-solutions/bridgey
Recommends: polkit, wl-clipboard, xclip
Recommends: gstreamer1-plugins-base, gstreamer1-plugins-bad-free, gstreamer1-plugin-openh264, openh264
%global __os_install_post %{nil}
%global _build_id_links none

%description
Bridgey by Round Robin links this computer with your phones, other computers and servers: a shared clipboard, files
both ways and phone notifications.

%install
cp -a $RPM/root/. %{buildroot}/

%files
/usr/bin/bridgey-linux
/usr/share/bridgey
/usr/share/applications/in.roundrobin.bridgey.desktop
/usr/share/metainfo/in.roundrobin.bridgey.metainfo.xml
/usr/share/polkit-1/actions/in.roundrobin.bridgey.policy
/usr/share/icons/hicolor/scalable/apps/in.roundrobin.bridgey.svg
%doc /usr/share/doc/$NAME
EOF
rpmbuild --quiet -bb --target "$ARCH" --define "_topdir $RPM" --define "_rpmdir $RPM/RPMS" "$RPM/SPECS/$NAME.spec"
cp "$(find "$RPM/RPMS" -name '*.rpm' | head -n 1)" "$OUT.rpm"

echo "packages: $OUT.deb ($(du -h "$OUT.deb" | cut -f1)), $OUT.rpm ($(du -h "$OUT.rpm" | cut -f1))"
