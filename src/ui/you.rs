// SPDX-License-Identifier: GPL-3.0-only
//! The You page (YouScreen.kt): who you're signed in as, your account, Settings, Sign out and
//! About. Opened from your profile picture at the top right of Chats and Explore.

use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};
use matrix_sdk::encryption::recovery::RecoveryState;

use crate::i18n::{f, t};
use crate::matrix::session::{self, Session};
use crate::rt;
use crate::ui::{avatar, util, widgets::*, window::Window};

const SPONSOR_URL: &str = "https://github.com/sponsors/VoidedKN0X";
const REPO_URL: &str = "https://github.com/VoidedKN0X/ChatCtrl-Linux";
const ISSUES_URL: &str = "https://github.com/VoidedKN0X/ChatCtrl-Linux/issues";
const LICENCE_URL: &str = "https://www.gnu.org/licenses/gpl-3.0.html";

/// Picks a picture from the phone; [on] gets its bytes (location data removed) and type.
pub fn pick_picture(win: &Window, on: impl Fn(Vec<u8>, String) + 'static) {
    let dialog = gtk::FileDialog::builder().modal(true).build();
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    let f = gtk::FileFilter::new();
    f.add_mime_type("image/*");
    filters.append(&f);
    dialog.set_filters(Some(&filters));
    crate::data::away::expect_return();
    dialog.open(Some(win.widget()), gio::Cancellable::NONE, move |r| {
        let Ok(file) = r else { return };
        let Some(path) = file.path() else { return };
        let Ok(data) = std::fs::read(&path) else { return };
        let (ct, _) = gio::content_type_guess(Some(&path), Some(&data[..data.len().min(4096)]));
        let mime = gio::content_type_get_mime_type(&ct).map(|m| m.to_string()).unwrap_or_else(|| "image/jpeg".into());
        let data = crate::matrix::exif::strip(&data).unwrap_or(data);
        on(data, mime);
    });
}

/// CHATCTRL_PAGE: opens a screen directly (for checking screens on a device).
pub fn open_named(win: &Window, session: Arc<Session>, name: &str) {
    match name {
        "you" => win.push(&page(win, session)),
        "settings" => win.push(&crate::ui::settings::page(win, session)),
        "security" => crate::ui::security::open(win, session),
        "devices" => crate::ui::devices::open(win, session),
        "link" => crate::ui::link_device::open(win, session),
        "new-chat" => win.push(&crate::ui::new_chat::page(win, session)),
        "lock-setup" => crate::ui::lock::enable(win, || {}),
        "bubbles" => crate::ui::settings::bubble_picker(win, None),
        "profile" => {
            if let Some(u) = session.client.user_id().map(|u| u.to_owned()) {
                crate::ui::room::details::user_page(win, session, u, None);
            }
        }
        other if other.starts_with("room:") => win.open_room_at(&other[5..], None),
        _ => {}
    }
}

