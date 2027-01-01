// SPDX-License-Identifier: GPL-3.0-only
//! Security and recovery (SecurityScreens.kt): whether this device is verified, setting up,
//! changing and turning off key storage with a recovery key, entering the key, resetting your
//! identity as a last resort, this session's ID and key; and verifying another person.

use crate::ui::util::Said;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use futures_util::StreamExt;
use matrix_sdk::encryption::recovery::RecoveryState;
use matrix_sdk::encryption::verification::{SasState, SasVerification, VerificationRequestState};
use matrix_sdk::encryption::{CrossSigningResetAuthType, VerificationState};
use matrix_sdk::ruma::api::client::uiaa::{AuthData, MatrixUserIdentifier, Password, UserIdentifier};
use matrix_sdk::ruma::OwnedUserId;

use crate::i18n::{f, t};
use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{util, widgets::*, window::Window};

pub fn open(win: &Window, session: Arc<Session>) {
    let content = column();
    let (page, _, _) = page(t("Security & recovery"), &scrolled(&content));
    fill(win, &session, &content);
    // Follow recovery and verification changes while open.
    let (w, s, c) = (win.clone(), session.clone(), content.clone());
    let enc = session.client.encryption();
    let g = rt::forward(move || enc.recovery().state_stream().map(|_| ()), move |_| fill(&w, &s, &c));
    let g = Rc::new(RefCell::new(Some(g)));
    page.connect_unrealize(move |_| {
        g.borrow_mut().take();
    });
    win.push(&page);
}

fn fill(win: &Window, session: &Arc<Session>, content: &gtk::Box) {
    clear(content);
    let enc = session.client.encryption();
    let verification = enc.verification_state().get();
    let recovery = enc.recovery().state();
    let verified = verification == VerificationState::Verified;
    let card = hbox(12);
    card.add_css_class("card");
    card.add_css_class(if verified { "status-ok" } else { "status-warn" });
    let icon = gtk::Image::builder().icon_name(if verified { "object-select-symbolic" } else { "dialog-warning-symbolic" }).pixel_size(24).build();
    card.append(&icon);
    let col = vbox(2);
    col.append(&label(
        match verification {
            VerificationState::Verified => t("This device is verified"),
            VerificationState::Unverified => t("This device isn't verified"),
            VerificationState::Unknown => t("Checking this device…"),
        },
        &["heading"],
    ));
    col.append(&label(if verified { t("It can read your encrypted messages and others can trust it.") } else { t("Verify it to read your encrypted history and so others can trust messages from it.") }, &["caption"]));
    card.append(&col);
    content.append(&card);

    if verification == VerificationState::Unverified {
        let g = group(Some(t("Verify this device")), None);
        let w = win.clone();
        g.add(&nav_row(t("Use another device"), Some(t("Compare emojis with a signed-in Element app")), Some("phone-symbolic"), move || w.push(&crate::ui::verify::other_device_page(&w))));
        let (w, s) = (win.clone(), session.clone());
        g.add(&action_row(t("Enter recovery key"), Some(t("The key you saved when you set up recovery")), Some("key-symbolic"), move || enter_key(&w, s.clone())));
        let (w, s) = (win.clone(), session.clone());
        g.add(&danger_row(t("Can't confirm? Reset your identity"), Some(t("Last resort: starts fresh. You'll lose access to old encrypted messages and contacts will need to verify you again.")), "view-refresh-symbolic", move || reset_identity(&w, s.clone())));
        content.append(&g);
    }

    let g = group(Some(t("Recovery")), None);
    let storage = match recovery {
        RecoveryState::Enabled => t("On. Your message keys are backed up and protected by your recovery key."),
        RecoveryState::Incomplete => t("Set up, but this device doesn't have the key yet. Enter your recovery key."),
        RecoveryState::Disabled => t("Off. Set up recovery so you don't lose messages if you lose your devices."),
        RecoveryState::Unknown => t("Checking…"),
    };
    g.add(&row(t("Key storage"), Some(storage), Some(if recovery == RecoveryState::Enabled { "object-select-symbolic" } else { "dialog-warning-symbolic" })));
    match recovery {
        RecoveryState::Disabled => {
            let (w, s) = (win.clone(), session.clone());
            g.add(&action_row(t("Set up recovery"), Some(t("Creates a recovery key and backs up your keys")), Some("key-symbolic"), move || {
                let s2 = s.clone();
                busy(&w, move || {
                    let s3 = s2.clone();
                    async move { s3.client.encryption().recovery().enable().await.map(Some).map_err(anyhow::Error::from) }
                });
            }));
        }
        RecoveryState::Incomplete => {
            let (w, s) = (win.clone(), session.clone());
            g.add(&action_row(t("Enter recovery key"), None, Some("key-symbolic"), move || enter_key(&w, s.clone())));
        }
        RecoveryState::Enabled => {
            let (w, s) = (win.clone(), session.clone());
            g.add(&action_row(t("Change recovery key"), Some(t("Get a new key; the old one stops working")), Some("dialog-password-symbolic"), move || {
                let s2 = s.clone();
                busy(&w, move || {
                    let s3 = s2.clone();
                    async move { s3.client.encryption().recovery().reset_key().await.map(Some).map_err(anyhow::Error::from) }
                });
            }));
            let (w, s) = (win.clone(), session.clone());
            g.add(&danger_row(t("Turn off key storage"), None, "edit-delete-symbolic", move || {
                let (w2, s2) = (w.clone(), s.clone());
                confirm(w.widget(), t("Turn off key storage?"), t("Your keys will be deleted from the server. You may lose access to encrypted messages if you sign out everywhere."), t("Turn off"), true, move || {
                    let s3 = s2.clone();
                    busy(&w2, move || {
                        let s4 = s3.clone();
                        async move { s4.client.encryption().recovery().disable().await.map(|_| None).map_err(anyhow::Error::from) }
                    });
                });
            }));
        }
        RecoveryState::Unknown => {}
    }
    content.append(&g);

    let dev = group(Some(t("This device")), None);
    let device_id = session.client.device_id().map(|d| d.to_string()).unwrap_or_default();
    {
        let (w, d) = (win.clone(), device_id.clone());
        dev.add(&action_row(t("Session ID"), Some(&device_id), Some("auth-fingerprint-symbolic"), move || {
            copy(&d);
            w.toast(t("Copied"));
        }));
    }
    let key_row = action_row(t("Session key"), Some("…"), Some("key-symbolic"), || {});
    dev.add(&key_row);
    {
        let (client, kr, w) = (session.client.clone(), key_row.clone(), win.clone());
        rt::spawn_local(async move {
            if let Some(k) = rt::run(async move { client.encryption().ed25519_key().await }).await {
                let grouped: Vec<String> = k.chars().collect::<Vec<_>>().chunks(4).map(|c| c.iter().collect()).collect();
                kr.set_subtitle(&grouped.join(" "));
                kr.connect_activated(move |_| {
                    copy(&k);
                    w.toast(t("Copied"));
                });
            }
        });
    }
    content.append(&dev);
}

