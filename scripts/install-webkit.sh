#!/bin/sh
# Installs ChatCtrl's call engine (scripts/build-webkit.sh) on the phone in /opt/chatctrl/webkit.
#   PHONE=user@172.16.42.1 scripts/install-webkit.sh   (asks for the phone's sudo password)
set -eu
cd "$(dirname "$0")/.."
PHONE="${PHONE:-user@172.16.42.1}"
SSH_OPTS="${SSH_OPTS:-}"
T=target/chatctrl-webkit-aarch64.tar.zst
[ -f "$T" ] || sh scripts/build-webkit.sh
scp $SSH_OPTS "$T" "$PHONE:/tmp/chatctrl-webkit.tar.zst"
ssh $SSH_OPTS -t "$PHONE" 'sudo sh -c "mkdir -p /opt/chatctrl && rm -rf /opt/chatctrl/webkit && zstd -dc /tmp/chatctrl-webkit.tar.zst | tar -xf - -C /opt/chatctrl"; rm -f /tmp/chatctrl-webkit.tar.zst'
echo "installed: /opt/chatctrl/webkit"
