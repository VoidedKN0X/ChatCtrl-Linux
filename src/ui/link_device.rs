// SPDX-License-Identifier: GPL-3.0-only
//! Link new device (LinkDeviceScreen.kt, LinkDevice.kt, MSC4108): sign a new phone or computer
//! in to this account with a QR code, either by showing a code here or by reading the code the
//! new device shows. The new device gets this account's encryption keys over the secure
//! channel, so it's verified straight away. Needs Matrix Authentication Service with QR sign-in.

use std::sync::Arc;

use adw::prelude::*;
use futures_util::StreamExt;
use matrix_sdk::authentication::oauth::qrcode::{CheckCodeSender, ContinuationMessageSender, GeneratedQrProgress, GrantLoginProgress, QrCodeData, QrCodeIntent};

use crate::i18n::{f, t};
use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{util, widgets::*, window::Window};

/// Where linking stands, made the same for both directions.
pub enum Step {
    Starting,
    ShowQr(Vec<u8>),
    EnterCode(CheckCodeSender),
    ShowCode(u8),
    Approve(String, ContinuationMessageSender),
    Syncing,
    Done,
    Failed(String),
}

fn waiting(text: &str) -> gtk::Box {
    let b = centred();
    b.append(&spinner());
    b.append(&para(text, &[]));
    b
}

pub fn open(win: &Window, session: Arc<Session>) {
    let holder = vbox(0);
    let (page, _, _) = page(t("Link new device"), &scrolled(&holder));
    win.push(&page);
    holder.append(&waiting(t("Checking…")));
    let (w, s, h, p) = (win.clone(), session.clone(), holder.clone(), page.clone());
    rt::spawn_local(async move {
        let client = s.client.clone();
        let supported = rt::run(async move { client.oauth().server_metadata().await.is_ok() }).await;
        clear(&h);
        if !supported {
            let b = centred();
            b.append(&gtk::Image::builder().icon_name("dialog-warning-symbolic").pixel_size(56).build());
            b.append(&para(t("Not available on your server"), &["title-2"]));
            b.append(&para(t("Your server doesn't support signing in with a QR code. It needs Matrix Authentication Service (OAuth sign-in) with QR sign-in (MSC4108) turned on."), &["dim-label"]));
            h.append(&b);
            return;
        }
        let b = centred();
        b.append(&gtk::Image::builder().icon_name("phone-symbolic").pixel_size(56).css_classes(["accent"]).build());
        b.append(&para(t("Sign in on a new device"), &["title-2"]));
        b.append(&para(t("The new device is signed in to this account and gets your encryption keys, so it doesn't need to be verified separately. It works with Element X, Element Web and ChatCtrl."), &["dim-label"]));
        {
            let (w, s, h, p) = (w.clone(), s.clone(), h.clone(), p.clone());
            b.append(&pill(t("Show QR code"), true, move |_| start(&w, &s, &h, &p, None)));
        }
        {
            let (w, s, h, p) = (w.clone(), s.clone(), h.clone(), p.clone());
            b.append(&pill(t("Scan the new device's QR code"), false, move |_| {
                let (w2, s2, h2, p2) = (w.clone(), s.clone(), h.clone(), p.clone());
                crate::ui::qr::scan(&w, t("Scan QR code"), t("Point the camera at the QR code the new device shows"), move |bytes| {
                    match QrCodeData::from_bytes(&bytes) {
                        Err(_) => w2.toast(t("That isn't a Matrix sign-in QR code.")),
                        Ok(d) if d.intent() != QrCodeIntent::Login => w2.toast(t("This QR code is from a device that's already signed in. On the new device, choose to scan a code instead, or choose Show QR code here.")),
                        Ok(d) => start(&w2, &s2, &h2, &p2, Some(d)),
                    }
                });
            }));
        }
        h.append(&b);
    });
}

fn start(win: &Window, session: &Arc<Session>, holder: &gtk::Box, page: &adw::NavigationPage, scanned: Option<QrCodeData>) {
    let (tx, rx) = async_channel::unbounded::<Step>();
    let client = session.client.clone();
    let task = rt::rt().spawn(async move {
        let oauth = client.oauth();
        let res = match scanned {
            None => {
                let grant = oauth.grant_login_with_qr_code().generate();
                let mut progress = grant.subscribe_to_progress();
                let tx2 = tx.clone();
                let follow = tokio::spawn(async move {
                    while let Some(p) = progress.next().await {
                        let step = match p {
                            GrantLoginProgress::Starting => Step::Starting,
                            GrantLoginProgress::EstablishingSecureChannel(GeneratedQrProgress::QrReady(d)) => Step::ShowQr(d.to_bytes()),
                            GrantLoginProgress::EstablishingSecureChannel(GeneratedQrProgress::QrScanned(s)) => Step::EnterCode(s),
                            GrantLoginProgress::WaitingForAuth { verification_uri, continuation_sender } => Step::Approve(verification_uri.to_string(), continuation_sender),
                            GrantLoginProgress::SyncingSecrets => Step::Syncing,
                            GrantLoginProgress::Done => Step::Done,
                        };
                        let _ = tx2.send(step).await;
                    }
                });
                let r = grant.await.map_err(|e| e.to_string());
                follow.abort();
                r
            }
            Some(data) => {
                let grant = oauth.grant_login_with_qr_code().scan(&data);
                let mut progress = grant.subscribe_to_progress();
                let tx2 = tx.clone();
                let follow = tokio::spawn(async move {
                    while let Some(p) = progress.next().await {
                        let step = match p {
                            GrantLoginProgress::Starting => Step::Starting,
                            GrantLoginProgress::EstablishingSecureChannel(q) => Step::ShowCode(q.check_code),
                            GrantLoginProgress::WaitingForAuth { verification_uri, continuation_sender } => Step::Approve(verification_uri.to_string(), continuation_sender),
                            GrantLoginProgress::SyncingSecrets => Step::Syncing,
                            GrantLoginProgress::Done => Step::Done,
                        };
                        let _ = tx2.send(step).await;
                    }
                });
                let r = grant.await.map_err(|e| e.to_string());
                follow.abort();
                r
            }
        };
        let _ = tx.send(match res {
            Ok(()) => Step::Done,
            Err(e) => Step::Failed(e),
        })
        .await;
    });
    let guard = std::rc::Rc::new(rt::TaskGuard::from_handle(task));
    {
        let g = std::cell::RefCell::new(Some(guard.clone()));
        page.connect_hidden(move |_| {
            g.borrow_mut().take();
        });
    }
    let (w, h) = (win.clone(), holder.clone());
    rt::spawn_local(async move {
        let _keep = guard;
        while let Ok(step) = rx.recv().await {
            let finished = matches!(step, Step::Done | Step::Failed(_));
            show(&w, &h, step);
            if finished {
                break;
            }
        }
    });
}