/// Runs a recovery change with a "Working…" toast; shows the new recovery key when there is one.
fn busy<F, Fut>(win: &Window, f: F)
where
    F: FnOnce() -> Fut + 'static,
    Fut: std::future::Future<Output = anyhow::Result<Option<String>>> + Send + 'static,
{
    win.toast(t("Working…"));
    let w = win.clone();
    rt::spawn_local(async move {
        match rt::run(f()).await {
            Ok(Some(key)) => show_key(&w, &key),
            Ok(None) => {}
            Err(e) => w.toast(&util::humanize(&e)),
        }
    });
}

/// "Save your recovery key": shown once, with Copy.
pub fn show_key(win: &Window, key: &str) {
    let d = adw::AlertDialog::new(Some(t("Save your recovery key")), Some(t("Store it somewhere safe, like a password manager. You'll need it to read your encrypted messages on a new device.")));
    let l = gtk::Label::builder().label(key).selectable(true).wrap(true).css_classes(["monospace", "card", "key-box"]).build();
    d.set_extra_child(Some(&l));
    d.add_responses(&[("copy", t("Copy")), ("done", t("I've saved it"))]);
    d.set_response_appearance("done", adw::ResponseAppearance::Suggested);
    d.set_close_response("done");
    let (k, w) = (key.to_string(), win.clone());
    d.connect_response(None, move |d, r| {
        if r == "copy" {
            crate::ui::widgets::copy_secret(&k);
            w.toast(t("Copied. It leaves the clipboard after a minute."));
            d.present(Some(w.widget()));
        }
    });
    d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
    d.present(Some(win.widget()));
}

pub fn enter_key(win: &Window, session: Arc<Session>) {
    let d = adw::AlertDialog::new(Some(t("Enter recovery key")), None);
    let e = gtk::PasswordEntry::builder().placeholder_text(t("Recovery key or passphrase")).show_peek_icon(true).activates_default(true).build();
    crate::ui::hint::fits(&e);
    d.set_extra_child(Some(&e));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Confirm"))]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    let w = win.clone();
    d.connect_response(None, move |_, r| {
        if r != "ok" {
            return;
        }
        let key = e.text().trim().to_string();
        if key.is_empty() {
            return;
        }
        let (w, client) = (w.clone(), session.client.clone());
        w.toast(t("Working…"));
        rt::spawn_local(async move {
            let k2 = key.clone();
            match rt::run(async move { crate::matrix::verification::recover(&client, k2).await }).await {
                Ok(()) => w.toast(t("Recovered. Your messages will decrypt shortly.")),
                Err(e) => w.toast(&util::humanize(&e).replace(&key, "…")),
            }
        });
    });
    d.present(Some(win.widget()));
}

