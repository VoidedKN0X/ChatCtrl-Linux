// SPDX-License-Identifier: GPL-3.0-only
//! Settings (SettingsScreen.kt) in the Ctrl series order: Appearance, Notifications, Privacy and
//! security, then Chats, Calls, Ignored people, Back up and restore, and Troubleshooting.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::ruma::push::PredefinedOverrideRuleId;

use crate::data::backup;
use crate::data::prefs::{self, BUBBLE_STYLES, LOCK_TIMEOUTS};
use crate::i18n::{f, t};
use crate::matrix::{push_rules::{self, Mode}, session::Session, whole};
use crate::rt;
use crate::ui::{util, widgets::*, window::Window};

fn bubble_name(s: &str) -> (&'static str, &'static str) {
    match s {
        "ROUND" => (t("Round"), t("Fully rounded bubbles")),
        "SHARP" => (t("Sharp"), t("Square corners, compact")),
        "OUTLINED" => (t("Outlined"), t("Bubbles with an outline instead of a fill")),
        "VIVID" => (t("Vivid"), t("Your messages in a strong accent colour")),
        "FLAT" => (t("No bubbles"), t("Everything on the left with names, like Element Web")),
        _ => (t("Modern"), t("Rounded bubbles with a small tail")),
    }
}

fn timeout_label(s: i64) -> &'static str {
    match s {
        0 => t("As soon as you leave the app"),
        60 => t("After 1 minute away"),
        300 => t("After 5 minutes away"),
        900 => t("After 15 minutes away"),
        3600 => t("After 1 hour away"),
        _ => t("Only when the app restarts"),
    }
}

/// Restarts ChatCtrl (for settings read when the Matrix client starts).
pub fn restart(win: &Window) {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "chatctrl".into());
    let _ = gio::Subprocess::newv(&[std::ffi::OsStr::new("sh"), std::ffi::OsStr::new("-c"), std::ffi::OsStr::new(&format!("sleep 1; exec '{}'", exe.replace('\'', "")))], gio::SubprocessFlags::NONE);
    crate::notify::ring_stop();
    win.app().quit();
}

pub fn page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let content = column();
    let (p, _, _) = crate::ui::widgets::page(t("Settings"), &scrolled(&content));
    fill(win, &session, &content);
    p
}