/// Draws one step of linking (also used by "Sign in with QR code").
pub fn show(win: &Window, holder: &gtk::Box, step: Step) {
    clear(holder);
    let b = centred();
    match step {
        Step::Starting => b.append(&waiting(t("Connecting securely…"))),
        Step::ShowQr(bytes) => {
            b.append(&para(t("Scan this with the new device"), &["title-2"]));
            if let Some(tex) = crate::ui::qr::texture(&bytes) {
                let pic = gtk::Picture::for_paintable(&tex);
                pic.set_size_request(260, 260);
                pic.set_can_shrink(true);
                pic.add_css_class("qr-code");
                pic.set_tooltip_text(Some(t("QR code to sign in a new device")));
                b.append(&pic);
            }
            b.append(&para(t("On the new device, choose Sign in with QR code (or scan a QR code) and point its camera here. Only show this code to devices you own."), &["dim-label"]));
        }
        Step::EnterCode(sender) => {
            b.append(&para(t("Enter the code the new device shows"), &["title-2"]));
            b.append(&para(t("This two-digit code makes sure the two devices are talking to each other and nobody else."), &["dim-label"]));
            let e = gtk::Entry::builder().placeholder_text(t("Two-digit code")).input_purpose(gtk::InputPurpose::Digits).max_length(2).halign(gtk::Align::Center).build();
            crate::ui::hint::fits(&e);
            b.append(&e);
            let go = pill(t("Continue"), true, |_| {});
            go.set_halign(gtk::Align::Center);
            let w = win.clone();
            let send = move || {
                let Ok(code) = e.text().trim().parse::<u8>() else { return };
                let (s, w) = (sender.clone(), w.clone());
                rt::spawn_local(async move {
                    if rt::run(async move { s.send(code).await }).await.is_err() {
                        w.toast(t("The code didn't match. Try again."));
                    }
                });
            };
            go.connect_clicked(move |_| send());
            b.append(&go);
        }
        Step::ShowCode(code) => {
            b.append(&para(t("Enter this code on the other device"), &["title-2"]));
            b.append(&para(&format!("{code:02}"), &["check-code"]));
            b.append(&para(t("This two-digit code makes sure the two devices are talking to each other and nobody else."), &["dim-label"]));
        }
        Step::Approve(url, cont) => {
            b.append(&para(t("Approve the new device"), &["title-2"]));
            b.append(&para(t("Open your account page, check that the code there matches the one on the new device and approve it. Then come back and tap I've approved it."), &["dim-label"]));
            crate::data::away::expect_return();
            util::open_uri(url.clone());
            let u2 = url.clone();
            b.append(&pill(t("Open account page"), false, move |_| util::open_uri(u2.clone())));
            let c2 = cont.clone();
            b.append(&pill(t("I've approved it"), true, move |_| {
                let c3 = c2.clone();
                rt::rt().spawn(async move {
                    let _ = c3.confirm().await;
                });
            }));
        }
        Step::Syncing => b.append(&waiting(t("Sending your encryption keys to the new device…"))),
        Step::Done => {
            b.append(&gtk::Image::builder().icon_name("object-select-symbolic").pixel_size(72).css_classes(["accent"]).build());
            b.append(&para(t("New device signed in"), &["title-2"]));
            b.append(&para(t("It's signed in and verified, and can read your encrypted messages."), &["dim-label"]));
            let w = win.clone();
            b.append(&pill(t("Done"), true, move |_| {
                w.nav().pop();
            }));
        }
        Step::Failed(e) => {
            b.append(&gtk::Image::builder().icon_name("dialog-warning-symbolic").pixel_size(56).css_classes(["error"]).build());
            b.append(&para(&f("Couldn't sign the device in: {error}", &[("error", &e)]), &[]));
            let w = win.clone();
            b.append(&pill(t("Close"), false, move |_| {
                w.nav().pop();
            }));
        }
    }
    holder.append(&b);
}
