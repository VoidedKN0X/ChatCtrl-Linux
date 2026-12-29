# ChatCtrl for Linux phones

[![Tests](https://github.com/VoidedKN0X/ChatCtrl-Linux/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/VoidedKN0X/ChatCtrl-Linux/actions/workflows/ci.yml) [![Latest release](https://img.shields.io/github/v/release/VoidedKN0X/ChatCtrl-Linux?label=release)](https://github.com/VoidedKN0X/ChatCtrl-Linux/releases/latest) [![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

A native GTK4/libadwaita version of [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl),
the Matrix chat app, for Linux phones (postmarketOS/Alpine, Phosh). It's built on the same
**Matrix Rust SDK** as the Android app, used directly from Rust (`matrix-sdk`, `matrix-sdk-ui`),
so encryption, verification and sliding sync behave the same. No Android runtime, no emulation.

## Screenshots

<p>
  <img src="data/screenshots/1-chats.png" width="200" alt="Your chats with the unread count">
  <img src="data/screenshots/2-group-chat.png" width="200" alt="A group chat">
  <img src="data/screenshots/3-direct-chat.png" width="200" alt="A direct chat">
</p>

## Features

Everything ChatCtrl for Android does, on a Linux phone:

**Any server**: matrix.org, other public servers or your own address (Simplified Sliding Sync
needed), with your recent servers offered again; plain http only to a server on your own
network (with a warning), never to one on the internet. **Sign in** with
OAuth (including creating an account), username and password, single sign-on, or a **QR code**
from a device that's already signed in (read with the camera, from a photo you take with CameraCtrl
when it's installed, or from a picture of the code).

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
spaces (show one space's chats, look inside a space and join its rooms, make a space, and manage
one: name, topic, picture, invites, the chats in it, leaving), drafts, unread, muted,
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

**Notifications**: with the window closed too (ChatCtrl keeps running and starts at login), decrypted by
ChatCtrl itself, one per chat, with Mark as read and Reply, message content hidden while the app lock is
on until you choose, default modes for group and direct chats, mentions and invites, and **instant push
through ntfy** (your ntfy server's own Matrix gateway; the homeserver connection rests while the window
is closed). With [NtfyCtrl](https://github.com/VoidedKN0X/NtfyCtrl-Linux) installed and switched on,
NtfyCtrl holds the connection to your ntfy server and hands ChatCtrl each push.

**Calls**: voice and video calls in direct chats and rooms with the bundled Element Call (the
same build as Element X and ChatCtrl for Android), which carries the sound and the picture and
draws the people. Everything around it is ChatCtrl's own: an incoming call rings on a ringing
screen with Decline and Answer (voice or video), next to the notification and the phone's ringtone
and vibration, until you answer or decline here or on another device, the caller gives up, or
after its time (at most 90 seconds, then a **Missed call** notification); the call screen has its
own header (who, how long, Calling… or Reconnecting…, whether the call is encrypted) and buttons
(microphone, camera, audio output, hang up); Back folds the call into a small call bar over
whatever you look at, with the picture, the time, mute and hang up, and a tap brings it back;
while ChatCtrl isn't in front an **Ongoing call** notification has Mute and Hang up. The audio
output sheet lists what the phone's sound service has (speaker, earpiece, wired, Bluetooth, USB)
and moves only the call's sound; the call's microphone and sound go through the phone's echo
canceller when it has one. The phone stays awake during a call. Camera and microphone are given
to the bundled call page only. With the app lock on, the lock screen comes before answering or
opening a call; a call that runs keeps going when ChatCtrl locks. A check tells you when your
server doesn't offer calls. **Calls in encrypted chats work** (every normal Element X call is
one): ChatCtrl ships its own call engine, WebKitGTK 2.55 with libwebrtc, which encrypts and
decrypts a call's sound and picture as the Android app's web view does. Checked on a test server
against Element Call in Chromium: voice and video in both directions, a group of three, ten
minutes without a touch, a network drop and return. A call is never started without that
encryption: with an engine that can't do it ChatCtrl refuses and says why.

**Privacy and the rest**: app lock with its own PIN (600,000 rounds of PBKDF2, refused easy PINs,
wrong-PIN waits that survive restarts and deleted files; the PIN's key is also bound to a value in the
phone's keyring) and fingerprint unlock through fprintd, locks with the phone's screen, lock again after
1, 5, 15 minutes, an hour or only at restart; with notifications off the saved sign-in is encrypted with
the PIN while locked and the client is shut down; decrypted attachments are deleted when ChatCtrl locks.
Back up and restore settings to a file (the Android format). The Ctrl Tonal look of ChatCtrl for
Android: every screen built from tones of one colour, worked out from the phone's accent colour ("Colour
from wallpaper", on by default) or ChatCtrl's violet, with solid rounded cards, the unread ring on the
chat list, the floating see-through pill tab bar, the composer floating over a blur of the chat
scrolling under it, and "Reduce transparency"; themes System, Light, Dark and Black, the system fonts,
the /shrug and /tableflip easter egg (with confetti), a second pane for chats on tablets, and English,
Dutch, French and German.

**Short vibrations** when you switch tabs, flip a switch or type your PIN; a firmer one when you
hold a message or a chat and after a wrong PIN. They follow the phone's own feedback setting
(feedbackd): on silent nothing vibrates. The app has no switch of its own for them.

Not possible on Phosh: hiding ChatCtrl in screenshots and in the app switcher (Phosh has no such
feature for apps), the Android battery-optimisation and vendor warnings (Linux has no per-app
battery limits), typing a reply inside the notification (Phosh notifications have no text field,
so Reply opens the chat), ringing over the phone's own lock screen (there an incoming call
is an urgent notification with Answer and Decline and the ringtone; the ringing screen shows in
ChatCtrl's window), a picture-in-picture window outside ChatCtrl (the call bar floats inside its
window), and turning the screen off against your ear (Phosh does that only for its own Calls app).
The colours follow Phosh's accent colour, as Phosh has no wallpaper colours. Reading a QR code with the live camera needs a camera GStreamer can open; otherwise take a picture
of the code with CameraCtrl (the button shows when it's installed) or open a picture or screenshot
of the code.

License: GPL-3.0-only, like ChatCtrl.

## Install on your phone (postmarketOS / Alpine, aarch64)

**With apk (recommended).** Add the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk) to the phone once (three commands, in its README), then:

```sh
sudo apk add chatctrl
```

It installs in `/usr` with everything it needs, and updates with the rest of the system (`sudo apk upgrade`, or GNOME Software's updates).

**Or by hand, from a release:**

Download `ChatCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/ChatCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita libshumate gnome-keyring gst-plugins-good gst-plugins-bad zstd
tar xzf ChatCtrl-Linux-*-aarch64-alpine.tar.gz && cd ChatCtrl-Linux-*-aarch64-alpine
sh install.sh        # asks for your password once, to put the call engine in /opt/chatctrl
```

ChatCtrl appears in the app grid. Closing its window keeps it running for notifications
(turn that off on the **You** page).

## Built by GitHub

**Built by GitHub, not on a personal computer.** Releases are built by [GitHub Actions](.github/workflows/ci.yml)
from the code in this repository, natively on aarch64 in Alpine edge, after the tests pass; the job that
builds has no secrets and the job that publishes runs none of the app's code.

**Check a download.** Compare `sha256sum ChatCtrl-Linux-<version>-aarch64-alpine.tar.gz` with the SHA-256 in
the release notes, and check where it was built with the [GitHub CLI](https://cli.github.com/):
`gh attestation verify ChatCtrl-Linux-<version>-aarch64-alpine.tar.gz -R VoidedKN0X/ChatCtrl-Linux --signer-workflow VoidedKN0X/ctrl-apk/.github/workflows/app-release.yml`
(the release workflow is shared by all Ctrl apps and lives in the Ctrl apk repository).

## Privacy

ChatCtrl talks to your homeserver (when you sign in: first to the domain you type, to find the server,
and to that server's own sign-in service if it has one), to the call service (LiveKit) that homeserver
names when you are in a call, with the relay servers that service hands out, to OpenStreetMap for the
map, only once you open a location or send one, and, when you turn on instant push, to your ntfy server.
To nobody else: link previews are fetched by your homeserver. Your sign-in and the key to its encrypted
message store are kept in the phone's keyring; messages are stored encrypted on the phone. ChatCtrl
writes no log files.

## Security

Found a security problem? Please don't open a public issue: [report it privately](https://github.com/VoidedKN0X/ChatCtrl-Linux/security/advisories/new). The security policy says what counts, which versions get fixes and how releases are built and protected.

## Support the project

ChatCtrl is free and open source. If it's useful to you, you can support development on [GitHub Sponsors](https://github.com/sponsors/VoidedKN0X). Bugs and ideas are welcome in the [issue tracker](https://github.com/VoidedKN0X/ChatCtrl-Linux/issues). Starring the repo helps too.

## The Ctrl series

Native apps for self-hosted services and everyday tools, all with the same design. Most of them exist for Android and for Linux phones (postmarketOS / Phosh). The Android apps install from their Releases page or the [CtrlF-Droid](https://github.com/VoidedKN0X/CtrlF-Droid) F-Droid repo, the Linux apps with apk from the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk).

| App | What it's for | Android | Linux |
| --- | --- | --- | --- |
| AdCtrl | Control your AdGuard Home DNS server | [AdCtrl](https://github.com/VoidedKN0X/AdCtrl) | [AdCtrl-Linux](https://github.com/VoidedKN0X/AdCtrl-Linux) |
| ArrCtrl | Radarr, Sonarr, Prowlarr, Bazarr, qBittorrent, autobrr and Cleanuparr in one app | [ArrCtrl](https://github.com/VoidedKN0X/ArrCtrl) | [ArrCtrl-Linux](https://github.com/VoidedKN0X/ArrCtrl-Linux) |
| AskCtrl | Chat with Claude, OpenAI and your own AI servers, with your own keys | [AskCtrl](https://github.com/VoidedKN0X/AskCtrl) | [AskCtrl-Linux](https://github.com/VoidedKN0X/AskCtrl-Linux) |
| AuthCtrl | Offline two-factor authenticator with an encrypted vault | [AuthCtrl](https://github.com/VoidedKN0X/AuthCtrl) | [AuthCtrl-Linux](https://github.com/VoidedKN0X/AuthCtrl-Linux) |
| BeamCtrl | TV remote for phones with an IR blaster | [BeamCtrl](https://github.com/VoidedKN0X/BeamCtrl) | – |
| BinCtrl | Waste collection calendar for Belgium, with reminders | [BinCtrl](https://github.com/VoidedKN0X/BinCtrl) | [BinCtrl-Linux](https://github.com/VoidedKN0X/BinCtrl-Linux) |
| CallCtrl | Phone app: dialer, call history and in-call screen | [CallCtrl](https://github.com/VoidedKN0X/CallCtrl) | – |
| CameraCtrl | Private camera with RAW (DNG) on every lens | [CameraCtrl](https://github.com/VoidedKN0X/CameraCtrl) | [CameraCtrl-Linux](https://github.com/VoidedKN0X/CameraCtrl-Linux) |
| **ChatCtrl** (this app) | Matrix chat client for matrix.org and self-hosted Synapse | [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl) | [ChatCtrl-Linux](https://github.com/VoidedKN0X/ChatCtrl-Linux) |
| ClockCtrl | Alarms, timers, stopwatch and world clock | [ClockCtrl](https://github.com/VoidedKN0X/ClockCtrl) | [ClockCtrl-Linux](https://github.com/VoidedKN0X/ClockCtrl-Linux) |
| ContactCtrl | Contacts: browse, edit, import and export | [ContactCtrl](https://github.com/VoidedKN0X/ContactCtrl) | – |
| CordCtrl | Unofficial, native Discord client | [CordCtrl](https://github.com/VoidedKN0X/CordCtrl) | [CordCtrl-Linux](https://github.com/VoidedKN0X/CordCtrl-Linux) |
| CraftyCtrl | Manage Minecraft servers on Crafty Controller | [CraftyCtrl](https://github.com/VoidedKN0X/CraftyCtrl) | [CraftyCtrl-Linux](https://github.com/VoidedKN0X/CraftyCtrl-Linux) |
| DateCtrl | Calendar for the calendars on your phone and your accounts | [DateCtrl](https://github.com/VoidedKN0X/DateCtrl) | [DateCtrl-Linux](https://github.com/VoidedKN0X/DateCtrl-Linux) |
| DiagCtrl | Offline phone tests and reports | [DiagCtrl](https://github.com/VoidedKN0X/DiagCtrl) | – |
| DocCtrl | Private, offline viewer for PDFs, e-books and comics | [DocCtrl](https://github.com/VoidedKN0X/DocCtrl) | [DocCtrl-Linux](https://github.com/VoidedKN0X/DocCtrl-Linux) |
| FilesCtrl | File manager with NFS, SMB, SFTP, FTP and WebDAV | [FilesCtrl](https://github.com/VoidedKN0X/FilesCtrl) | [FilesCtrl-Linux](https://github.com/VoidedKN0X/FilesCtrl-Linux) |
| FluxCtrl | Native Fluxer chat client with voice and video calls | [FluxCtrl](https://github.com/VoidedKN0X/FluxCtrl) | [FluxCtrl-Linux](https://github.com/VoidedKN0X/FluxCtrl-Linux) |
| FrigateCtrl | Watch and review your Frigate NVR cameras | [FrigateCtrl](https://github.com/VoidedKN0X/FrigateCtrl) | [FrigateCtrl-Linux](https://github.com/VoidedKN0X/FrigateCtrl-Linux) |
| GalleryCtrl | Private, offline gallery with an encrypted vault | [GalleryCtrl](https://github.com/VoidedKN0X/GalleryCtrl) | [GalleryCtrl-Linux](https://github.com/VoidedKN0X/GalleryCtrl-Linux) |
| HomeCtrl | Native app for your Home Assistant | [HomeCtrl](https://github.com/VoidedKN0X/HomeCtrl) | [HomeCtrl-Linux](https://github.com/VoidedKN0X/HomeCtrl-Linux) |
| ImmichCtrl | Photos and backup for your Immich server | [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl) | [ImmichCtrl-Linux](https://github.com/VoidedKN0X/ImmichCtrl-Linux) |
| JellyCtrl | Movies, shows, music and Live TV from Jellyfin | [JellyCtrl](https://github.com/VoidedKN0X/JellyCtrl) | [JellyCtrl-Linux](https://github.com/VoidedKN0X/JellyCtrl-Linux) |
| LijnCtrl | Live De Lijn bus and tram departures | [LijnCtrl](https://github.com/VoidedKN0X/LijnCtrl) | [LijnCtrl-Linux](https://github.com/VoidedKN0X/LijnCtrl-Linux) |
| LinkCtrl | Connect your phone and computer (KDE Connect) | [LinkCtrl](https://github.com/VoidedKN0X/LinkCtrl) | [LinkCtrl-Linux](https://github.com/VoidedKN0X/LinkCtrl-Linux) |
| LumenCtrl | Private, offline photo and video editor | [LumenCtrl](https://github.com/VoidedKN0X/LumenCtrl) | [LumenCtrl-Linux](https://github.com/VoidedKN0X/LumenCtrl-Linux) |
| MailCtrl | Email for Gmail and Proton Mail | [MailCtrl](https://github.com/VoidedKN0X/MailCtrl) | [MailCtrl-Linux](https://github.com/VoidedKN0X/MailCtrl-Linux) |
| MapsCtrl | Private, offline maps and navigation | [MapsCtrl](https://github.com/VoidedKN0X/MapsCtrl) | [MapsCtrl-Linux](https://github.com/VoidedKN0X/MapsCtrl-Linux) |
| MemoCtrl | Notes on your Memos server | [MemoCtrl](https://github.com/VoidedKN0X/MemoCtrl) | [MemoCtrl-Linux](https://github.com/VoidedKN0X/MemoCtrl-Linux) |
| NaviCtrl | Music player for Navidrome servers | [NaviCtrl](https://github.com/VoidedKN0X/NaviCtrl) | [NaviCtrl-Linux](https://github.com/VoidedKN0X/NaviCtrl-Linux) |
| NtfyCtrl | Shared ntfy push service for the Ctrl apps, with topics and history | – | [NtfyCtrl-Linux](https://github.com/VoidedKN0X/NtfyCtrl-Linux) |
| PaperCtrl | Scan and browse documents on Paperless-ngx | [PaperCtrl](https://github.com/VoidedKN0X/PaperCtrl) | [PaperCtrl-Linux](https://github.com/VoidedKN0X/PaperCtrl-Linux) |
| PrintCtrl | Bambu Lab printers through Bambuddy, and Spoolman spools | [PrintCtrl](https://github.com/VoidedKN0X/PrintCtrl) | [PrintCtrl-Linux](https://github.com/VoidedKN0X/PrintCtrl-Linux) |
| ProxCtrl | Manage your Proxmox VE server | [ProxCtrl](https://github.com/VoidedKN0X/ProxCtrl) | [ProxCtrl-Linux](https://github.com/VoidedKN0X/ProxCtrl-Linux) |
| RecorderCtrl | Private, offline voice recorder | [RecorderCtrl](https://github.com/VoidedKN0X/RecorderCtrl) | [RecorderCtrl-Linux](https://github.com/VoidedKN0X/RecorderCtrl-Linux) |
| ReelCtrl | Video and music player for the files on your phone and network streams | [ReelCtrl](https://github.com/VoidedKN0X/ReelCtrl) | [ReelCtrl-Linux](https://github.com/VoidedKN0X/ReelCtrl-Linux) |
| RideCtrl | Offline maintenance, fuel and mod log for your vehicles | [RideCtrl](https://github.com/VoidedKN0X/RideCtrl) | [RideCtrl-Linux](https://github.com/VoidedKN0X/RideCtrl-Linux) |
| SeerrCtrl | Request movies and shows on Seerr / Jellyseerr | [SeerrCtrl](https://github.com/VoidedKN0X/SeerrCtrl) | [SeerrCtrl-Linux](https://github.com/VoidedKN0X/SeerrCtrl-Linux) |
| SendCtrl | Send files and text to nearby devices with LocalSend | [SendCtrl](https://github.com/VoidedKN0X/SendCtrl) | [SendCtrl-Linux](https://github.com/VoidedKN0X/SendCtrl-Linux) |
| ShutterCtrl | Remote control and photo transfer for Canon cameras | [ShutterCtrl](https://github.com/VoidedKN0X/ShutterCtrl) | – |
| SkyCtrl | Weather, air quality, pollen and warnings for your places | [SkyCtrl](https://github.com/VoidedKN0X/SkyCtrl) | [SkyCtrl-Linux](https://github.com/VoidedKN0X/SkyCtrl-Linux) |
| SoundCtrl | JBL headphones and speakers, without the account | [SoundCtrl](https://github.com/VoidedKN0X/SoundCtrl) | – |
| SumCtrl | Offline calculator, unit converter and work tools | [SumCtrl](https://github.com/VoidedKN0X/SumCtrl) | [SumCtrl-Linux](https://github.com/VoidedKN0X/SumCtrl-Linux) |
| SynapseCtrl | Administer your Matrix Synapse server | [SynapseCtrl](https://github.com/VoidedKN0X/SynapseCtrl) | [SynapseCtrl-Linux](https://github.com/VoidedKN0X/SynapseCtrl-Linux) |
| TalkCtrl | Cardo intercom settings, radio and updates | [TalkCtrl](https://github.com/VoidedKN0X/TalkCtrl) | – |
| TapoCtrl | Tapo plugs, bulbs and cameras on your home network | [TapoCtrl](https://github.com/VoidedKN0X/TapoCtrl) | [TapoCtrl-Linux](https://github.com/VoidedKN0X/TapoCtrl-Linux) |
| TextCtrl | Private SMS and MMS messaging | [TextCtrl](https://github.com/VoidedKN0X/TextCtrl) | – |
| TrueCtrl | Monitor and manage your TrueNAS server | [TrueCtrl](https://github.com/VoidedKN0X/TrueCtrl) | [TrueCtrl-Linux](https://github.com/VoidedKN0X/TrueCtrl-Linux) |
| TubeCtrl | YouTube without ads, with SponsorBlock, Return YouTube Dislike and DeArrow | [TubeCtrl](https://github.com/VoidedKN0X/TubeCtrl) | [TubeCtrl-Linux](https://github.com/VoidedKN0X/TubeCtrl-Linux) |
| VaultCtrl | Bitwarden and Vaultwarden password manager | [VaultCtrl](https://github.com/VoidedKN0X/VaultCtrl) | [VaultCtrl-Linux](https://github.com/VoidedKN0X/VaultCtrl-Linux) |
| WakeCtrl | Keep the screen awake, per app or while charging | [WakeCtrl](https://github.com/VoidedKN0X/WakeCtrl) | – |
| WrtCtrl | Manage your OpenWrt router | [WrtCtrl](https://github.com/VoidedKN0X/WrtCtrl) | [WrtCtrl-Linux](https://github.com/VoidedKN0X/WrtCtrl-Linux) |

## License

ChatCtrl for Linux is free software under the GNU General Public License v3 (GPL-3.0-only). See [LICENSE](LICENSE).
