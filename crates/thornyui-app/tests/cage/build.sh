#!/bin/sh
# Builds the cage that thornyui-app's cage test uses for layer surfaces, window icons, virtual
# touch and pen input, and interactive resizing.
#
# Stock cage 0.3.1 has no wlr-layer-shell, xdg-toplevel-icon, tablet-v2 or cursor-shape-v1.
# thornyui-cage.patch adds them with a virtual touchscreen and pen, forwards title changes to the
# foreign toplevel protocol, resizes windows that have a parent from their right and bottom
# edges, and reports layer geometry, icons, titles, resize commits and stylus cursors on stderr
# for the test. The result lands in target/thornyui-cage/cage, where the test finds it.
#
# Needs meson, ninja, a C compiler, wayland-scanner and the development files of wlroots 0.20,
# wayland-server, wayland-protocols, xkbcommon, pixman and libdrm. Without the wlroots and libdrm
# development packages, on Fedora the script downloads them into the build directory, which needs
# no root.
set -eu

version=0.3.1
sha256=edafc173b6f56a3e1564933e272a54aaa9fe158d330e6a415d57b44ab880fe2b
url="https://github.com/cage-kiosk/cage/releases/download/v$version/cage-$version.tar.gz"

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
work="$root/target/thornyui-cage"
mkdir -p "$work"
cd "$work"

if [ ! -f "cage-$version.tar.gz" ]; then
	curl -fsSL -o "cage-$version.tar.gz.part" "$url"
	mv "cage-$version.tar.gz.part" "cage-$version.tar.gz"
fi
echo "$sha256  cage-$version.tar.gz" | sha256sum -c --quiet -

rm -rf "cage-$version"
tar xzf "cage-$version.tar.gz"
patch -s -d "cage-$version" -p1 < "$here/thornyui-cage.patch"

if ! pkg-config --exists wlroots-0.20 libdrm 2>/dev/null; then
	if ! command -v dnf >/dev/null || ! command -v rpm2cpio >/dev/null; then
		echo "wlroots 0.20 and libdrm development files are missing" >&2
		exit 1
	fi
	echo "downloading the wlroots and libdrm development files into $work/sysroot"
	rm -rf sysroot rpms
	mkdir -p sysroot rpms
	(cd rpms && dnf download --arch "$(uname -m)" wlroots-devel libdrm-devel >/dev/null)
	for rpm in rpms/*.rpm; do
		(cd sysroot && rpm2cpio "../$rpm" | cpio -idm --quiet)
	done
	pc="$work/sysroot/usr/lib64/pkgconfig"
	libdir=$(pkg-config --variable=libdir wayland-server)
	cat > "$pc/wlroots-0.20.pc" <<EOF
prefix=$work/sysroot/usr
includedir=\${prefix}/include
have_xwayland=false
Name: wlroots-0.20
Description: Wayland compositor library
Version: 0.20
Requires: wayland-server, xkbcommon, pixman-1, libdrm
Libs: -L$libdir -l:libwlroots-0.20.so
Cflags: -I\${includedir}/wlroots-0.20
EOF
	sed -i "s|^prefix=.*|prefix=$work/sysroot/usr|" "$pc/libdrm.pc"
	PKG_CONFIG_PATH="$pc${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
	export PKG_CONFIG_PATH
fi

meson setup "cage-$version/build" "cage-$version" -Dman-pages=disabled >/dev/null
ninja -C "cage-$version/build" >/dev/null
cp "cage-$version/build/cage" "$work/cage"
echo "built $work/cage"
