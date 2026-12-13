#!/bin/sh
# Builds the phone release tarball: ChatCtrl-Linux-<version>-aarch64-alpine.tar.gz
# (chatctrl, chatctrl-call, Element Call, icon, desktop entry, install.sh).
set -eu
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sh scripts/build-phone.sh --release --features maps,calls
sh scripts/build-call-helper.sh
R=target/release-pkg/ChatCtrl-Linux-$V-aarch64-alpine
rm -rf "$R"; mkdir -p "$R"
cp target/aarch64-unknown-linux-musl/release/chatctrl target/aarch64-unknown-linux-musl/release/chatctrl-call "$R/"
cp -R data/element-call data/licenses data/com.vknxworks.ChatCtrl.desktop data/icons/com.vknxworks.ChatCtrl.png LICENSE "$R/"
cat > "$R/install.sh" <<'INST'
#!/bin/sh
# Installs ChatCtrl for the current user (no root). Run on the phone:  sh install.sh
# Needs: gtk4.0 libadwaita gnome-keyring, and qt6-qtwebengine for calls
#   sudo apk add gtk4.0 libadwaita qt6-qtwebengine
set -eu
cd "$(dirname "$0")"
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps ~/.local/share/chatctrl
install -m 755 chatctrl chatctrl-call ~/.local/bin/
sed "s#^Exec=chatctrl#Exec=$HOME/.local/bin/chatctrl#" com.vknxworks.ChatCtrl.desktop > ~/.local/share/applications/com.vknxworks.ChatCtrl.desktop
install -m 644 com.vknxworks.ChatCtrl.png ~/.local/share/icons/hicolor/256x256/apps/
rm -rf ~/.local/share/chatctrl/element-call && cp -R element-call ~/.local/share/chatctrl/element-call
pkill -x chatctrl 2>/dev/null || true
echo "ChatCtrl installed. Open it from the app grid."
INST
chmod +x "$R/install.sh"
tar -czf "$R.tar.gz" -C target/release-pkg "$(basename "$R")"
sha256sum "$R.tar.gz" | sed 's# .*/#  #' > "$R.tar.gz.sha256"
echo "$R.tar.gz"
