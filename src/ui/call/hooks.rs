// SPDX-License-Identifier: GPL-3.0-only
//! Test builds only (`testhooks`): calls driven and measured without a hand on the phone, against a
//! local test homeserver. Release builds hold none of this ([event] is empty there).
//!
//! `CHATCTRL_CALL_TEST="step;step;…"` runs once the account is open. Steps: `wait=<s>`,
//! `call=<room id>,voice|video`, `answer=voice|video` (waits for a call to ring), `decline` (same),
//! `mute`, `camera`, `fold`, `unfold`, `hide` (the window, as in the background), `show`, `stats`
//! (the call page's media statistics), `flags`, `hangup`, `quit`. Every call event and each step's
//! result is printed as a `calltest:` line.
//! `CHATCTRL_CALL_MOCK=1`: WebKit's mock microphone and camera instead of the phone's.
//! `CHATCTRL_CALL_TLS=ignore`: the call page accepts the test server's own certificate.

#[cfg(not(feature = "testhooks"))]
pub fn event(_what: &str) {}

#[cfg(feature = "testhooks")]
pub use on::*;

#[cfg(feature = "testhooks")]
mod on {
    use std::collections::VecDeque;
    use std::time::Duration;

    use gtk::prelude::*;
    use gtk::{gio, glib};
    use webkit6::prelude::*;

    use crate::ui::window::Window;

    fn stamp() -> String {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        format!("{:02}:{:02}:{:02}", t / 3600 % 24, t / 60 % 60, t % 60)
    }

    pub fn event(what: &str) {
        if crate::hook!("CHATCTRL_CALL_TEST").is_ok() {
            println!("calltest: {} {what}", stamp());
        }
    }

    pub fn view_settings(wk: &webkit6::Settings, network: &webkit6::NetworkSession) {
        if crate::hook!("CHATCTRL_CALL_MOCK").is_ok() {
            wk.set_enable_mock_capture_devices(true);
        }
        // CHATCTRL_CALL_CONSOLE=1: the call page's console goes to stdout.
        if crate::hook!("CHATCTRL_CALL_CONSOLE").is_ok() {
            wk.set_enable_write_console_messages_to_stdout(true);
        }
        if crate::hook!("CHATCTRL_CALL_TLS").as_deref() == Ok("ignore") {
            network.set_tls_errors_policy(webkit6::TLSErrorsPolicy::Ignore);
        }
    }

    /// CHATCTRL_CALL_SDP=1: the call page's session descriptions, the lines that matter, as `calltest: sdp` lines.
    pub const SDP_WATCH: &str = r#"
(function() {
  var P = window.RTCPeerConnection && window.RTCPeerConnection.prototype; if (!P || P.__chatCtrlSdp) return; P.__chatCtrlSdp = true;
  ['setLocalDescription', 'setRemoteDescription'].forEach(function(name) {
    var orig = P[name];
    P[name] = function(d) {
      try { window.webkit.messageHandlers.chatctrl.postMessage(JSON.stringify({chatctrl: 'sdp', kind: name + ' ' + (d && d.type), sdp: (d && d.sdp) || ''})); } catch (e) {}
      var pc = this, r = orig.apply(this, arguments);
      try { r.then(function() {
        var info = pc.getSenders().map(function(s) { var p = {}; try { p = s.getParameters(); } catch (e) { p = {err: String(e)}; } return (s.track ? s.track.kind : 'none') + ' ' + JSON.stringify(p.encodings || p); }).join(' | ');
        window.webkit.messageHandlers.chatctrl.postMessage(JSON.stringify({chatctrl: 'sdp', kind: 'after ' + name + ' senders: ' + info, sdp: ''}));
      }); } catch (e) {}
      return r;
    };
  });
})();
"#;

    pub fn sdp(msg: &serde_json::Value) {
        let kind = msg.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        println!("calltest: sdp {kind}");
        for l in msg.get("sdp").and_then(|k| k.as_str()).unwrap_or("").lines() {
            if l.starts_with("m=") || l.starts_with("a=rtpmap") || l.starts_with("a=mid") || l.starts_with("a=setup") || l.starts_with("a=send") || l.starts_with("a=recv") || l.starts_with("a=inactive") || l.starts_with("a=group") || l.starts_with("a=fmtp") || l.starts_with("a=ssrc") || l.starts_with("a=msid") || l.starts_with("a=rid") || l.starts_with("a=simulcast") {
                println!("calltest: sdp   {l}");
            }
        }
    }

