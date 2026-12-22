#!/bin/sh
# Builds ChatCtrl's call engine for the phone (aarch64 Alpine/postmarketOS, musl):
#   WebKitGTK 2.55.2 with its libwebrtc backend, the first WebKitGTK whose WebRTC can encrypt and
#   decrypt a call's frames (RTCRtpScriptTransform), which every call in an encrypted chat needs.
#   Alpine's own WebKitGTK is built without WebRTC, so ChatCtrl ships this one in
#   /opt/chatctrl/webkit; nothing replaces system files.
# Source: the release tarball (checked against its SHA-256) plus Source/ThirdParty/libwebrtc from
# the same tag of WebKit's git tree (the tarball leaves it out), checked against its git tree id.
# Two changes to that source, both in this file: one include line that musl can't take, and
# nothing else.
#
# Runs two ways:
#   natively on aarch64 Alpine (what .github/workflows/engine.yml does), or
#   on a PC, cross-compiling with clang and an Alpine sysroot made with
#     EXTRA_PKGS="webkit2gtk-6.0-dev gst-plugins-bad-dev libevent-dev alsa-lib-dev opus-dev" \
#     scripts/make-sysroot.sh ~/.cache/chatctrl-linux/sysroot-webkit
#   (needs clang, lld, llvm, cmake, ninja, ruby, python3, perl, gperf, unifdef, zstd, git).
# Output: $OUT/chatctrl-webkit-aarch64.tar.zst and .sha256 (default OUT: target/).
# Env: WORK (build folder, default ~/.cache/chatctrl-linux/engine), JOBS (default: all cores),
#      BUILD_MINUTES (stop compiling after that long and exit 75; run again to go on).
set -eu
cd "$(dirname "$0")/.."
VER=2.55.2
TARBALL_SHA256=4542a6e722307134628e8e71d8c69854902c0755cf2d33b4377abd7072155d48
WEBKIT_COMMIT=e51ddd4269ec63435acf06822a1c6d1de97cac16      # tag webkitgtk-2.55.2
LIBWEBRTC_TREE=d2d7e461d23721c77a482abc6cdd95f85bc2b6fb     # git tree of Source/ThirdParty/libwebrtc there
PREFIX=/opt/chatctrl/webkit
OUT="${OUT:-$PWD/target}"
WORK="${WORK:-$HOME/.cache/chatctrl-linux/engine}"
JOBS="${JOBS:-$(nproc)}"
mkdir -p "$WORK" "$OUT"
S="$WORK/webkitgtk-$VER"; B="$WORK/build"

# 1. The source.
if [ ! -f "$S/.complete" ]; then
  cd "$WORK"
  [ -f "webkitgtk-$VER.tar.xz" ] || curl -fL --retry 3 -o "webkitgtk-$VER.tar.xz" "https://webkitgtk.org/releases/webkitgtk-$VER.tar.xz"
  echo "$TARBALL_SHA256  webkitgtk-$VER.tar.xz" | sha256sum -c -
  rm -rf "$S" && tar xf "webkitgtk-$VER.tar.xz"
  if [ ! -d git/.git ]; then
    rm -rf git && git init -q git
    git -C git remote add origin https://github.com/WebKit/WebKit.git
  fi
  git -C git config core.sparseCheckout true
  mkdir -p git/.git/info && printf '/Source/ThirdParty/libwebrtc/\n' > git/.git/info/sparse-checkout
  git -C git fetch -q --depth 1 --filter=blob:none origin "$WEBKIT_COMMIT"
  git -C git checkout -q FETCH_HEAD
  [ "$(git -C git rev-parse HEAD)" = "$WEBKIT_COMMIT" ]
  [ "$(git -C git rev-parse 'HEAD:Source/ThirdParty/libwebrtc')" = "$LIBWEBRTC_TREE" ]
  [ -z "$(git -C git status --porcelain)" ]
  cp -a git/Source/ThirdParty/libwebrtc "$S/Source/ThirdParty/"
  # musl: <linux/prctl.h> and <sys/prctl.h> both define struct prctl_mm_map.
  f="$S/Source/ThirdParty/libwebrtc/Source/webrtc/rtc_base/platform_thread_types.cc"
  grep -q '^#include <linux/prctl.h>$' "$f"
  sed -i '/^#include <linux\/prctl.h>$/d' "$f"
  touch "$S/.complete"
  cd - >/dev/null
fi

