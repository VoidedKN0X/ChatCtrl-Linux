#!/bin/sh
# Builds ChatCtrl's private call engine for the phone, here on the PC:
#   WebKitGTK 2.54.4 with WebRTC (GStreamer backend), libnice 0.1.24 with its GStreamer
#   elements, and GStreamer's webrtcbin (Alpine's gst-plugins-bad lacks it: its libnice is
#   too old). Everything goes to /opt/chatctrl/webkit on the phone; nothing replaces
#   system files. Output: target/chatctrl-webkit-aarch64.tar.zst (install-webkit.sh).
# Needs: clang, lld, llvm, cmake, ninja, ruby (+ruby-erb, ruby-getoptlong), python3, gperf,
# unifdef, zstd, and a sysroot made with
#   EXTRA_PKGS="webkit2gtk-6.0-dev gst-plugins-bad-dev libnice-dev openssl-dev libusrsctp-dev" \
#   CHATCTRL_SYSROOT=~/.cache/chatctrl-linux/sysroot-webkit scripts/make-sysroot.sh
set -eu
cd "$(dirname "$0")/.."
OUT="$PWD/target"
C="$HOME/.cache/chatctrl-linux"
SR="${WEBKIT_SYSROOT:-$C/sysroot-webkit}"
W="$C/webkit"; G="$C/gst"; H="$C/hostbin"; V="$C/venv"
PREFIX=/opt/chatctrl/webkit
mkdir -p "$W" "$G" "$H" "$OUT"

# GLib's Python code generators from the sysroot, runnable here.
for t in gdbus-codegen glib-mkenums glib-genmarshal; do
  sed "1s|.*|#!/usr/bin/python3|; s|path = os.path.join('/usr/share', 'glib-2.0')|path = '$SR/usr/share/glib-2.0'|" "$SR/usr/bin/$t" > "$H/$t"; chmod +x "$H/$t"
done
[ -x "$V/bin/meson" ] || { python3 -m venv "$V" && "$V/bin/pip" -q install meson; }
export PATH="$V/bin:$H:$PATH" PKG_CONFIG_SYSROOT_DIR="$SR"

# 1. WebKitGTK
cd "$W"
[ -f webkitgtk-2.54.4.tar.xz ] || curl -fLO https://webkitgtk.org/releases/webkitgtk-2.54.4.tar.xz
[ -d webkitgtk-2.54.4 ] || tar xf webkitgtk-2.54.4.tar.xz
cat > toolchain.cmake <<T
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR aarch64)
set(CMAKE_SYSROOT $SR)
set(CMAKE_C_COMPILER clang)
set(CMAKE_CXX_COMPILER clang++)
set(CMAKE_C_COMPILER_TARGET aarch64-alpine-linux-musl)
set(CMAKE_CXX_COMPILER_TARGET aarch64-alpine-linux-musl)
set(CMAKE_AR llvm-ar)
set(CMAKE_RANLIB llvm-ranlib)
set(CMAKE_EXE_LINKER_FLAGS_INIT "-fuse-ld=lld")
set(CMAKE_SHARED_LINKER_FLAGS_INIT "-fuse-ld=lld")
set(CMAKE_FIND_ROOT_PATH $SR)
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
T
PKG_CONFIG_LIBDIR="$SR/usr/lib/pkgconfig:$SR/usr/share/pkgconfig" CFLAGS=-Os CXXFLAGS=-Os \
cmake -S webkitgtk-2.54.4 -B build -G Ninja -DCMAKE_TOOLCHAIN_FILE="$W/toolchain.cmake" \
  -DPORT=GTK -DUSE_GTK4=ON -DCMAKE_BUILD_TYPE=MinSizeRel -DCMAKE_INSTALL_PREFIX=$PREFIX -DCMAKE_INSTALL_LIBDIR=lib \
  -DCMAKE_INSTALL_RPATH=$PREFIX/lib -DENABLE_WEB_RTC=ON -DUSE_GSTREAMER_WEBRTC=ON -DUSE_LIBRICE=OFF -DENABLE_MEDIA_STREAM=ON \
  -DENABLE_SPEECH_SYNTHESIS=OFF -DENABLE_SPELLCHECK=OFF -DENABLE_GAMEPAD=OFF -DENABLE_GEOLOCATION=OFF \
  -DENABLE_X11_TARGET=OFF -DENABLE_WAYLAND_TARGET=ON -DENABLE_MINIBROWSER=OFF -DENABLE_DOCUMENTATION=OFF \
  -DENABLE_INTROSPECTION=OFF -DENABLE_JOURNALD_LOG=OFF -DUSE_LIBBACKTRACE=OFF -DUSE_SYSPROF_CAPTURE=OFF \
  -DUSE_LIBSECRET=OFF -DUSE_LIBHYPHEN=OFF -DUSE_JPEGXL=OFF -DUSE_AVIF=OFF -DENABLE_WEBDRIVER=OFF \
  -DENABLE_API_TESTS=OFF -DENABLE_BUBBLEWRAP_SANDBOX=OFF