pub fn page(win: &Window, session: Arc<Session>) -> adw::NavigationPage {
    let content = column();

    // The Ctrl profile header: picture (tap to change), name, Matrix ID and server.
    let head = hbox(16);
    head.set_margin_top(8);
    head.set_margin_bottom(8);
    let av = adw::Avatar::new(68, Some(&session.user_id()), true);
    av.add_css_class("profile-tile");
    let av_button = gtk::Button::builder().child(&av).css_classes(["flat", "avatar-button"]).tooltip_text(t("Change profile picture")).build();
    head.append(&av_button);
    let names = vbox(4);
    names.set_valign(gtk::Align::Center);
    let name_l = label(&session.user_id(), &["title-2"]);
    names.append(&name_l);
    let server = session.client.homeserver().host_str().unwrap_or_default().to_string();
    let mut ids = vec![session.user_id()];
    if !session.user_id().ends_with(&format!(":{server}")) {
        ids.push(server.clone());
    }
    names.append(&label(&ids.join("  ·  "), &["dim-label", "monospace", "caption"]));
    head.append(&names);
    content.append(&head);
    let display_name = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let load_profile = {
        let (av, name_l, client, dn) = (av.clone(), name_l.clone(), session.client.clone(), display_name.clone());
        move || {
            let (av, name_l, client, dn) = (av.clone(), name_l.clone(), client.clone(), dn.clone());
            rt::spawn_local(async move {
                let c2 = client.clone();
                if let Some(p) = rt::run(async move { c2.account().fetch_user_profile().await.ok() }).await {
                    if let Some(n) = p.get_static::<matrix_sdk::ruma::profile::DisplayName>().ok().flatten() {
                        av.set_text(Some(&n));
                        name_l.set_label(&n);
                        dn.replace(n);
                    }
                    avatar::set(&av, &client, p.get_static::<matrix_sdk::ruma::profile::AvatarUrl>().ok().flatten());
                }
            });
        }
    };
    load_profile();
    {
        let (w, s, lp) = (win.clone(), session.clone(), load_profile.clone());
        av_button.connect_clicked(move |_| {
            let (w2, s2, lp) = (w.clone(), s.clone(), lp.clone());
            pick_picture(&w, move |data, mime| {
                let (w3, s3, lp) = (w2.clone(), s2.clone(), lp.clone());
                rt::spawn_local(async move {
                    let res = rt::run(async move {
                        let m: mime::Mime = mime.parse()?;
                        s3.client.account().upload_avatar(&m, data).await?;
                        anyhow::Ok(())
                    })
                    .await;
                    match res {
                        Ok(()) => lp(),
                        Err(e) => w3.toast(&util::humanize(&e)),
                    }
                });
            });
        });
    }

    let account = group(Some(t("Account")), None);
    let name_row = nav_row(t("Display name"), Some(t("Not set")), Some("document-edit-symbolic"), || {});
    {
        let (nr, dn, tries) = (name_row.downgrade(), display_name.clone(), std::cell::Cell::new(0u32));
        glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            // The screen closed, or no name came within a minute (none set): stop looking.
            tries.set(tries.get() + 1);
            let Some(nr) = nr.upgrade().filter(|_| tries.get() <= 120) else { return glib::ControlFlow::Break };
            if !dn.borrow().is_empty() {
                nr.set_subtitle(&dn.borrow());
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        let (w, s, dn, lp, nr2) = (win.clone(), session.clone(), display_name.clone(), load_profile.clone(), name_row.clone());
        name_row.connect_activated(move |_| {
            let (w2, s2, lp, nr3) = (w.clone(), s.clone(), lp.clone(), nr2.clone());
            text_input(w.widget(), t("Display name"), &dn.borrow(), None, t("Save"), false, move |v| {
                let (w3, s3, lp, nr4) = (w2.clone(), s2.clone(), lp.clone(), nr3.clone());
                let v = v.trim().to_string();
                rt::spawn_local(async move {
                    let v2 = v.clone();
                    match rt::run(async move { s3.client.account().set_display_name(Some(&v2)).await }).await {
                        Ok(()) => {
                            nr4.set_subtitle(&v);
                            lp();
                        }
                        Err(e) => w3.toast(&util::humanize(&e.into())),
                    }
                });
            });
        });
    }
    account.add(&name_row);
    {
        let (w, s) = (win.clone(), session.clone());
        account.add(&nav_row(t("Your profile"), Some(t("How others see you")), Some("avatar-default-symbolic"), move || {
            if let Some(u) = s.client.user_id().map(|u| u.to_owned()) {
                crate::ui::room::details::user_page(&w, s.clone(), u, None);
            }
        }));
    }
    let recovery = session.client.encryption().recovery().state();
    {
        let (w, s) = (win.clone(), session.clone());
        let sub = match recovery {
            RecoveryState::Enabled => t("Recovery is on"),
            RecoveryState::Disabled => t("Set up recovery to protect your messages"),
            RecoveryState::Incomplete => t("Enter your recovery key"),
            RecoveryState::Unknown => t("Verification, recovery key, key backup"),
        };
        account.add(&nav_row(t("Security and recovery"), Some(sub), Some("security-high-symbolic"), move || crate::ui::security::open(&w, s.clone())));
    }
    {
        let (w, s) = (win.clone(), session.clone());
        account.add(&nav_row(t("Devices"), Some(t("Phones and computers signed in to your account")), Some("computer-symbolic"), move || crate::ui::devices::open(&w, s.clone())));
    }
    let manage = nav_row(t("Manage account"), Some(t("Password, email and sign-in, on your server's account page")), Some("web-browser-symbolic"), || {});
    manage.set_visible(false);
    account.add(&manage);
    {
        let (client, m) = (session.client.clone(), manage.clone());
        rt::spawn_local(async move {
            let url = rt::run(async move { crate::ui::devices::account_page(&client, None).await }).await;
            if let Some(u) = url {
                m.set_visible(true);
                m.connect_activated(move |_| {
                    crate::data::away::expect_return();
                    util::open_uri(u.clone());
                });
            }
        });
    }
    {
        let (w, url) = (win.clone(), session.client.homeserver().to_string());
        let hs = action_row(t("Homeserver"), Some(&url.clone()), Some("network-server-symbolic"), move || {
            copy(&url);
            w.toast(t("Homeserver address copied"));
        });
        if session.client.homeserver().scheme() == "http" {
            // (Large text: beside the row's name it left that no room, so it goes under the address.)
            if gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 98304 * 5 / 4) {
                let url = glib::markup_escape_text(session.client.homeserver().as_str());
                hs.set_subtitle(&format!("{url}\n<b>{}</b>", glib::markup_escape_text(t("Not encrypted"))));
            } else {
                hs.add_suffix(&gtk::Label::builder().label(t("Not encrypted")).css_classes(["caption", "error"]).build());
            }
        }
        account.add(&hs);
    }
    content.append(&account);

    let g = group(None, None);
    {
        let (w, s) = (win.clone(), session.clone());
        g.add(&nav_row(t("Settings"), Some(t("Appearance, notifications, privacy, chats and more")), Some("emblem-system-symbolic"), move || w.push(&crate::ui::settings::page(&w, s.clone()))));
    }
    g.add(&action_row(t("Quit ChatCtrl"), Some(t("Stops notifications until you open ChatCtrl again")), Some("application-exit-symbolic"), {
        let w = win.clone();
        move || {
            let _ = w.app().activate_action("quit", None);
        }
    }));
    {
        let (w, s) = (win.clone(), session.clone());
        g.add(&danger_row(t("Sign out"), None, "system-log-out-symbolic", move || confirm_sign_out(&w, s.clone())));
    }
    content.append(&g);

    let about = group(Some(t("About")), None);
    about.add(&nav_row(t("Report a bug"), Some(t("Found a problem or have an idea? Open an issue on GitHub")), Some("dialog-warning-symbolic"), || util::open_uri(ISSUES_URL.into())));
    about.add(&nav_row(t("Source code"), Some("github.com/VoidedKN0X/ChatCtrl-Linux"), Some("text-x-generic-symbolic"), || util::open_uri(REPO_URL.into())));
    about.add(&nav_row(t("Licence"), Some(t("GNU General Public License v3.0")), Some("folder-documents-symbolic"), || util::open_uri(LICENCE_URL.into())));
    content.append(&about);
    let support = gtk::Button::builder().css_classes(["suggested-action", "support-button"]).build();
    support.set_child(Some(&adw::ButtonContent::builder().icon_name("emote-love-symbolic").label(t("Support ChatCtrl")).build()));
    crate::ui::fit::button(&support);
    support.connect_clicked(|_| util::open_uri(SPONSOR_URL.into()));
    content.append(&support);
    content.append(&para(t("ChatCtrl is free and open source. Sponsor development on GitHub"), &["dim-label", "caption"]));
    content.append(&para(t("GOOGLE-FREE · TELEMETRY-FREE · ARM64"), &["footer-badges"]));
    content.append(&para(&f("ChatCtrl {version} · VKNXWorks", &[("version", &concat!(env!("CARGO_PKG_VERSION"), " (Linux)"))]), &["dim-label", "caption"]));

    let (p, _, _) = crate::ui::widgets::page(t("You"), &scrolled(&content));
    p
}