fn fill(win: &Window, session: &Arc<Session>, content: &gtk::Box) {
    clear(content);
    let pr = prefs::load();

    // ---------- Appearance
    let g = group(Some(t("Appearance")), None);
    g.add(&choice_row(
        t("Theme"),
        crate::theme::CHOICES.iter().map(|(k, _)| (k.to_string(), match *k { "light" => t("Light"), "dark" => t("Dark"), "black" => t("Black"), _ => t("System") }.to_string())).collect(),
        Some(pr.theme.clone()),
        Some("preferences-desktop-appearance-symbolic"),
        |v: String| {
            prefs::update(|p| p.theme = v.clone());
            crate::theme::apply(&v);
        },
    ));
    let (bn, bd) = bubble_name(&pr.bubble_style);
    {
        let w = win.clone();
        // (The row shows the new choice right away, not only when Settings opens again.)
        let shown: Rc<glib::WeakRef<adw::ActionRow>> = Default::default();
        let s = shown.clone();
        let r = nav_row(t("Chat bubbles"), Some(&format!("{bn} · {bd}")), Some("chat-bubbles-text-symbolic"), move || bubble_picker(&w, s.upgrade()));
        shown.set(Some(&r));
        g.add(&r);
    }
    content.append(&g);

    // ---------- Notifications
    let g = group(Some(t("Notifications")), None);
    g.add(&switch_row(t("Notifications on this device"), Some(t("Show new messages and invites")), Some("preferences-system-notifications-symbolic"), pr.notifications, {
        let s = session.clone();
        move |on| {
            let p = prefs::update(|p| p.notifications = on);
            rt::rt().spawn(async move { crate::data::session_store::apply_sealing().await });
            crate::set_resident(p.background && on);
            crate::notify::push::start(&s);
        }
    }));
    let bg_sub = |on: bool| if on { t("Keep ChatCtrl running when its window is closed and start it at login, so messages and calls reach you") } else { t("Off: ChatCtrl quits when you close it and doesn't start at login, so no messages or calls reach you until you open it") };
    let bg_row = switch_row(t("Run in the background"), Some(bg_sub(pr.background)), Some("system-run-symbolic"), pr.background, {
        let s = session.clone();
        move |on| {
            prefs::update(|p| p.background = on);
            rt::rt().spawn(async move { crate::data::session_store::apply_sealing().await });
            // Autostart (prefs::save), staying resident and the NtfyCtrl hand-over follow the switch.
            crate::set_resident(on && prefs::load().notifications);
            crate::notify::push::start(&s);
        }
    });
    {
        let r = bg_row.clone();
        bg_row.connect_active_notify(move |row| r.set_subtitle(&gtk::glib::markup_escape_text(bg_sub(row.is_active()))));
    }
    g.add(&bg_row);
    // Delivery: a constant connection, or instant push through ntfy.
    let status = crate::notify::push::status();
    let delivery_sub = match &status {
        crate::notify::push::Status::Active => f("Instant push with ntfy ({server})", &[("server", &pr.ntfy_server)]),
        crate::notify::push::Status::Registering => t("Setting up push…").to_string(),
        crate::notify::push::Status::Failed(m) => f("Push couldn't be set up: {error}", &[("error", m)]),
        crate::notify::push::Status::Off => t("Always connected while ChatCtrl runs").to_string(),
    };
    {
        let (w, s, c) = (win.clone(), session.clone(), content.clone());
        g.add(&nav_row(t("Delivery"), Some(&delivery_sub), Some("mail-send-receive-symbolic"), move || delivery_dialog(&w, s.clone(), c.clone())));
    }
    g.add(&switch_row(
        t("Show message content"),
        Some(if crate::data::lock::enabled() && pr.notification_content.is_none() { t("Hidden while the app lock is on, until you choose") } else { t("Show who wrote what in notifications") }),
        Some("view-reveal-symbolic"),
        pr.show_notification_content(),
        |on| {
            prefs::update(|p| p.notification_content = Some(on));
        },
    ));
    let modes = || {
        vec![
            (0u8, t("All messages").to_string()),
            (1u8, t("Mentions and keywords").to_string()),
            (2u8, t("Off").to_string()),
        ]
    };
    // A change that was refused shows why, and the rows show again what your account has.
    let read_again: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let after = |win: &Window| {
        let (w, again) = (win.clone(), Rc::downgrade(&read_again));
        // `read`: show what the server has now, also when it went well.
        move |r: Result<(), String>, read: bool| {
            match r {
                Err(why) => w.toast(&why),
                Ok(()) if !read => return,
                Ok(()) => {}
            }
            if let Some(f) = again.upgrade().and_then(|a| a.borrow().clone()) {
                f();
            }
        }
    };
    // Never without a choice: such a row picks the first one by itself, and that went to your account as if you had
    // chosen it. Until the account's own is read, a row does nothing.
    let group_row = choice_row(t("Group chats"), modes(), Some(0), Some("system-users-symbolic"), {
        let (s, after) = (session.clone(), after(win));
        move |m| set_default_mode(&s, false, m, after.clone())
    });
    let dm_row = choice_row(t("Direct chats"), modes(), Some(0), Some("avatar-default-symbolic"), {
        let (s, after) = (session.clone(), after(win));
        move |m| set_default_mode(&s, true, m, after.clone())
    });
    group_row.set_widget_name("quiet");
    dm_row.set_widget_name("quiet");
    // The choice under the title: next to it, it doesn't fit in every language.
    group_row.set_use_subtitle(true);
    dm_row.set_use_subtitle(true);
    g.add(&group_row);
    g.add(&dm_row);
    let mentions = switch_row(t("Mentions"), Some(t("Notify when someone mentions you, even in muted chats")), Some("user-available-symbolic"), true, {
        let (s, after) = (session.clone(), after(win));
        move |on| set_rule(&s, PredefinedOverrideRuleId::IsUserMention, on, after.clone())
    });
    let invites = switch_row(t("Invites"), Some(t("Notify when you're invited to a chat")), Some("mail-unread-symbolic"), true, {
        let (s, after) = (session.clone(), after(win));
        move |on| set_rule(&s, PredefinedOverrideRuleId::InviteForMe, on, after.clone())
    });
    g.add(&mentions);
    g.add(&invites);
    for r in [&group_row, &dm_row] {
        r.set_sensitive(false);
        r.set_subtitle(t("Loading…"));
    }
    for r in [&mentions, &invites] {
        r.set_sensitive(false);
    }
    let read: Rc<dyn Fn()> = {
        let (client, gr, dr, mr, ir) = (session.client.clone(), group_row.downgrade(), dm_row.downgrade(), mentions.downgrade(), invites.downgrade());
        let says = [mentions.subtitle().unwrap_or_default(), invites.subtitle().unwrap_or_default()];
        Rc::new(move || {
            let (client, gr, dr, mr, ir, says) = (client.clone(), gr.clone(), dr.clone(), mr.clone(), ir.clone(), says.clone());
            rt::spawn_local(async move {
                let rules = rt::run(async move { push_rules::read(&client).await }).await;
                let (Some(gr), Some(dr), Some(mr), Some(ir)) = (gr.upgrade(), dr.upgrade(), mr.upgrade(), ir.upgrade()) else { return };
                let (rules, why) = match rules {
                    Ok(r) => (Some(r), t("Your server doesn't have this setting").to_string()),
                    Err(why) => (None, f("Couldn't be read from your server: {reason}", &[("reason", &why)])),
                };
                show_mode(&gr, rules.and_then(|r| r.groups), &why);
                show_mode(&dr, rules.and_then(|r| r.direct), &why);
                for (row, on, text) in [(&mr, rules.and_then(|r| r.mentions), &says[0]), (&ir, rules.and_then(|r| r.invites), &says[1])] {
                    set_quietly(row, on.unwrap_or(false));
                    row.set_sensitive(on.is_some());
                    row.set_subtitle(&if on.is_some() { text.clone() } else { glib::markup_escape_text(&why) });
                }
            });
        })
    };
    read();
    read_again.replace(Some(read));
    // The page owns it.
    {
        let keep = RefCell::new(Some(read_again));
        crate::ui::release::on_close(&g, move || drop(keep.take()));
    }
    content.append(&g);

    // ---------- Privacy and security
    let lock_on = crate::data::lock::enabled();
    let footer = if !lock_on {
        t("The app lock keeps ChatCtrl closed behind its own PIN.")
    } else if pr.notifications && pr.background {
        t("While ChatCtrl is locked, notifications still need your account, so your saved sign-in stays protected by the keyring only, as without the app lock.")
    } else {
        t("While ChatCtrl is locked, your saved sign-in is encrypted with your app PIN and the connection to your homeserver is closed.")
    };
    // As on Android, the look's two switches get their own group just before Privacy and security.
    let g = group(Some(t("Appearance")), None);
    g.add(&switch_row(t("Colour from wallpaper"), Some(t("Use your wallpaper's colour as the accent instead of this app's own")), Some("preferences-color-symbolic"), pr.wallpaper_colour, |on| {
        let p = prefs::update(|p| p.wallpaper_colour = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    g.add(&switch_row(t("Reduce transparency"), Some(t("Solid panels instead of glass, nothing blurred")), Some("view-reveal-symbolic"), pr.reduce_transparency, |on| {
        let p = prefs::update(|p| p.reduce_transparency = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    content.append(&g);

    let g = group(Some(t("Privacy and security")), Some(footer));
    {
        let (w, s, c) = (win.clone(), session.clone(), content.clone());
        g.add(&switch_row(t("App lock"), Some(t("Ask for an app PIN (or your fingerprint) to open ChatCtrl")), Some("system-lock-screen-symbolic"), lock_on, move |on| {
            let (w2, s2, c2) = (w.clone(), s.clone(), c.clone());
            let refresh = move || fill(&w2, &s2, &c2);
            if on {
                crate::ui::lock::enable(&w, refresh);
            } else {
                crate::ui::lock::disable(&w, refresh);
            }
            fill(&w, &s, &c);
        }));
    }
    if lock_on {
        let w = win.clone();
        g.add(&nav_row(t("Change app PIN"), Some(&f("At least {n} digits", &[("n", &crate::data::lock::PIN_MIN)])), Some("dialog-password-symbolic"), move || crate::ui::lock::change(&w)));
        let fp = switch_row(t("Unlock with fingerprint"), Some(t("The PIN is still needed after a restart and at least every 72 hours")), Some("auth-fingerprint-symbolic"), pr.app_lock_fingerprint, {
            let w = win.clone();
            // (Left without the PIN: the row is right again when this page shows, below.)
            move |on| {
                use crate::data::lock;
                if on == prefs::load().app_lock_fingerprint {
                    return;
                }
                if !on {
                    rt::spawn_local(async { rt::run(lock::disable_fingerprint()).await });
                    return;
                }
                let w2 = w.clone();
                crate::ui::lock::before_fingerprint(&w, std::rc::Rc::new(move |at| {
                    if lock::locks() != at {
                        return;
                    }
                    let w = w2.clone();
                    w.toast(t("Touch the fingerprint sensor"));
                    rt::spawn_local(async move {
                        let ok = crate::ui::lock::turn_on_fingerprint(&w, at).await;
                        if lock::locks() != at {
                            return;
                        }
                        if !ok {
                            w.toast(t("Couldn't set up fingerprint unlock"));
                        }
                        // (Settings may have been left meanwhile: only the row changes, never the page in front.)
                        sync_fp_row();
                    });
                }));
            }
        });
        FP_ROW.with(|r| r.replace(fp.downgrade()));
        fp.connect_map(|r| r.set_active(prefs::load().app_lock_fingerprint));
        fp.set_sensitive(false);
        {
            let (fp, enabled) = (fp.clone(), pr.app_lock_fingerprint);
            rt::spawn_local(async move {
                let available = crate::data::fprint::available().await;
                fp.set_sensitive(available || enabled);
                if !available && !enabled {
                    fp.set_subtitle(t("No fingerprint is set up on this phone"));
                }
            });
        }
        g.add(&fp);
        let again = choice_row(t("Lock again"), LOCK_TIMEOUTS.iter().map(|s| (*s, timeout_label(*s).to_string())).collect(), Some(pr.lock_timeout), Some("alarm-symbolic"), |v| {
            prefs::update(|p| p.lock_timeout = v);
        });
        again.set_use_subtitle(true);
        // The row fills its subtitle only when the choice changes.
        again.set_subtitle(timeout_label(pr.lock_timeout));
        g.add(&again);
    }
    {
        let w = win.clone();
        let strict = switch_row(t("Verified devices only"), Some(t("Share message keys only with devices their owner has verified, and hide messages from devices that aren't")), Some("security-high-symbolic"), pr.verified_only(), |_| {});
        let s2 = strict.clone();
        strict.connect_active_notify(move |r| {
            if r.widget_name() == "quiet" {
                return;
            }
            let on = r.is_active();
            let (w2, r2) = (w.clone(), s2.clone());
            let d = adw::AlertDialog::new(
                Some(if on { t("Only verified devices?") } else { t("All devices again?") }),
                Some(if on {
                    t("ChatCtrl will only share message keys with devices their owner has verified, and won't show messages sent from devices that aren't. People who never verified their devices won't be able to read your new messages. ChatCtrl restarts to apply this.")
                } else {
                    t("ChatCtrl will share message keys with all of a person's devices again, and show messages from devices that aren't verified. ChatCtrl restarts to apply this.")
                }),
            );
            d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Restart"))]);
            d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
            d.connect_response(None, move |_, resp| {
                if resp == "ok" {
                    prefs::update(|p| p.verified_devices_only = Some(on));
                    restart(&w2);
                } else {
                    set_quietly(&r2, !on);
                }
            });
            d.present(Some(w.widget()));
        });
        g.add(&strict);
    }
    g.add(&switch_row(t("Private read receipts"), Some(t("Others don't see what you've read; your own devices still do")), Some("object-select-symbolic"), pr.private_read_receipts, |on| {
        prefs::update(|p| p.private_read_receipts = on);
    }));
    g.add(&switch_row(t("Show when I'm typing"), Some(t("Tell the people in a chat when you're typing")), Some("input-keyboard-symbolic"), pr.send_typing, |on| {
        prefs::update(|p| p.send_typing = on);
    }));
    content.append(&g);

    // ---------- Chats
    let g = group(Some(t("Chats")), None);
    let rebind = || {};
    g.add(&switch_row(t("Profile pictures"), Some(t("Next to messages, in direct chats and for your own messages too")), Some("avatar-default-symbolic"), pr.chat_avatars, move |on| {
        prefs::update(|p| p.chat_avatars = on);
        rebind();
    }));
    g.add(&switch_row(t("Seen by"), Some(t("Small pictures under messages showing who has read up to there")), Some("object-select-symbolic"), pr.show_read_receipts, |on| {
        prefs::update(|p| p.show_read_receipts = on);
    }));
    let mut taps: Vec<(String, String)> = ["❤️", "👍", "😂", "🔥", "🎉", "👀"].iter().map(|e| (e.to_string(), e.to_string())).collect();
    taps.push((String::new(), t("Off").to_string()));
    g.add(&choice_row(t("Double-tap to react"), taps, Some(pr.double_tap_reaction.clone()), Some("input-touchpad-symbolic"), |v| {
        prefs::update(|p| p.double_tap_reaction = v);
    }));
    g.add(&switch_row(t("Show room events"), Some(t("Joins, leaves, name changes and other room events in the timeline")), Some("view-reveal-symbolic"), pr.show_state_events, |on| {
        prefs::update(|p| p.show_state_events = on);
    }));
    g.add(&switch_row(t("Enter sends"), Some(t("Send with Enter; Shift+Enter adds a line")), Some("mail-send-symbolic"), pr.send_on_enter, |on| {
        prefs::update(|p| p.send_on_enter = on);
    }));
    {
        let (w, s, c) = (win.clone(), session.clone(), content.clone());
        g.add(&switch_row(t("Link previews"), Some(t("Show previews for links in messages (fetched by your homeserver)")), Some("insert-link-symbolic"), pr.link_previews, move |on| {
            prefs::update(|p| p.link_previews = on);
            fill(&w, &s, &c);
        }));
    }
    if pr.link_previews {
        g.add(&switch_row(t("Link previews in encrypted chats"), Some(t("Your homeserver then learns which links were shared there")), Some("channel-secure-symbolic"), pr.link_previews_encrypted, |on| {
            prefs::update(|p| p.link_previews_encrypted = on);
        }));
    }
    content.append(&g);

    // ---------- Calls
    let g = group(Some(t("Calls")), Some(t("Calls use Element Call, bundled in the app (nothing is loaded from the web), and work with Element X and Element Web. Media goes only to the MatrixRTC service your homeserver announces.")));
    let calls_row = row(t("Calls on your server"), Some(t("Checking…")), Some("call-start-symbolic"));
    g.add(&calls_row);
    {
        let (client, r) = (session.client.clone(), calls_row.clone());
        rt::spawn_local(async move {
            let res = rt::run(async move { call_support(&client).await }).await;
            r.set_subtitle(&match res {
                Ok(Some(host)) => f("Ready: media goes through {host}", &[("host", &host)]),
                Ok(None) => t("Not set up: your homeserver doesn't announce a MatrixRTC (LiveKit) service").to_string(),
                Err(e) => f("Couldn't check whether your server supports calls: {error}", &[("error", &util::humanize(&anyhow::anyhow!(e)))]),
            });
        });
    }
    content.append(&g);

    // ---------- Ignored people
    let ig = group(Some(t("Ignored people")), None);
    ig.set_visible(false);
    content.append(&ig);
    {
        let (client, ig, w) = (session.client.clone(), ig.clone(), win.clone());
        rt::spawn_local(async move {
            let c2 = client.clone();
            let users = match rt::run(async move { whole::ignored(&c2).await }).await {
                Ok(users) => users,
                Err(why) => {
                    ig.add(&row(t("Couldn't load the people you ignore"), Some(&why), Some("dialog-warning-symbolic")));
                    ig.set_visible(true);
                    return;
                }
            };
            for u in users.into_iter().filter_map(|u| matrix_sdk::ruma::OwnedUserId::try_from(u).ok()) {
                let r = row(u.as_str(), Some(t("Tap to unignore")), Some("action-unavailable-symbolic"));
                r.set_activatable(true);
                let (client, w, u2) = (client.clone(), w.clone(), u.clone());
                r.connect_activated(move |r| {
                    let (client, w, u3, r) = (client.clone(), w.clone(), u2.clone(), r.clone());
                    rt::spawn_local(async move {
                        match rt::run(async move { whole::ignore(&client, &u3, false).await }).await {
                            Ok(()) => r.set_visible(false),
                            Err(e) => w.toast(&util::humanize(&e)),
                        }
                    });
                });
                ig.add(&r);
                ig.set_visible(true);
            }
        });
    }

    // ---------- Back up and restore
    let g = group(Some(t("Back up and restore")), Some(t("The file holds ChatCtrl's own settings only: how chats look and behave, and the privacy switches. Nothing about your account is in it: no sign-in, keys, PIN, server names or drafts. The app lock's settings stay out too.")));
    {
        let w = win.clone();
        g.add(&action_row(t("Save settings to a file"), Some(t("A small JSON file in a place you pick")), Some("document-save-symbolic"), move || save_backup(&w)));
        let (w, s, c) = (win.clone(), session.clone(), content.clone());
        g.add(&action_row(t("Restore settings from a file"), Some(t("Shows what will change and asks first")), Some("document-open-symbolic"), move || restore_backup(&w, s.clone(), c.clone())));
    }
    content.append(&g);

    // ---------- Troubleshooting
    let g = group(Some(t("Troubleshooting")), None);
    g.add(&row(t("Matrix SDK version"), Some("matrix-sdk 0.20"), Some("help-about-symbolic")));
    content.append(&g);
    content.append(&para(t("GOOGLE-FREE · TELEMETRY-FREE · ARM64"), &["footer-badges"]));
}

/// What the account has. `None`: not known, then the row does nothing and says `why`.
fn show_mode(r: &adw::ComboRow, mode: Option<Mode>, why: &str) {
    let Some(names) = r.model().and_downcast::<gtk::StringList>() else { return };
    let text = |all: bool| if all { t("All messages") } else { t("Mentions and keywords") };
    r.set_widget_name("quiet");
    // The fourth is there only while the two kinds of chat differ; choosing it does nothing.
    names.splice(3, names.n_items().saturating_sub(3), &[]);
    let said = match mode {
        Some(m) if m.plain == m.encrypted => {
            r.set_selected(if m.plain { 0 } else { 1 });
            text(m.plain).to_string()
        }
        Some(m) => {
            let both = f("Encrypted chats: {encrypted}. Other chats: {plain}", &[("encrypted", &text(m.encrypted)), ("plain", &text(m.plain))]);
            names.append(&both);
            r.set_selected(3);
            both
        }
        None => why.to_string(),
    };
    r.set_subtitle_lines(0);
    r.set_subtitle(&said);
    r.set_sensitive(mode.is_some());
    r.set_widget_name(if mode.is_some() { "" } else { "quiet" });
}

fn set_default_mode(session: &Arc<Session>, dm: bool, m: u8, after: impl Fn(Result<(), String>, bool) + 'static) {
    let client = session.client.clone();
    // On the server "Off" is the same as "Mentions and keywords": reading again would show that one instead.
    rt::spawn_local(async move { after(rt::run(async move { push_rules::set_mode(&client, dm, m == 0).await }).await, m != 2) });
}

fn set_rule(session: &Arc<Session>, rule: PredefinedOverrideRuleId, on: bool, after: impl Fn(Result<(), String>, bool) + 'static) {
    let client = session.client.clone();
    rt::spawn_local(async move { after(rt::run(async move { push_rules::set_switch(&client, rule, on).await }).await, false) });
}

/// The MatrixRTC (LiveKit) service your homeserver announces, as the call engine finds it.
async fn call_support(client: &matrix_sdk::Client) -> Result<Option<String>, String> {
    let Some(server) = client.user_id().map(|u| u.server_name().to_string()) else { return Ok(None) };
    let url = format!("https://{server}/.well-known/matrix/client");
    let http = matrix_sdk::reqwest::Client::builder().referer(false).build().unwrap_or_default();
    let resp = http.get(&url).send().await.map_err(|e| e.to_string())?;
    let json: serde_json::Value = resp.bytes().await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let host = json
        .get("org.matrix.msc4143.rtc_foci")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|f| f.get("livekit_service_url").and_then(|u| u.as_str()))
        .filter_map(|u| url::Url::parse(u).ok().and_then(|u| u.host_str().map(str::to_string)))
        .next();
    if host.is_some() {
        return Ok(host);
    }
    // Newer servers announce it through the transports endpoint (MSC4143).
    let hs = client.homeserver();
    let t_url = format!("{}_matrix/client/unstable/org.matrix.msc4143/rtc/transports", hs);
    let token = client.access_token().unwrap_or_default();
    let resp = http.get(&t_url).bearer_auth(token).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let json: serde_json::Value = resp.bytes().await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    Ok(json
        .get("rtc_transports")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|f| f.get("livekit_service_url").and_then(|u| u.as_str()))
        .filter_map(|u| url::Url::parse(u).ok().and_then(|u| u.host_str().map(str::to_string)))
        .next())
}

/// Delivery: always connected, or instant push through your ntfy server's Matrix gateway.
fn delivery_dialog(win: &Window, session: Arc<Session>, content: gtk::Box) {
    let pr = prefs::load();
    let col = vbox(10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    col.append(&label(t("While ChatCtrl runs in the background it keeps a connection to your homeserver. With ntfy, that connection rests while the window is closed, and your ntfy server wakes ChatCtrl for each new message: a push only carries the room and message IDs, and ChatCtrl fetches and decrypts the message itself."), &["dim-label"]));
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    let on = adw::SwitchRow::builder().title(t("Instant push with ntfy")).active(pr.push_ntfy).build();
    let server = adw::EntryRow::builder().title(t("ntfy server")).text(&pr.ntfy_server).build();
    crate::ui::hint::fits(&server);
    lb.append(&on);
    lb.append(&server);
    col.append(&lb);
    col.append(&label(t("Self-hosted ntfy: its Matrix push gateway (https://your-ntfy/_matrix/push/v1/notify) must be reachable from your homeserver, and the ntfy server needs base-url set. No other gateway is ever used."), &["dim-label", "caption"]));
    let apply = pill(t("Save"), true, |_| {});
    apply.set_halign(gtk::Align::Center);
    col.append(&apply);
    let d = sheet(win.widget(), t("Delivery"), &col);
    let w = win.clone();
    apply.connect_clicked(move |b| {
        let want = on.is_active();
        let srv = server.text().trim().trim_end_matches('/').to_string();
        let srv = if srv.starts_with("http") { srv } else { format!("https://{srv}") };
        b.set_sensitive(false);
        let (w, s, c, d) = (w.clone(), session.clone(), content.clone(), d.clone());
        rt::spawn_local(async move {
            let s2 = s.clone();
            let changed_server = prefs::load().ntfy_server != srv;
            if changed_server && prefs::load().push_ntfy {
                rt::run(crate::notify::push::disable(s2.clone())).await;
            }
            prefs::update(|p| p.ntfy_server = srv.clone());
            let res = if want { rt::run(crate::notify::push::enable(s2)).await } else {
                rt::run(crate::notify::push::disable(s2)).await;
                Ok(())
            };
            d.close();
            if let Err(e) = res {
                w.toast(&f("Push couldn't be set up: {error}", &[("error", &format!("{e:#}"))]));
            }
            fill(&w, &s, &c);
        });
    });
}

thread_local! {
    /// The fingerprint row that shows now: this page is filled again after every change.
    static FP_ROW: std::cell::RefCell<gtk::glib::WeakRef<adw::SwitchRow>> = std::cell::RefCell::new(gtk::glib::WeakRef::new());
}

fn sync_fp_row() {
    if let Some(r) = FP_ROW.with(|r| r.borrow().upgrade()) {
        r.set_active(prefs::load().app_lock_fingerprint);
    }
}

fn save_backup(win: &Window) {
    let dialog = gtk::FileDialog::builder().initial_name("chatctrl-settings.json").modal(true).build();
    let w = win.clone();
    crate::data::away::expect_return();
    dialog.save(Some(win.widget()), gio::Cancellable::NONE, move |r| {
        let Ok(file) = r else { return };
        let json = backup::export(&prefs::load());
        let ok = file.path().is_some_and(|p| crate::data::save_as::write(&p, json.as_bytes()).is_ok());
        w.toast(if ok { t("Settings saved") } else { t("Couldn't save the file") });
    });
}

fn restore_backup(win: &Window, session: Arc<Session>, content: gtk::Box) {
    let dialog = gtk::FileDialog::builder().modal(true).build();
    let w = win.clone();
    crate::data::away::expect_return();
    dialog.open(Some(win.widget()), gio::Cancellable::NONE, move |r| {
        let Ok(file) = r else { return };
        let text = file.path().and_then(|p| {
            let m = std::fs::metadata(&p).ok()?;
            (m.len() as usize <= backup::MAX_BYTES).then(|| std::fs::read_to_string(p).ok()).flatten()
        });
        let parsed = match text {
            Some(t) => backup::parse(&t),
            None => Err(backup::BackupError::NotSettings),
        };
        let file_settings = match parsed {
            Ok(s) => s,
            Err(backup::BackupError::Newer) => {
                w.toast(t("That file was made by a newer ChatCtrl. Update the app first."));
                return;
            }
            Err(_) => {
                w.toast(t("That isn't a ChatCtrl settings file"));
                return;
            }
        };
        let changes = backup::changes(&prefs::load(), &file_settings);
        if changes.is_empty() {
            w.toast(t("Nothing to change: your settings already match the file"));
            return;
        }
        let lines: Vec<String> = changes.iter().map(|c| f("{setting}: {from} → {to}", &[("setting", &setting_name(&c.key)), ("from", &shown(&c.key, &c.from)), ("to", &shown(&c.key, &c.to))])).collect();
        let (w2, s, c) = (w.clone(), session.clone(), content.clone());
        confirm(w.widget(), t("Restore these settings?"), &f("These settings will be replaced:\n\n{list}\n\nPrivacy switches are only ever changed to the more private side.", &[("list", &lines.join("\n"))]), t("Restore"), false, move || {
            backup::apply(&changes);
            w2.toast(t("Settings restored"));
            fill(&w2, &s, &c);
        });
    });
}

fn setting_name(key: &str) -> String {
    match key {
        backup::BUBBLE_STYLE => t("Chat bubbles"),
        backup::CHAT_AVATARS => t("Profile pictures"),
        backup::DOUBLE_TAP => t("Double-tap to react"),
        backup::SHOW_READ_RECEIPTS => t("Seen by"),
        backup::SHOW_ROOM_EVENTS => t("Show room events"),
        backup::SEND_ON_ENTER => t("Enter sends"),
        backup::LINK_PREVIEWS => t("Link previews"),
        backup::LINK_PREVIEWS_ENCRYPTED => t("Link previews in encrypted chats"),
        backup::PRIVATE_READ_RECEIPTS => t("Private read receipts"),
        _ => t("Show when I'm typing"),
    }
    .to_string()
}

fn shown(key: &str, value: &str) -> String {
    match key {
        backup::BUBBLE_STYLE => bubble_name(value).0.to_string(),
        backup::DOUBLE_TAP => if value.is_empty() { t("off").to_string() } else { value.to_string() },
        _ => if value == "true" { t("on").to_string() } else { t("off").to_string() },
    }
}

/// The chat bubble designs, each previewed with two sample messages.
pub fn bubble_picker(win: &Window, row: Option<adw::ActionRow>) {
    let col = vbox(10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    let current = prefs::load().bubble_style;
    let d_cell: Rc<std::cell::RefCell<Option<adw::Dialog>>> = Default::default();
    for style in BUBBLE_STYLES {
        let (name, desc) = bubble_name(style);
        let card = vbox(6);
        card.add_css_class("card");
        card.add_css_class("bubble-sample");
        if style == current {
            card.add_css_class("selected");
        }
        let head = hbox(8);
        let tl = vbox(0);
        tl.set_hexpand(true);
        tl.append(&label(name, &["heading"]));
        tl.append(&label(desc, &["caption", "dim-label"]));
        head.append(&tl);
        if style == current {
            head.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        }
        card.append(&head);
        let flat = style == "FLAT";
        for (who, text, own) in [(t("Ana"), t("Are we still on for tonight? 🍕"), false), (t("Me"), t("Yes! See you at 8"), true)] {
            let row = hbox(6);
            let b = vbox(2);
            b.add_css_class("bubble");
            b.add_css_class(&format!("bubble-{}", style.to_lowercase()));
            if own && !flat {
                b.add_css_class("own");
                row.set_halign(gtk::Align::End);
            }
            if flat || !own {
                b.append(&gtk::Label::builder().label(if flat && own { t("You") } else { who }).xalign(0.0).css_classes(["sender"]).build());
            }
            b.append(&gtk::Label::builder().label(text).xalign(0.0).wrap(true).build());
            row.append(&b);
            card.append(&row);
        }
        let btn = gtk::Button::builder().child(&card).css_classes(["flat", "bubble-choice"]).build();
        let (dc, w, row) = (d_cell.clone(), win.clone(), row.clone());
        btn.connect_clicked(move |_| {
            prefs::update(|p| p.bubble_style = style.to_string());
            if let Some(r) = &row {
                let (n, d) = bubble_name(style);
                r.set_subtitle(&glib::markup_escape_text(&format!("{n} · {d}")));
            }
            if let Some(d) = dc.borrow().as_ref() {
                d.close();
            }
            w.toast(t("Chat bubbles changed"));
        });
        col.append(&btn);
    }
    d_cell.replace(Some(sheet(win.widget(), t("Chat bubbles"), &col)));
}

#[allow(dead_code)]
fn _unused(_: glib::Bytes) {}