fn reset_identity(win: &Window, session: Arc<Session>) {
    let w = win.clone();
    confirm(win.widget(), t("Reset your identity?"), t("Only do this if you have no other signed-in device and no recovery key. Old encrypted messages may become unreadable and people will need to verify you again."), t("Continue"), true, move || {
        let (w, s) = (w.clone(), session.clone());
        rt::spawn_local(async move {
            let client = s.client.clone();
            let handle = rt::run(async move { client.encryption().recovery().reset_identity().await }).await;
            let handle = match handle {
                Ok(None) => {
                    w.toast(t("Your identity was reset."));
                    return;
                }
                Ok(Some(h)) => Arc::new(h),
                Err(e) => {
                    w.toast(&util::humanize(&e.into()));
                    return;
                }
            };
            let oauth_url = match handle.auth_type() {
                CrossSigningResetAuthType::OAuth(o) => Some(o.approval_url.to_string()),
                _ => None,
            };
            let d = adw::AlertDialog::new(Some(t("Confirm reset")), None);
            let pw = gtk::PasswordEntry::builder().placeholder_text(t("Password")).show_peek_icon(true).build();
            crate::ui::hint::fits(&pw);
            if let Some(url) = &oauth_url {
                d.set_body(t("Approve the reset on your server's page that just opened, then come back and tap Done."));
                crate::data::away::expect_return();
                util::open_uri(url.clone());
                d.add_responses(&[("cancel", t("Cancel")), ("again", t("Open the page again")), ("ok", t("Done"))]);
            } else {
                d.set_body(t("Enter your account password to confirm."));
                d.set_extra_child(Some(&pw));
                d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Reset"))]);
            }
            d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
            d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
            let (w2, user) = (w.clone(), s.user_id());
            d.connect_response(None, move |d, r| {
                let h = handle.clone();
                match r {
                    "again" => {
                        if let Some(u) = &oauth_url {
                            util::open_uri(u.clone());
                        }
                        d.present(Some(w2.widget()));
                    }
                    "ok" => {
                        let auth = if oauth_url.is_some() {
                            AuthData::OAuth(matrix_sdk::ruma::api::client::uiaa::OAuth::new())
                        } else {
                            let mut p = Password::new(UserIdentifier::Matrix(MatrixUserIdentifier::new(user.clone())), pw.text().to_string());
                            if let CrossSigningResetAuthType::Uiaa(u) = h.auth_type() {
                                p.session = u.auth_info().session.clone();
                            }
                            AuthData::Password(p)
                        };
                        let w3 = w2.clone();
                        rt::spawn_local(async move {
                            match rt::run(async move { h.reset(auth).await }).await {
                                Ok(()) => w3.toast(t("Identity reset. Set up recovery again to keep your keys safe.")),
                                Err(e) => w3.toast(&util::humanize(&e.into())),
                            }
                        });
                    }
                    _ => {
                        rt::rt().spawn(async move { h.cancel().await });
                    }
                }
            });
            d.present(Some(w.widget()));
        });
    });
}

// ---- verifying someone else

/// Waits until [sas] shows its emoji (accepting it when the other side started it).
async fn emoji_ready(sas: SasVerification) -> anyhow::Result<SasVerification> {
    if !sas.we_started() {
        sas.accept().await?;
    }
    let mut changes = sas.changes();
    loop {
        match sas.state() {
            SasState::KeysExchanged { .. } | SasState::Done { .. } => return Ok(sas),
            SasState::Cancelled(info) => anyhow::bail!(crate::matrix::verification::cancelled(&info)),
            _ => {}
        }
        if changes.next().await.is_none() {
            anyhow::bail!(Said::t("The verification ended before it was finished. Try again."));
        }
    }
}

