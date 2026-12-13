# ChatCtrl for Linux phones

A native GTK4/libadwaita version of [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl),
the Matrix chat app, for Linux phones (postmarketOS/Alpine, Phosh). It's built on the same
**Matrix Rust SDK** as the Android app, used directly from Rust (`matrix-sdk`, `matrix-sdk-ui`),
so encryption, verification and sliding sync behave the same. No Android runtime, no emulation.

## Install on your phone (postmarketOS / Alpine, aarch64)

Download `ChatCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/ChatCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-good gst-plugins-bad zstd
tar xzf ChatCtrl-Linux-*-aarch64-alpine.tar.gz && cd ChatCtrl-Linux-*-aarch64-alpine
sh install.sh        # asks for your password once, to put the call engine in /opt/chatctrl
```

ChatCtrl appears in the app grid. Closing its window keeps it running for notifications
(turn that off on the **You** page).

## Build here, install on the phone

```sh
scripts/make-sysroot.sh          # once: the phone's libraries (Alpine aarch64), no root needed
scripts/build-phone.sh --release --features maps,calls   # cross-build for the phone
scripts/build-webkit.sh          # once: the call engine (WebKitGTK with WebRTC), takes a while
PHONE=user@172.16.42.1 scripts/install-webkit.sh   # once: put it in /opt/chatctrl/webkit (sudo)
PHONE=user@172.16.42.1 scripts/install-phone.sh    # build + install into the phone's ~/.local
cargo run                        # run on this computer (x86_64) for testing
```

Needs Rust (rustup, target `aarch64-unknown-linux-musl`), clang and lld on this computer.
Calls run inside ChatCtrl's window in its own WebKitGTK 2.54 with WebRTC, built by
`scripts/build-webkit.sh` (Alpine's WebKitGTK has no WebRTC, and its GStreamer lacks
`webrtcbin`, so ChatCtrl ships those with libnice 0.1.24 in `/opt/chatctrl/webkit`, apart
from the system's). Check it with `CHATCTRL_WEBRTC_SELFTEST=1 chatctrl` (two connections
talk to each other: ICE, DTLS, SRTP, a data channel and the microphone) and
`CHATCTRL_WEBRTC_SELFTEST=page chatctrl` (loads the bundled Element Call).
The phone build links dynamically against the phone's musl, GTK 4, libadwaita and friends.

## Status (toward full parity with the Android app)

| Stage | Contents | State |
|---|---|---|
| 1 Foundation | Server picker, sign in (OAuth incl. create account, password, SSO), session in the keyring, verify (other device / recovery key), Chats list (live, paged), chat view (text, replies, reactions, delete, read marker, date dividers), Explore public rooms, You page, sign out | **done** |
| 2 Messaging | Edits, threads, read receipts, typing, failed-message reasons and retry, drafts, link previews, bubble styles, search in chats | to do |
| 3 Media | Images/videos/files/voice (GStreamer), send up to 20 at once, media gallery, stickers and GIFs | to do |
| 4 Rooms | New chat/room, members and moderation, spaces, room details | to do |
| 5 Account & security | QR sign-in and Link new device, device list, verified-devices-only, recovery setup, settings backup, app lock | to do |
| 6 Notifications & more | Notifications with the window closed (background service, starts at login, decrypted text, per-chat), polls, locations and live location (libshumate) | notifications **done**; rest to do |
| 7 Calls | Voice/video calls with the bundled Element Call (same build as the Android app) inside ChatCtrl's window (its own WebKitGTK with WebRTC); incoming calls ring (feedbackd) with Answer/Decline | **done**; engine and Element Call checked on the phone, a real call untested |
| 8 Polish | English, Dutch, French and German; settings; tablets | to do |

License: GPL-3.0-only, like ChatCtrl.
