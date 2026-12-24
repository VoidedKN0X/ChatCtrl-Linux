// SPDX-License-Identifier: GPL-3.0-only
//! Small shared helpers: readable errors, opening links, times.

use adw::prelude::*;
use gtk::{gio, glib};

/// A failure already told in plain words and in the phone's language.
#[derive(Debug)]
pub struct Said(pub String);
impl Said {
    pub fn t(s: &'static str) -> Self {
        Self(crate::i18n::t(s).to_string())
    }
}
impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Said {}

/// Turns an SDK/network error into a sentence (wording from the Android app's Errors.kt). Anything
/// it doesn't recognise is shown as the server said it, without secrets and at most 300 characters.
pub fn humanize(err: &anyhow::Error) -> String {
    use crate::i18n::t;
    if let Some(said) = err.downcast_ref::<Said>() {
        return said.0.clone();
    }
    let text = format!("{err:#}");
    let lower = text.to_lowercase();
    if lower.contains("m_forbidden") || lower.contains("invalid username or password") || lower.contains("invalid password") {
        t("Wrong username or password.").into()
    } else if lower.contains("m_user_deactivated") {
        t("This account has been deactivated.").into()
    } else if lower.contains("m_limit_exceeded") || lower.contains("429") && lower.contains("too many") {
        t("Too many attempts. Wait a moment and try again.").into()
    } else if lower.contains("cancelled") || lower.contains("canceled") {
        t("Sign-in was cancelled.").into()
    } else if lower.contains("certificate") {
        t("The server's TLS certificate isn't trusted. If it uses your own CA, install that certificate on the phone.").into()
    } else if lower.contains("sliding sync") || lower.contains("simplified_msc3575") {
        t("Your server needs Simplified Sliding Sync (built into Synapse 1.114+).").into()
    } else if lower.contains("dns") || lower.contains("connect") || lower.contains("could not be reached") || lower.contains("error sending request") || lower.contains("timed out") {
        t("Couldn't reach the server. Check the address and your connection.").into()
    } else if lower.contains("well-known") || lower.contains("not a matrix") || lower.contains("404") {
        t("Couldn't find a Matrix server at that address. Try the full URL, like https://matrix.example.com.").into()
    } else if text.trim().is_empty() {
        t("Something went wrong").into()
    } else {
        tracing::warn!("{}", redact_secrets(&text));
        redact_secrets(&text).chars().take(300).collect()
    }
}

