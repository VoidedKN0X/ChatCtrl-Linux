# Developing ChatCtrl for Linux

## Build here, install on the phone

```sh
scripts/make-sysroot.sh          # once: the phone's libraries (Alpine aarch64), no root needed
scripts/build-phone.sh --release --features maps,calls   # cross-build for the phone
scripts/build-engine.sh          # once: the call engine (WebKitGTK with libwebrtc), over an hour
PHONE=user@172.16.42.1 scripts/install-webkit.sh   # once: put it in /opt/chatctrl/webkit (sudo)
PHONE=user@172.16.42.1 scripts/install-phone.sh    # build + install into the phone's ~/.local
cargo run                        # run on this computer (x86_64) for testing
```

## Test builds

Test and measuring hooks exist only in builds with the `testhooks` feature (off by default, never
used by `scripts/make-release.sh` or `scripts/install-phone.sh`):

```sh
scripts/build-phone.sh --profile phonetest --features maps,calls,testhooks
CHATCTRL_TEST=1 HOME=/tmp/t XDG_DATA_HOME=/tmp/t/data XDG_CONFIG_HOME=/tmp/t/config XDG_CACHE_HOME=/tmp/t/cache chatctrl
```

A test instance has its own app ID and keyring items and never touches your account;
`CHATCTRL_TAB=explore`, `CHATCTRL_PAGE=settings|you|security|devices|link|new-chat|bubbles|room:<id>` and
`CHATCTRL_ROOM_OPEN=details|people|search|gallery|stickers|poll|location|actions` open screens
directly for checking (`CHATCTRL_ROOM_OPEN=frames` scrolls the chat under the blurred composer and
prints the frame times; `CTRL_BLUR=0` turns the blur off, `CTRL_BLUR_RADIUS=<px>` scales it).
`CHATCTRL_TEST_LOGIN="http://127.0.0.1:8008 user password"` signs a test instance in with a password
(a local Synapse 1.114+ has the Simplified Sliding Sync ChatCtrl needs), `CHATCTRL_TEST_FRAMES=12`
scrolls the chat list after 12 s and prints the frame times, `CHATCTRL_AUTO=ok` answers the next
dialog, `CHATCTRL_CALL_DEBUG=1` turns on the call page's web inspector.

Needs Rust (rustup, target `aarch64-unknown-linux-musl`), clang and lld on this computer.
Calls run inside ChatCtrl's window in its own WebKitGTK 2.55.2 with the libwebrtc backend, built by
`scripts/build-engine.sh` (Alpine's WebKitGTK has no WebRTC at all; libwebrtc is the backend that can
encrypt a call's frames, and it is only in WebKit's git tree, not in the release tarball). It lives in
`/opt/chatctrl/webkit`, apart from the system's. Releases don't build it: the "Call engine" workflow
(`.github/workflows/engine.yml`, started by hand) builds it natively on aarch64 in Alpine edge, attests it
and publishes it as the pre-release `engine-<version>-r<n>`; `ci.yml` downloads that file by its SHA-256.
For a new engine: change the version and checksums at the top of `scripts/build-engine.sh`, run the
workflow, put the new tag and SHA-256 in `ci.yml`. The app decides by the version of the WebKit it has
loaded whether calls in encrypted chats are allowed (2.55 or newer), and turns on the engine's
`WebRTCEncodedTransform` setting, without which `RTCRtpScriptTransform` doesn't exist. Check it (test builds) with `CHATCTRL_WEBRTC_SELFTEST=1 chatctrl` (two connections
talk to each other: ICE, DTLS, SRTP, a data channel and the microphone) and
`CHATCTRL_WEBRTC_SELFTEST=page chatctrl` (loads the bundled Element Call).
The phone build links dynamically against the phone's musl, GTK 4, libadwaita and friends.

Logging is quiet by default (warnings and errors only); `RUST_LOG=chatctrl=debug` shows more.

### Long runs and large text (test builds)

`CHATCTRL_TEST_SOAK=5` goes back to the first screen and opens the next tab or screen every 5 s, round and round
(`CHATCTRL_TEST_SOAK_ONLY=a,b` only those steps; `blank` is a plain page to compare with), to watch memory,
threads and file descriptors over 10 minutes. `CHATCTRL_TEST_FONT=1.25` or `CTRL_FONT_SCALE=1.25` scales text
like the system's text size and prints `TEST overflow` lines for anything wider than the window.
`CTRL_TEST_RELEASE=1` reports whether closed screens are freed (release.rs; `=0` keeps their handlers).
`CTRL_BLUR_TRACK=0` makes a bar blur again on every change (blurbar.rs v5 trackers off).
Run these in a private headless phoc (WLR_BACKENDS=headless, temp HOME/XDG, private D-Bus, throwaway keyring).

## Releases

Releases are built by GitHub Actions, not on the PC (`.github/workflows/ci.yml`): bump `version` in
`Cargo.toml`, write the release note as the commit message's body, push to main. The tests run first;
then `scripts/make-release.sh` builds the tarball natively on aarch64 in Alpine edge, and the release is
published with the tarball, its SHA-256 and a build attestation.