# 2. Configure: native on aarch64 Alpine, otherwise cross with a sysroot.
if [ ! -f "$B/build.ninja" ]; then
  if [ "$(uname -m)" = aarch64 ] && [ -f /etc/alpine-release ]; then
    TOOLCHAIN=""
    export CC=clang CXX=clang++ AR=llvm-ar NM=llvm-nm RANLIB=llvm-ranlib LDFLAGS="-fuse-ld=lld"
  else
    SR="${WEBKIT_SYSROOT:-$HOME/.cache/chatctrl-linux/sysroot-webkit}"
    [ -d "$SR/usr/include/gtk-4.0" ] || { echo "no sysroot at $SR: see the top of this file" >&2; exit 1; }
    H="$WORK/hostbin"; mkdir -p "$H"
    # GLib's Python code generators from the sysroot, runnable here.
    for t in gdbus-codegen glib-mkenums glib-genmarshal; do
      sed "1s|.*|#!/usr/bin/python3|; s|path = os.path.join('/usr/share', 'glib-2.0')|path = '$SR/usr/share/glib-2.0'|" "$SR/usr/bin/$t" > "$H/$t"; chmod +x "$H/$t"
    done
    cat > "$WORK/toolchain.cmake" <<T
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR aarch64)
set(CMAKE_SYSROOT $SR)
set(CMAKE_C_COMPILER clang)
set(CMAKE_CXX_COMPILER clang++)
set(CMAKE_ASM_COMPILER clang)
set(CMAKE_C_COMPILER_TARGET aarch64-alpine-linux-musl)
set(CMAKE_CXX_COMPILER_TARGET aarch64-alpine-linux-musl)
set(CMAKE_ASM_COMPILER_TARGET aarch64-alpine-linux-musl)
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
    TOOLCHAIN="-DCMAKE_TOOLCHAIN_FILE=$WORK/toolchain.cmake"
    export PATH="$H:$PATH" PKG_CONFIG_SYSROOT_DIR="$SR" PKG_CONFIG_LIBDIR="$SR/usr/lib/pkgconfig:$SR/usr/share/pkgconfig"
  fi
  # Small, and only what a call page needs: no spell checking, speech, gamepads, location,
  # X11, sandbox helper programs, documentation or introspection.
  CFLAGS="-Os -U_FORTIFY_SOURCE" CXXFLAGS="-Os -U_FORTIFY_SOURCE" \
  cmake -S "$S" -B "$B" -G Ninja $TOOLCHAIN \
    -DPORT=GTK -DUSE_GTK4=ON -DCMAKE_BUILD_TYPE=MinSizeRel -DCMAKE_INSTALL_PREFIX=$PREFIX -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_INSTALL_RPATH=$PREFIX/lib -DENABLE_WEB_RTC=ON -DENABLE_MEDIA_STREAM=ON \
    -DENABLE_SPEECH_SYNTHESIS=OFF -DENABLE_SPELLCHECK=OFF -DENABLE_GAMEPAD=OFF -DENABLE_GEOLOCATION=OFF \
    -DENABLE_X11_TARGET=OFF -DENABLE_WAYLAND_TARGET=ON -DENABLE_MINIBROWSER=OFF -DENABLE_DOCUMENTATION=OFF \
    -DENABLE_INTROSPECTION=OFF -DENABLE_JOURNALD_LOG=OFF -DUSE_LIBBACKTRACE=OFF -DUSE_SYSPROF_CAPTURE=OFF \
    -DUSE_LIBSECRET=OFF -DUSE_LIBHYPHEN=OFF -DUSE_JPEGXL=OFF -DUSE_AVIF=OFF -DENABLE_WEBDRIVER=OFF \
    -DENABLE_API_TESTS=OFF -DENABLE_BUBBLEWRAP_SANDBOX=OFF
  grep -q 'ThirdParty/libwebrtc' "$B/build.ninja" || { echo "configured without libwebrtc" >&2; exit 1; }
else
  [ -d "$WORK/hostbin" ] && export PATH="$WORK/hostbin:$PATH"
fi

# 3. Compile (hours on few cores; BUILD_MINUTES lets a time-limited runner stop and go on later).
NINJA=ninja; command -v ninja >/dev/null 2>&1 || NINJA=samu
if [ -n "${BUILD_MINUTES:-}" ]; then
  rc=0; timeout -s INT "$((BUILD_MINUTES * 60))" nice "$NINJA" -C "$B" -j "$JOBS" || rc=$?
  if [ "$rc" = 124 ] || [ "$rc" = 143 ] || [ "$rc" = 130 ]; then echo "build-engine: time is up, not finished yet"; exit 75; fi
  [ "$rc" = 0 ] || exit "$rc"
else
  nice "$NINJA" -C "$B" -j "$JOBS"
fi
rm -rf "$WORK/stage"; DESTDIR="$WORK/stage" "$NINJA" -C "$B" install >/dev/null

# 4. The runtime: the two libraries, the three helper programs, the injected bundle; stripped.
P="$WORK/pack/webkit"; rm -rf "$WORK/pack"; mkdir -p "$P/lib" "$P/libexec"
ST="$WORK/stage$PREFIX"
cp -a "$ST/lib/"libwebkitgtk-6.0.so* "$ST/lib/"libjavascriptcoregtk-6.0.so* "$ST/lib/webkitgtk-6.0" "$P/lib/"
cp -a "$ST/libexec/webkitgtk-6.0" "$P/libexec/"; rm -f "$P/libexec/webkitgtk-6.0/jsc"
[ -d "$ST/share" ] && cp -a "$ST/share" "$P/"
find "$P" -type f \( -name '*.so*' -o -path '*libexec*' \) -exec llvm-strip --strip-unneeded {} \;
# Headers and .pc files, for building ChatCtrl against it on a PC (not part of the package).
if [ -n "${CHATCTRL_SYSROOT:-}" ] && [ "$CHATCTRL_SYSROOT" != / ]; then
  mkdir -p "$CHATCTRL_SYSROOT/opt/chatctrl"; rm -rf "$CHATCTRL_SYSROOT$PREFIX"; cp -a "$ST" "$CHATCTRL_SYSROOT/opt/chatctrl/"
fi
# The same bytes for the same input: sorted names, no owners, one fixed time.
tar -C "$WORK/pack" --sort=name --owner=0 --group=0 --numeric-owner --mtime='2026-12-18 00:00:00Z' -cf - webkit | zstd -19 -T0 -q -f -o "$OUT/chatctrl-webkit-aarch64.tar.zst"
(cd "$OUT" && sha256sum chatctrl-webkit-aarch64.tar.zst > chatctrl-webkit-aarch64.tar.zst.sha256)
echo "built: $OUT/chatctrl-webkit-aarch64.tar.zst ($(du -sm "$P" | cut -f1) MB installed, WebKitGTK $VER with libwebrtc)"