    /// CHATCTRL_CALL_CONSOLE=1: what the call page writes to its console, as `calltest: sdp console` lines.
    pub const CONSOLE_WATCH: &str = r#"
(function() {
  if (window.__chatCtrlConsole) return; window.__chatCtrlConsole = true;
  function say(level, args) { try { var t = Array.prototype.map.call(args, function(a) { try { return typeof a === 'string' ? a : (a && a.stack) || (a && a.message) || JSON.stringify(a); } catch (e) { return String(a); } }).join(' ').slice(0, 600); window.webkit.messageHandlers.chatctrl.postMessage(JSON.stringify({chatctrl: 'sdp', kind: 'console ' + level + ': ' + t, sdp: ''})); } catch (e) {} }
  ['log', 'info', 'warn', 'error', 'debug'].forEach(function(l) { var o = console[l]; console[l] = function() { say(l, arguments); return o.apply(console, arguments); }; });
  window.addEventListener('error', function(e) { say('uncaught', [e.message, e.filename, e.lineno]); });
  window.addEventListener('unhandledrejection', function(e) { say('rejection', [e.reason]); });
})();
"#;

    pub fn console_wanted() -> bool {
        crate::hook!("CHATCTRL_CALL_CONSOLE").is_ok()
    }

    pub fn sdp_wanted() -> bool {
        crate::hook!("CHATCTRL_CALL_SDP").is_ok()
    }

