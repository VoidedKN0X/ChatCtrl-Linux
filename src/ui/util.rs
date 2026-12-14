// SPDX-License-Identifier: GPL-3.0-only
//! Small shared helpers: readable errors, opening links, times.

use adw::prelude::*;
use gtk::{gio, glib};

/// Turns an SDK/network error into a sentence (wording from the Android app's Errors.kt).
pub fn humanize(err: &anyhow::Error) -> String {
    let text = format!("{err:#}");
    let lower = text.to_lowercase();
    if lower.contains("m_forbidden") || lower.contains("invalid username or password") {
        crate::i18n::t("Wrong username or password.").into()
    } else if lower.contains("cancelled") || lower.contains("canceled") {
        crate::i18n::t("Sign-in was cancelled.").into()
    } else if lower.contains("certificate") {
        crate::i18n::t("The server's TLS certificate isn't trusted. If it uses your own CA, install that certificate on the phone.").into()
    } else if lower.contains("sliding sync") || lower.contains("simplified_msc3575") {
        crate::i18n::t("Your server needs Simplified Sliding Sync (built into Synapse 1.114+).").into()
    } else if lower.contains("dns") || lower.contains("connect") || lower.contains("could not be reached") {
        crate::i18n::t("Couldn't reach the server. Check the address and your connection.").into()
    } else if lower.contains("well-known") || lower.contains("not a matrix") || lower.contains("404") {
        "Couldn't find a Matrix server at that address. Try the full URL, like https://matrix.example.com.".into()
    } else {
        text
    }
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
    t.format(fmt).map(|s| s.trim().to_string()).unwrap_or_default()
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
        t.format("%A %e %B %Y").map(|s| s.to_string()).unwrap_or_default()
    }
}

/// A full-page spinner with a label, for loading states.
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