fn confirm_sign_out(win: &Window, session: Arc<Session>) {
    let backed_up = matches!(session.client.encryption().recovery().state(), RecoveryState::Enabled);
    let body = if backed_up {
        t("Your keys are backed up. You'll need your recovery key or another device to read encrypted messages when you sign in again.")
    } else {
        t("Recovery isn't set up. If this is your only device, you'll lose access to your encrypted messages.")
    };
    let w = win.clone();
    rt::spawn_local(async move {
        // (No answer: signing out says it, as it needs the keyring too.)
        let older = rt::run(crate::data::session_store::has_unreadable()).await.unwrap_or(false);
        let body = if older {
            format!("{body}\n\n{}", t("An earlier sign-in that couldn't be read is still kept on this phone, because it may hold the only key to older messages."))
        } else {
            body.to_string()
        };
        let d = adw::AlertDialog::new(Some(t("Sign out?")), Some(&body));
        let too = older.then(|| {
            let label = gtk::Label::builder().label(t("Delete it as well. Older messages may then never be readable again.")).wrap(true).xalign(0.).build();
            let c = gtk::CheckButton::builder().child(&label).build();
            d.set_extra_child(Some(&c));
            c
        });
        d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Sign out"))]);
        d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
        d.set_default_response(Some("cancel"));
        let w2 = w.clone();
        d.connect_response(Some("ok"), move |_, _| {
            let (w, session, older) = (w2.clone(), session.clone(), too.as_ref().is_some_and(|c| c.is_active()));
            w.toast(t("Signing out…"));
            rt::spawn_local(async move {
                if let Err(e) = rt::run(session::sign_out(session, older)).await {
                    w.toast(&util::humanize(&e));
                }
                w.signed_out();
            });
        });
        d.present(Some(w.widget()));
        auto_respond(&d);
    });
}
