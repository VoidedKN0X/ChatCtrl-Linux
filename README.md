# ChatCtrl for Linux phones

A native GTK4/libadwaita version of [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl),
the Matrix chat app, for Linux phones (postmarketOS/Alpine, Phosh). It's built on the same
**Matrix Rust SDK** as the Android app, used directly from Rust (`matrix-sdk`, `matrix-sdk-ui`),
so encryption, verification and sliding sync behave the same. No Android runtime, no emulation.

## Install on your phone (postmarketOS / Alpine, aarch64)

Download `ChatCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/ChatCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita libshumate gnome-keyring gst-plugins-good gst-plugins-bad zstd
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
CHATCTRL_TEST=1 XDG_DATA_HOME=/tmp/t XDG_CONFIG_HOME=/tmp/t XDG_CACHE_HOME=/tmp/t chatctrl   # a separate test instance
```

A test instance has its own app ID and keyring items and never touches your account;
`CHATCTRL_TAB=explore`, `CHATCTRL_PAGE=settings|you|security|devices|link|new-chat|bubbles|room:<id>` and
`CHATCTRL_ROOM_OPEN=details|people|search|gallery|stickers|poll|location|actions` open screens
directly for checking. `CHATCTRL_TEST_FRAMES=12` scrolls the chat list for 4 s after 12 s and
prints the frame times (`CTRL_BLUR=0` turns the tab bar's blur off, `CTRL_BLUR_RADIUS=20` sets its radius).

```sh
```

Needs Rust (rustup, target `aarch64-unknown-linux-musl`), clang and lld on this computer.
Calls run inside ChatCtrl's window in its own WebKitGTK 2.54 with WebRTC, built by
`scripts/build-webkit.sh` (Alpine's WebKitGTK has no WebRTC, and its GStreamer lacks
`webrtcbin`, so ChatCtrl ships those with libnice 0.1.24 in `/opt/chatctrl/webkit`, apart
from the system's). Check it with `CHATCTRL_WEBRTC_SELFTEST=1 chatctrl` (two connections
talk to each other: ICE, DTLS, SRTP, a data channel and the microphone) and
`CHATCTRL_WEBRTC_SELFTEST=page chatctrl` (loads the bundled Element Call).
The phone build links dynamically against the phone's musl, GTK 4, libadwaita and friends.

## Features

Everything ChatCtrl for Android does, on a Linux phone:

**Any server**: matrix.org, other public servers or your own address (Simplified Sliding Sync
needed), with your recent servers offered again and a warning for plain http. **Sign in** with
OAuth (including creating an account), username and password, single sign-on, or a **QR code**
from a device that's already signed in (read with the camera, or from a picture of the code).

**Encryption**: end-to-end encryption by default, verifying this device (another device or the
recovery key) and other people (emoji), incoming verification requests, key storage with a
recovery key (set up, change, turn off, enter), identity reset, the session ID and key, and
**Verified devices only** (keys only to devices their owner verified).

**Messages**: formatted text with safe links (a link that shows another address asks first),
replies (also by swiping right), threads, reactions (double-tap, quick reactions, any emoji),
edits and captions, @mentions, polls (create, vote, end; results while voting or at the end),
voice messages (recorded and played with GStreamer, with a waveform), pictures, videos, files,
locations and live locations on an OpenStreetMap map (sent as a pin you drop; ChatCtrl never
reads where your phone is), stickers from your own pack and room packs (FluffyChat, Cinny and
Nheko packs; add a picture or a received sticker), GIFs, forwarding, pinning, copy link, view
source, report, remove, save to Downloads and open with another app.

**Sending**: up to 20 pictures, videos or files at once, checked in a strip with thumbnails,
names and sizes, a caption, too-big files flagged before sending, each with its own upload
progress; pictures lose their GPS position, capture time and camera serial first. Failed
messages show why, with Retry, Retry all, Copy the reason and Cancel. Drafts for every chat and
thread, link previews (fetched by your homeserver; off in encrypted chats unless you choose),
typing notices, read receipts ("Seen by") and private read receipts.

**Chats**: the live chat list with All, Unread, People, Rooms, Favourites and Invites, search,
spaces (show one space's chats, look inside a space and join its rooms), drafts, unread, muted,
favourite, not-sent and call-in-progress marks, accept or decline invites, mark read or unread,
favourite, low priority and leave; chat bubbles in six styles; search inside a chat (also
encrypted ones), the media and files of a chat, jump to a reply or pinned message, Matrix links
(matrix.to and matrix:) opened inside the app, and room upgrades.

**Rooms and people**: new direct chats, create rooms (public with an address, or private and
encrypted), join by address, explore public rooms on any server, room info (notifications per
chat, name, topic, picture, encryption, who can join and read history, address, link, leave),
members with search, invites and moderation (remove, ban, unban), and profiles (message,
verify, ignore, share).

**Account**: display name and picture, security and recovery, the device list (rename, sign out
with your password or on your account page, sign out old devices in one go), **Link new
device** (show or read a QR code), your server's account page, sign out.

**Notifications**: with the window closed too (ChatCtrl keeps running and starts at login),
decrypted by ChatCtrl itself, one per chat, with Mark as read and Reply, message content hidden
while the app lock is on until you choose, default modes for group and direct chats, mentions
and invites, and **instant push through ntfy** (your ntfy server's own Matrix gateway; the
homeserver connection rests while the window is closed). Calls ring with Answer and Decline.

**Calls**: voice and video calls with the bundled Element Call (the same build as Element X),
inside ChatCtrl's window, with Call in progress and Join, and a check of what your server offers.

**Privacy and the rest**: app lock with its own PIN (600,000 rounds of PBKDF2, refused easy PINs,
wrong-PIN waits that survive restarts) and fingerprint unlock through fprintd, lock again after
1, 5, 15 minutes, an hour or only at restart; with notifications off the saved sign-in is
encrypted with the PIN while locked and the client is shut down; decrypted attachments are
deleted when ChatCtrl locks. Back up and restore settings to a file (the Android format).
The Ctrl Tonal look of ChatCtrl 2.12 for Android: every screen built from tones of one colour,
worked out from the phone's accent colour ("Colour from wallpaper", on by default) or ChatCtrl's
violet, with solid rounded cards, the unread ring on the chat list, the floating pill tab bar that
blurs the list scrolling under it, and
"Reduce transparency"; themes System, Light, Dark and Black, the system fonts, the /shrug and
/tableflip easter egg (with confetti), a second pane for chats on tablets, and English, Dutch,
French and German.

Not possible on Phosh: hiding ChatCtrl in screenshots and in the app switcher (Phosh has no such
feature for apps), the Android battery-optimisation and vendor warnings (Linux has no per-app
battery limits), typing a reply inside the notification (Phosh notifications have no text field,
so Reply opens the chat), and the full-screen ringing over the lock screen (an incoming call is
an urgent notification with Answer and Decline and the phone's ringtone through feedbackd).
The colours follow Phosh's accent colour, as Phosh has no wallpaper colours. Reading a QR code with the camera needs a camera GStreamer can open; otherwise open a picture or
screenshot of the code.

License: GPL-3.0-only, like ChatCtrl.
