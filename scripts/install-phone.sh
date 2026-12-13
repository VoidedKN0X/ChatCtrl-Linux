#!/bin/sh
# Build ChatCtrl for the phone here, then install it into the phone user's ~/.local
# (no root needed): binary, app-grid entry and icon.
#   PHONE=user@172.16.42.1 scripts/install-phone.sh
set -eu
cd "$(dirname "$0")/.."
PHONE="${PHONE:-user@172.16.42.1}"
SSH_OPTS="${SSH_OPTS:-}"
sh scripts/build-phone.sh --release --features maps,calls
sh scripts/build-call-helper.sh
BIN=target/aarch64-unknown-linux-musl/release/chatctrl
tar -cf - -C target/aarch64-unknown-linux-musl/release chatctrl chatctrl-call -C "$PWD/data" com.vknxworks.ChatCtrl.desktop element-call -C "$PWD/data/icons" com.vknxworks.ChatCtrl.png |
ssh $SSH_OPTS "$PHONE" 'set -e
  d=$(mktemp -d); tar -xf - -C "$d"
  mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
  install -m 755 "$d/chatctrl" ~/.local/bin/chatctrl
  install -m 755 "$d/chatctrl-call" ~/.local/bin/chatctrl-call
  sed "s#^Exec=chatctrl#Exec=$HOME/.local/bin/chatctrl#" "$d/com.vknxworks.ChatCtrl.desktop" > ~/.local/share/applications/com.vknxworks.ChatCtrl.desktop
  install -m 644 "$d/com.vknxworks.ChatCtrl.png" ~/.local/share/icons/hicolor/256x256/apps/
  # The bundled Element Call (the call screen), the same build the Android app ships.
  rm -rf ~/.local/share/chatctrl/element-call; mkdir -p ~/.local/share/chatctrl
  cp -R "$d/element-call" ~/.local/share/chatctrl/element-call
  # A running background instance keeps the old binary: restart it.
  pkill -x chatctrl 2>/dev/null || true
  rm -rf "$d"
  gtk4-update-icon-cache -q -t -f ~/.local/share/icons/hicolor 2>/dev/null || true
  update-desktop-database -q ~/.local/share/applications 2>/dev/null || true
  echo "installed: ~/.local/bin/chatctrl"'