/// The emoji page for a verification in progress (another person, or an incoming request).
pub fn emoji_page(win: &Window, title: &str, waiting: &str, started: impl std::future::Future<Output = anyhow::Result<SasVerification>> + Send + 'static, done_text: &str) {
    let stack = gtk::Stack::new();
    let wait = centred();
    wait.append(&crate::ui::widgets::spinner());
    wait.append(&para(waiting, &[]));
    stack.add_named(&wait, Some("waiting"));
    let compare = centred();
    compare.append(&para(t("Do these match on the other device?"), &["title-3"]));
    compare.append(&para(t("Compare the emojis in the same order."), &["dim-label"]));
    let grid = gtk::FlowBox::builder().max_children_per_line(4).min_children_per_line(4).selection_mode(gtk::SelectionMode::None).homogeneous(true).build();
    compare.append(&grid);
    let yes = pill(t("They match"), true, |_| {});
    let no = pill(t("They don't match"), false, |_| {});
    no.add_css_class("destructive-action");
    compare.append(&yes);
    compare.append(&no);
    stack.add_named(&compare, Some("compare"));
    let done = centred();
    done.append(&gtk::Image::builder().icon_name("object-select-symbolic").pixel_size(72).css_classes(["accent"]).build());
    done.append(&para(done_text, &["title-2"]));
    stack.add_named(&done, Some("done"));
    let (page, _, _) = page(title, &stack);
    win.push(&page);
    let sas_cell: Rc<RefCell<Option<SasVerification>>> = Default::default();
    {
        let (w, stack, grid, sc, p) = (win.clone(), stack.clone(), grid.clone(), sas_cell.clone(), page.clone());
        rt::spawn_local(async move {
            match rt::run(async move { emoji_ready(started.await?).await }).await {
                Ok(sas) => {
                    if let Some(emoji) = sas.emoji() {
                        for e in emoji {
                            let cell = vbox(2);
                            cell.append(&gtk::Label::builder().label(e.symbol).css_classes(["sas-emoji"]).build());
                            cell.append(&gtk::Label::builder().label(e.description).css_classes(["sas-name"]).build());
                            grid.insert(&cell, -1);
                        }
                    } else if let Some(d) = sas.decimals() {
                        grid.insert(&gtk::Label::builder().label(format!("{} {} {}", d.0, d.1, d.2)).css_classes(["title-1", "monospace"]).build(), -1);
                    }
                    sc.replace(Some(sas));
                    stack.set_visible_child_name("compare");
                }
                Err(e) => {
                    w.toast(&f("Verification failed: {error}", &[("error", &util::humanize(&e))]));
                    w.close_page(&p);
                }
            }
        });
    }
    {
        let (w, sc, stack, p) = (win.clone(), sas_cell.clone(), stack.clone(), page.clone());
        yes.connect_clicked(move |b| {
            let Some(sas) = sc.borrow_mut().take() else { return };
            b.set_sensitive(false);
            stack.set_visible_child_name("waiting");
            let (w, stack, p) = (w.clone(), stack.clone(), p.clone());
            rt::spawn_local(async move {
                match rt::run(crate::matrix::verification::confirm(sas)).await {
                    Ok(()) => stack.set_visible_child_name("done"),
                    Err(e) => {
                        w.toast(&util::humanize(&e));
                        w.close_page(&p);
                    }
                }
            });
        });
    }
    {
        let (w, p) = (win.clone(), page.clone());
        no.connect_clicked(move |_| {
            if let Some(sas) = sas_cell.borrow_mut().take() {
                rt::rt().spawn(async move {
                    let _ = sas.mismatch().await;
                });
            }
            w.toast(t("Verification was cancelled."));
            w.close_page(&p);
        });
    }
}

/// "Verify {name}": a verification request to another person, then emoji.
pub fn verify_user(win: &Window, session: Arc<Session>, uid: OwnedUserId) {
    let client = session.client.clone();
    let started = async move {
        // (Not known on this device before something was sent to them: then the server is asked.)
        let identity = match client.encryption().get_user_identity(&uid).await? {
            Some(i) => i,
            None => client.encryption().request_user_identity(&uid).await?.ok_or_else(|| Said::t("They haven't set up encryption yet"))?,
        };
        let request = identity.request_verification().await?;
        let mut changes = request.changes();
        loop {
            match request.state() {
                VerificationRequestState::Ready { .. } => break,
                VerificationRequestState::Transitioned { verification } => {
                    if let Some(s) = verification.sas() {
                        return Ok(s);
                    }
                }
                VerificationRequestState::Cancelled(i) => anyhow::bail!(crate::matrix::verification::cancelled(&i)),
                VerificationRequestState::Done => anyhow::bail!(Said::t("This person is already verified")),
                _ => {}
            }
            if changes.next().await.is_none() {
                anyhow::bail!(Said::t("The verification ended before it was finished. Try again."));
            }
        }
        request.start_sas().await?.ok_or_else(|| Said::t("The other device didn't start comparing emojis").into())
    };
    emoji_page(win, t("Verify user"), t("Waiting for them to accept the request…"), started, t("User verified"));
}