nice ninja -C build
rm -rf "$W/stage"; DESTDIR="$W/stage" ninja -C build install
# Headers and .pc files for building ChatCtrl against it.
CSR="${CHATCTRL_SYSROOT:-$C/sysroot-aarch64}"; mkdir -p "$CSR/opt/chatctrl"; rm -rf "$CSR$PREFIX"; cp -a "$W/stage$PREFIX" "$CSR/opt/chatctrl/"

# 2. libnice 0.1.24 and 3. webrtcbin (meson cross file)
cat > "$G/cross.ini" <<T
[binaries]
c = ['clang', '--target=aarch64-alpine-linux-musl', '--sysroot=$SR', '-fuse-ld=lld']
cpp = ['clang++', '--target=aarch64-alpine-linux-musl', '--sysroot=$SR', '-fuse-ld=lld']
ar = 'llvm-ar'
strip = 'llvm-strip'
pkg-config = 'pkg-config'
[properties]
sys_root = '$SR'
pkg_config_libdir = '$SR$PREFIX/lib/pkgconfig:$SR/usr/lib/pkgconfig:$SR/usr/share/pkgconfig'
[host_machine]
system = 'linux'
cpu_family = 'aarch64'
cpu = 'aarch64'
endian = 'little'
[built-in options]
c_link_args = ['-Wl,-rpath,$PREFIX/lib']
T
cd "$G"
[ -d libnice ] || git clone -q --depth 1 --branch 0.1.24 https://gitlab.freedesktop.org/libnice/libnice.git
rm -rf nice-out nice-stage
(cd libnice && meson setup ../nice-out --cross-file ../cross.ini --prefix=$PREFIX --libdir=lib --buildtype=minsize \
  -Dgstreamer=enabled -Dgupnp=disabled -Dexamples=disabled -Dtests=disabled -Dintrospection=disabled -Dcrypto-library=openssl)
ninja -C nice-out; DESTDIR="$G/nice-stage" ninja -C nice-out install
mkdir -p "$SR/opt/chatctrl"; rm -rf "$SR$PREFIX"; cp -a "$G/nice-stage$PREFIX" "$SR/opt/chatctrl/"
[ -f gst-plugins-bad-1.28.9.tar.xz ] || curl -fLO https://gstreamer.freedesktop.org/src/gst-plugins-bad/gst-plugins-bad-1.28.9.tar.xz
echo "12e4be3c29c143b0f2f0dc36a0ea6bc0998ecdb8e801346bd452066e48dc1d9f11d4d1bd4c2cf52538c348d7c5ac1e676165fb7abb706ef319c92aebf78e78a5  gst-plugins-bad-1.28.9.tar.xz" | sha512sum -c
[ -d gst-plugins-bad-1.28.9 ] || tar xf gst-plugins-bad-1.28.9.tar.xz
rm -rf out bad-stage
(cd gst-plugins-bad-1.28.9 && meson setup ../out --cross-file ../cross.ini --prefix=$PREFIX --libdir=lib --buildtype=minsize \
  -Dauto_features=disabled -Dwebrtc=enabled -Dsctp=enabled -Ddtls=enabled -Dsrtp=enabled -Dintrospection=disabled \
  -Dtests=disabled -Dexamples=disabled -Dtools=disabled)
ninja -C out; DESTDIR="$G/bad-stage" ninja -C out install

# 4. The runtime: only what the phone lacks, stripped.
P="$C/pack/webkit"; rm -rf "$C/pack"; mkdir -p "$P/lib/gstreamer-1.0" "$P/libexec"
cp -a "$W/stage$PREFIX/lib/"libwebkitgtk-6.0.so* "$W/stage$PREFIX/lib/"libjavascriptcoregtk-6.0.so* "$P/lib/"
cp -a "$W/stage$PREFIX/libexec/webkitgtk-6.0" "$P/libexec/"; rm -f "$P/libexec/webkitgtk-6.0/jsc"
[ -d "$W/stage$PREFIX/share" ] && cp -a "$W/stage$PREFIX/share" "$P/"
cp -L "$G/nice-stage$PREFIX/lib/libnice.so.10" "$G/bad-stage$PREFIX/lib/libgstwebrtcnice-1.0.so.0" "$P/lib/"
cp "$G/nice-stage$PREFIX/lib/gstreamer-1.0/libgstnice.so" "$G/bad-stage$PREFIX/lib/gstreamer-1.0/libgstwebrtc.so" "$P/lib/gstreamer-1.0/"
find "$P" -type f \( -name '*.so*' -o -path '*libexec*' \) -exec llvm-strip --strip-unneeded {} \;
tar -C "$C/pack" -cf - webkit | zstd -19 -T0 -q -f -o "$OUT/chatctrl-webkit-aarch64.tar.zst"
echo "built: $OUT/chatctrl-webkit-aarch64.tar.zst"
