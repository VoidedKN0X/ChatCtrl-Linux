#!/bin/sh
# Cross-builds chatctrl-call (the QtWebEngine call screen) for the phone.
set -eu
cd "$(dirname "$0")/.."
SR="${CHATCTRL_SYSROOT:-$HOME/.cache/chatctrl-linux/sysroot-aarch64}"
OUT=target/aarch64-unknown-linux-musl/release
mkdir -p "$OUT"
FLAGS=$(PKG_CONFIG_SYSROOT_DIR="$SR" PKG_CONFIG_LIBDIR="$SR/usr/lib/pkgconfig" pkg-config --cflags --libs Qt6WebEngineWidgets Qt6WebEngineCore Qt6Widgets Qt6Gui Qt6Core)
clang++ --target=aarch64-alpine-linux-musl --sysroot="$SR" -fuse-ld=lld -std=c++20 -O2 -fPIC -s \
    call-helper/main.cpp -o "$OUT/chatctrl-call" $FLAGS
echo "built $OUT/chatctrl-call"