/// Strips anything that looks like a credential from text that may be shown or logged (Errors.kt's
/// redactSecrets): token=/password= values, JWTs, bearer tokens, Synapse/MAS tokens, user info in URLs.
pub fn redact_secrets(text: &str) -> String {
    const KEYS: [&str; 11] = ["access_token", "refresh_token", "id_token", "login_token", "token", "password", "passwd", "passphrase", "secret", "recovery_key", "key"];
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let rest: String = chars[i..chars.len().min(i + 40)].iter().collect::<String>().to_lowercase();
        let word_start = i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
        // name=value, "name": "value", name: value
        if word_start {
            if let Some(k) = KEYS.iter().find(|k| rest.starts_with(**k) && rest[k.len()..].trim_start_matches('"').trim_start().starts_with(['=', ':'])) {
                let mut j = i + k.chars().count();
                while j < chars.len() && (chars[j] == '"' || chars[j] == ' ') {
                    j += 1;
                }
                if j < chars.len() && (chars[j] == '=' || chars[j] == ':') {
                    j += 1;
                    while j < chars.len() && (chars[j] == ' ' || chars[j] == '"') {
                        j += 1;
                    }
                    out.extend(&chars[i..j]);
                    let mut v = j;
                    while v < chars.len() && !matches!(chars[v], '&' | '"' | '\'' | ',' | ';' | '}') && !chars[v].is_whitespace() {
                        v += 1;
                    }
                    if v > j {
                        out.push('…');
                    }
                    i = v;
                    continue;
                }
            }
            // Bearer tokens.
            if rest.starts_with("bearer ") {
                out.push_str("Bearer …");
                let mut v = i + 7;
                while v < chars.len() && !chars[v].is_whitespace() {
                    v += 1;
                }
                i = v;
                continue;
            }
            // JWTs and Synapse/MAS tokens (syt_…, mat_…).
            let token: String = chars[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')).collect();
            let is_jwt = token.starts_with("eyJ") && token.matches('.').count() >= 2 && token.len() > 20;
            let is_mx = ["syt_", "syr_", "mat_", "mar_", "mct_", "mcr_"].iter().any(|p| token.starts_with(p)) && token.len() >= 12;
            if is_jwt || is_mx {
                out.push('…');
                i += token.chars().count();
                continue;
            }
        }
        // user:password@ in URLs.
        if rest.starts_with("://") {
            out.push_str("://");
            i += 3;
            let host: String = chars[i..].iter().take_while(|c| !c.is_whitespace() && **c != '/').collect();
            if let Some(at) = host.find('@') {
                i += host[..=at].chars().count();
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{humanize, redact_secrets};

    #[test]
    fn says_why_a_server_cannot_be_used() {
        let say = |chain: &str| humanize(&anyhow::anyhow!("{chain}"));
        // What the SDK says when nothing answers, for something else than Matrix, and for an old server.
        assert_eq!(say("error sending request for url (http://127.0.0.1:9998/_matrix/client/versions): client error (Connect): tcp connect error: Connection refused (os error 111)"), "Couldn't reach the server. Check the address and your connection.");
        assert_eq!(say("Error looking up the .well-known endpoint on auto-discovery: [404 / M_NOT_FOUND]"), "Couldn't find a Matrix server at that address. Try the full URL, like https://matrix.example.com.");
        assert_eq!(say("`/versions` contains neither `org.matrix.simplified_msc3575` nor `org.matrix.simplified_msc3575.stable` in its `unstable_features`, or they are not set to true."), "Your server needs Simplified Sliding Sync (built into Synapse 1.114+).");
    }

    #[test]
    fn redacts_credentials() {
        assert_eq!(redact_secrets("GET /x?access_token=abc123&b=1"), "GET /x?access_token=…&b=1");
        assert_eq!(redact_secrets(r#"{"password": "hunter2", "user": "a"}"#), r#"{"password": "…", "user": "a"}"#);
        assert_eq!(redact_secrets("Authorization: Bearer syt_YWxpY2U_abcdefghijk"), "Authorization: Bearer …");
        assert_eq!(redact_secrets("token syt_YWxpY2U_abcdefghij_1x2y3z leaked"), "token … leaked");
        assert_eq!(redact_secrets("https://bob:pw@example.org/path"), "https://example.org/path");
        assert_eq!(redact_secrets("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.sig ok"), "jwt … ok");
        assert_eq!(redact_secrets("monkey keyboard: fine"), "monkey keyboard: fine");
        assert_eq!(redact_secrets("ünïcödé 🎉 שלום"), "ünïcödé 🎉 שלום");
        assert_eq!(redact_secrets(""), "");
    }
}

/// Runs `f` every `secs` seconds while `w` is on screen (mapped); no timer at all while it's hidden,
/// so a closed window doesn't wake the phone.
pub fn every_while_mapped(w: &impl IsA<gtk::Widget>, secs: u32, f: impl Fn() + 'static) {
    let f = std::rc::Rc::new(f);
    let src: std::rc::Rc<std::cell::RefCell<Option<glib::SourceId>>> = Default::default();
    let start = {
        let (f, src) = (f.clone(), src.clone());
        move || {
            if src.borrow().is_none() {
                let f = f.clone();
                let id = glib::timeout_add_seconds_local(secs, move || {
                    f();
                    glib::ControlFlow::Continue
                });
                src.replace(Some(id));
            }
        }
    };
    if w.is_mapped() {
        start();
    }
    w.connect_map(move |_| start());
    w.connect_unmap(move |_| {
        if let Some(id) = src.take() {
            id.remove();
        }
    });
}

pub fn toast(widget: &impl IsA<gtk::Widget>, text: &str) {
    if let Some(overlay) = widget.ancestor(adw::ToastOverlay::static_type()) {
        overlay.downcast::<adw::ToastOverlay>().unwrap().add_toast(adw::Toast::new(text));
    }
}

/// Opens a URL in the default browser. Safe to call from any thread.
pub fn open_uri(uri: String) {
    glib::MainContext::default().invoke(move || {
        gtk::UriLauncher::new(&uri).launch(None::<&gtk::Window>, gio::Cancellable::NONE, |r| {
            if let Err(e) = r {
                tracing::warn!("could not open the browser: {e}");
            }
        });
    });
}

/// "14:05" today, "Mon" this week, "12 Dec" otherwise (local time).
pub fn short_time(ms: u64) -> String {
    let Ok(t) = glib::DateTime::from_unix_local((ms / 1000) as i64) else { return String::new() };
    let Ok(now) = glib::DateTime::now_local() else { return String::new() };
    let fmt = if t.ymd() == now.ymd() {
        "%H:%M"
    } else if now.difference(&t).as_seconds() < 6 * 86400 {
        "%a"
    } else {
        "%e %b"
    };
    crate::i18n::format_date(&t, fmt).trim().to_string()
}

pub fn clock_time(ms: u64) -> String {
    glib::DateTime::from_unix_local((ms / 1000) as i64)
        .ok()
        .and_then(|t| t.format("%H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

pub fn day_label(ms: u64) -> String {
    let Ok(t) = glib::DateTime::from_unix_local((ms / 1000) as i64) else { return String::new() };
    let Ok(now) = glib::DateTime::now_local() else { return String::new() };
    if t.ymd() == now.ymd() {
        crate::i18n::t("Today").into()
    } else if now.add_days(-1).map(|y| y.ymd() == t.ymd()).unwrap_or(false) {
        crate::i18n::t("Yesterday").into()
    } else {
        crate::i18n::format_date(&t, "%A %e %B %Y")
    }
}

/// A full-page spinner with a label, for loading states.
/// A message that stays until it's read.
pub fn notice(parent: &impl IsA<gtk::Widget>, title: &str, body: &str) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.add_response("ok", crate::i18n::t("OK"));
    d.present(Some(parent));
}

pub fn loading_page(text: &str) -> adw::StatusPage {
    let spinner = adw::Spinner::new();
    spinner.set_size_request(48, 48);
    adw::StatusPage::builder().title(text).child(&spinner).build()
}

thread_local! {
    static FEEDBACK: std::cell::RefCell<Option<gio::DBusProxy>> = const { std::cell::RefCell::new(None) };
}

/// A light haptic tick through feedbackd (switches, tab changes), like Android's haptics.
pub fn haptic(event: &'static str) {
    let have = FEEDBACK.with(|f| f.borrow().clone());
    let send = move |p: &gio::DBusProxy| {
        let hints = glib::VariantDict::new(None).end();
        p.call("TriggerFeedback", Some(&(crate::app_id(), event, hints, -1i32).to_variant()), gio::DBusCallFlags::NONE, 1000, gio::Cancellable::NONE, |_| {});
    };
    match have {
        Some(p) => send(&p),
        None => {
            gio::DBusProxy::for_bus(gio::BusType::Session, gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES | gio::DBusProxyFlags::DO_NOT_CONNECT_SIGNALS, None, "org.sigxcpu.Feedback", "/org/sigxcpu/Feedback", "org.sigxcpu.Feedback", gio::Cancellable::NONE, move |r| {
                if let Ok(p) = r {
                    send(&p);
                    FEEDBACK.with(|f| f.replace(Some(p)));
                }
            });
        }
    }
}