    const STATS: &str = r#"(async () => {
      const out = { in_audio: [], in_video: [], out_audio: [], out_video: [], state: '' };
      for (const pc of (window.__chatCtrlPcs || [])) {
        const st = await pc.getStats();
        if (!st) { out.state += 'nostats '; continue; }
        st.forEach((s) => {
          if (s.type === 'inbound-rtp' && s.kind === 'audio') out.in_audio.push({ pk: s.packetsReceived, avg: s.packetsReceived ? Math.round((s.bytesReceived || 0) / s.packetsReceived) : 0, energy: +(s.totalAudioEnergy || 0).toFixed(4), level: +(s.audioLevel || 0).toFixed(4) });
          if (s.type === 'inbound-rtp' && s.kind === 'video') out.in_video.push({ pk: s.packetsReceived, decoded: s.framesDecoded, w: s.frameWidth, h: s.frameHeight });
          if (s.type === 'outbound-rtp' && s.kind === 'audio') out.out_audio.push({ pk: s.packetsSent, bytes: s.bytesSent, avg: s.packetsSent ? Math.round(s.bytesSent / s.packetsSent) : 0 });
          if (s.type === 'outbound-rtp' && s.kind === 'video' && s.packetsSent) out.out_video.push({ pk: s.packetsSent, encoded: s.framesEncoded });
        });
        out.state += pc.connectionState + ' ';
      }
      try {
        const els = Array.from(document.querySelectorAll('audio,video')).filter((e) => e.srcObject && e.srcObject.getAudioTracks().length);
        window.__chatCtrlCtx = window.__chatCtrlCtx || new AudioContext();
        const ctx = window.__chatCtrlCtx; try { await ctx.resume(); } catch (e) {}
        out.heard = [];
        for (const el of els) {
          const src = ctx.createMediaStreamSource(new MediaStream(el.srcObject.getAudioTracks()));
          const an = ctx.createAnalyser(); an.fftSize = 2048; src.connect(an);
          let peak = 0, sum = 0, n = 0; const buf = new Float32Array(an.fftSize);
          for (let i = 0; i < 12; i++) { await new Promise((r) => setTimeout(r, 100)); an.getFloatTimeDomainData(buf); for (const v of buf) { peak = Math.max(peak, Math.abs(v)); sum += v * v; n++; } }
          // A tone stands far above the rest of the spectrum; noise (sound that wasn't decrypted) doesn't.
          const f = new Float32Array(an.frequencyBinCount); let best = -200;
          for (let i = 0; i < 10; i++) { await new Promise((r) => setTimeout(r, 100)); an.getFloatFrequencyData(f); let mx = -200, mean = 0; for (const v of f) { mx = Math.max(mx, v); mean += Math.max(v, -120); } best = Math.max(best, mx - mean / f.length); }
          src.disconnect();
          an.disconnect();
          out.heard.push({ peak: +peak.toFixed(4), rms: +Math.sqrt(sum / Math.max(1, n)).toFixed(4), tone_db: +best.toFixed(1) });
        }
        // An open context keeps buffering the call's sound that nobody reads: 23 MB a minute that a
        // measurement would blame on the call.
        window.__chatCtrlCtx = null; try { await ctx.close(); } catch (e) {}
        out.seen = Array.from(document.querySelectorAll('video')).filter((v) => v.srcObject && v.srcObject.getVideoTracks().length).map((v) => ({ w: v.videoWidth, h: v.videoHeight, t: +v.currentTime.toFixed(1), frames: (v.getVideoPlaybackQuality ? v.getVideoPlaybackQuality().totalVideoFrames : -1) }));
      } catch (e) { out.heard = 'failed: ' + e; }
      out.e2ee = { script: typeof RTCRtpScriptTransform, streams: (typeof RTCRtpSender !== 'undefined' && 'createEncodedStreams' in RTCRtpSender.prototype), worker: typeof Worker,
        tx: (window.__chatCtrlPcs || []).map((pc) => pc.getSenders().map((x) => (x.track ? x.track.kind[0] : '-') + (x.transform ? 'T' : 'n')).join('')).join('/'),
        rx: (window.__chatCtrlPcs || []).map((pc) => pc.getReceivers().map((x) => (x.track ? x.track.kind[0] : '-') + (x.transform ? 'T' : 'n')).join('')).join('/') };
      out.tiles = document.querySelectorAll('[data-testid=videoTile]').length;
      out.footer = !!document.querySelector('[data-testid=incall_leave]');
      out.visibility = document.visibilityState;
      out.ua = navigator.userAgent;
      out.audios = Array.from(document.querySelectorAll('audio,video')).map((e) => (e.tagName[0] + (e.paused ? 'p' : 'r') + (e.srcObject ? e.srcObject.getTracks().length : 0))).join(',');
      return JSON.stringify(out);
    })()"#;

    fn stats() {
        let Some(call) = super::super::screen::current() else {
            println!("calltest: {} stats: no call", stamp());
            return;
        };
        // The answer comes back through the page's message channel (see [stats_answer]).
        let js = format!("{STATS}.then(function(s) {{ window.webkit.messageHandlers.chatctrl.postMessage(JSON.stringify({{chatctrl: 'stats', stats: s}})); }}, function(e) {{ window.webkit.messageHandlers.chatctrl.postMessage(JSON.stringify({{chatctrl: 'stats', stats: 'failed: ' + e}})); }}); 0");
        call.view.evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn stats_answer(msg: &serde_json::Value) {
        println!("calltest: {} stats {}", stamp(), msg.get("stats").and_then(|s| s.as_str()).unwrap_or(""));
    }

    /// Runs the script in CHATCTRL_CALL_TEST.
    pub fn run(win: &Window) {
        let Ok(script) = crate::hook!("CHATCTRL_CALL_TEST") else { return };
        let steps: VecDeque<String> = script.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        next(win.clone(), steps, 0);
    }

    fn next(win: Window, mut steps: VecDeque<String>, waited: u32) {
        let Some(step) = steps.front().cloned() else { return };
        let (op, arg) = step.split_once('=').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((step.clone(), String::new()));
        let mut delay = Duration::from_millis(300);
        let mut done = true;
        match op.as_str() {
            "wait" => delay = Duration::from_secs(arg.parse().unwrap_or(1)),
            "call" => {
                let (room, kind) = arg.split_once(',').unwrap_or((&arg, "voice"));
                let s = win.session();
                let r = s.as_ref().and_then(|s| matrix_sdk::ruma::RoomId::parse(room).ok().and_then(|id| s.client.get_room(&id)));
                match (s, r) {
                    (Some(s), Some(r)) => {
                        let name = r.cached_display_name().map(|n| n.to_string()).unwrap_or_default();
                        super::super::open(&win, s, r, name, super::super::CallRequest { audio_only: kind == "voice" });
                    }
                    // The first sync may not have brought the room yet.
                    _ if waited < 60 => done = false,
                    _ => println!("calltest: {} call: room not found", stamp()),
                }
            }
            "answer" | "decline" => match super::super::ring::room() {
                Some((room, ev, _)) => {
                    if op == "answer" {
                        win.answer_call(&room, arg == "voice");
                    } else {
                        win.decline_call(&room, &ev);
                    }
                }
                None if waited < 600 => done = false,
                None => println!("calltest: {} {op}: nothing rang", stamp()),
            },
            "mute" => super::super::toggle_mute(),
            "camera" => super::super::toggle_camera(),
            "fold" => super::super::fold(true),
            "unfold" => super::super::fold(false),
            "hide" => win.widget().set_visible(false),
            "show" => win.present(),
            "stats" => stats(),
            "flags" => println!("calltest: {} flags {}", stamp(), super::super::screen::current().map(|c| c.flags()).unwrap_or_else(|| "no call".into())),
            "hangup" => super::super::hang_up(),
            "quit" => {
                win.app().quit();
                return;
            }
            other => println!("calltest: unknown step {other}"),
        }
        if done {
            if op != "wait" {
                println!("calltest: {} step {step}", stamp());
            }
            steps.pop_front();
        } else {
            delay = Duration::from_millis(500);
        }
        let waited = if done { 0 } else { waited + 1 };
        glib::timeout_add_local_once(delay, move || next(win, steps, waited));
    }
}
