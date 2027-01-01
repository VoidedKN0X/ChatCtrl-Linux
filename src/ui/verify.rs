// SPDX-License-Identifier: GPL-3.0-only
//! "Confirm it's you": verify this device with another one or the recovery key (VerifyGate.kt).

use adw::prelude::*;

use crate::matrix::verification;
use crate::rt;
use crate::ui::{util, window::Window};

pub fn gate_page(win: &Window, _fresh: bool) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let status = adw::StatusPage::builder()
        .icon_name("security-high-symbolic")
        .title(crate::i18n::t("Confirm it's you"))
        .description(crate::i18n::t("Verify this device to read your encrypted messages and so others can trust it. Choose how:"))
        .build();
    status.add_css_class("compact");
    let g0 = adw::PreferencesGroup::new();
    g0.add(&status);
    page.add(&g0);

    let group = adw::PreferencesGroup::new();
    let other = adw::ButtonRow::builder().title(crate::i18n::t("Use another device")).start_icon_name("phone-symbolic").build();
    let key = adw::ButtonRow::builder().title(crate::i18n::t("Use your recovery key")).start_icon_name("key-symbolic").build();
    group.add(&other);
    group.add(&key);
    page.add(&group);

    let skip_group = adw::PreferencesGroup::builder()
        .title(crate::i18n::t("Can't confirm?"))
        .description(crate::i18n::t("If you skip, encrypted messages won't decrypt on this device. You'll be asked again next time you open the app."))
        .build();
    let skip = adw::ButtonRow::builder().title(crate::i18n::t("Skip for now")).build();
    skip_group.add(&skip);
    page.add(&skip_group);

    // Nothing to compare with when no other device is signed in: say so instead of waiting for one.
    other.set_sensitive(false);
    if let Some(session) = win.session() {
        let (other, group) = (other.downgrade(), group.downgrade());
        crate::rt::spawn_local(async move {
            let some = crate::rt::run(async move { session.client.encryption().has_devices_to_verify_against().await.unwrap_or(true) }).await;
            let (Some(other), Some(group)) = (other.upgrade(), group.upgrade()) else { return };
            other.set_sensitive(some);
            if !some {
                group.set_description(Some(crate::i18n::t("No other signed-in device found. Sign in on Element or ChatCtrl elsewhere first, or use your recovery key.")));
            }
        });
    }
    {
        let win = win.clone();
        key.connect_activated(move |_| win.push(&recovery_page(&win)));
    }
    {
        let win = win.clone();
        other.connect_activated(move |_| win.push(&other_device_page(&win)));
    }
    {
        let win = win.clone();
        skip.connect_activated(move |_| win.show_home());
    }

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&crate::ui::widgets::BackBar::new("", None, None).hb);
    toolbar.set_content(Some(&page));
    adw::NavigationPage::builder().title(crate::i18n::t("Verify")).child(&toolbar).build()
}

fn recovery_page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .title(crate::i18n::t("Recovery key"))
        .description(crate::i18n::t("Enter the recovery key you saved when you set up key storage. It looks like groups of four letters and numbers. A recovery passphrase works too."))
        .build();
    let entry = adw::PasswordEntryRow::builder().title(crate::i18n::t("Recovery key or passphrase")).build();
    crate::ui::hint::fits(&entry);
    group.add(&entry);
    page.add(&group);
    let bg = adw::PreferencesGroup::new();
    let confirm = gtk::Button::builder().label(crate::i18n::t("Continue")).css_classes(["suggested-action", "pill"]).build();
    bg.add(&confirm);
    page.add(&bg);

    let go = {
        let (win, entry) = (win.clone(), entry.clone());
        move |button: &gtk::Widget| {
            let key = entry.text().to_string();
            let Some(session) = win.session() else { return };
            if key.trim().is_empty() {
                return;
            }
            button.set_sensitive(false);
            let (win, button) = (win.clone(), button.clone());
            rt::spawn_local(async move {
                let client = session.client.clone();
                let res = rt::run(async move { verification::recover(&client, key).await }).await;
                button.set_sensitive(true);
                match res {
                    Ok(()) => {
                        win.toast(crate::i18n::t("Your encrypted messages will start decrypting here."));
                        win.show_home();
                    }
                    Err(e) if e.is::<crate::ui::util::Said>() => win.toast(&util::humanize(&e)),
                    Err(e) => win.toast(&crate::i18n::f("That recovery key didn't work ({a0})", &[("a0", &util::humanize(&e) as &dyn std::fmt::Display)])),
                }
            });
        }
    };
    let g2 = go.clone();
    confirm.connect_clicked(move |b| g2(b.upcast_ref()));
    entry.connect_entry_activated(move |e| go(e.upcast_ref()));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&crate::ui::widgets::BackBar::new(crate::i18n::t("Recovery key"), None, None).hb);
    toolbar.set_content(Some(&page));
    adw::NavigationPage::builder().title(crate::i18n::t("Recovery key")).child(&toolbar).build()
}

pub fn other_device_page(win: &Window) -> adw::NavigationPage {
    let stack = gtk::Stack::new();
    let waiting = adw::StatusPage::builder()
        .icon_name("phone-symbolic")
        .title(crate::i18n::t("Open your other device"))
        .description(crate::i18n::t("Accept the verification request in Element, Element X or ChatCtrl on a device that's already signed in."))
        .build();
    let spinner = adw::Spinner::new();
    spinner.set_size_request(32, 32);
    waiting.set_child(Some(&spinner));
    stack.add_named(&waiting, Some("waiting"));

    let compare = gtk::Box::new(gtk::Orientation::Vertical, 18);
    compare.set_margin_top(24);
    compare.set_margin_start(crate::ui::widgets::GUTTER);
    compare.set_margin_end(crate::ui::widgets::GUTTER);
    let title = gtk::Label::builder().label(crate::i18n::t("Compare the emoji")).css_classes(["title-2"]).build();
    let desc = gtk::Label::builder()
        .label(crate::i18n::t("Check that these emoji appear in the same order on your other device."))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    let grid = gtk::FlowBox::builder().max_children_per_line(4).min_children_per_line(4).selection_mode(gtk::SelectionMode::None).homogeneous(true).build();
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_halign(gtk::Align::Center);
    let no = gtk::Button::builder().label(crate::i18n::t("They don't match")).css_classes(["destructive-action", "pill"]).build();
    let yes = gtk::Button::builder().label(crate::i18n::t("They match")).css_classes(["suggested-action", "pill"]).build();
    buttons.append(&no);
    buttons.append(&yes);
    compare.append(&title);
    compare.append(&desc);
    compare.append(&grid);
    compare.append(&buttons);
    stack.add_named(&compare, Some("compare"));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&crate::ui::widgets::BackBar::new(crate::i18n::t("Use another device"), None, None).hb);
    toolbar.set_content(Some(&stack));
    let page = adw::NavigationPage::builder().title(crate::i18n::t("Use another device")).child(&toolbar).build();

    let Some(session) = win.session() else { return page };
    let sas_cell: std::rc::Rc<std::cell::RefCell<Option<matrix_sdk::encryption::verification::SasVerification>>> = Default::default();
    {
        let (win, stack, grid, sas_cell) = (win.clone(), stack.clone(), grid.clone(), sas_cell.clone());
        let client = session.client.clone();
        rt::spawn_local(async move {
            match rt::run(async move { verification::start_with_other_device(&client).await }).await {
                Ok(sas) => {
                    for e in sas.emoji().into_iter().flatten() {
                        let cell = gtk::Box::new(gtk::Orientation::Vertical, 2);
                        cell.append(&gtk::Label::builder().label(e.symbol).css_classes(["sas-emoji"]).build());
                        cell.append(&gtk::Label::builder().label(e.description).css_classes(["sas-name"]).build());
                        grid.append(&cell);
                    }
                    sas_cell.replace(Some(sas));
                    stack.set_visible_child_name("compare");
                }
                Err(e) => {
                    win.toast(&util::humanize(&e));
                    win.nav().pop();
                }
            }
        });
    }
    {
        let (win, sas_cell) = (win.clone(), sas_cell.clone());
        yes.connect_clicked(move |b| {
            let Some(sas) = sas_cell.borrow_mut().take() else { return };
            b.set_sensitive(false);
            let win = win.clone();
            rt::spawn_local(async move {
                match rt::run(verification::confirm(sas)).await {
                    Ok(()) => {
                        win.toast(crate::i18n::t("This device is verified."));
                        win.show_home();
                    }
                    Err(e) => {
                        win.toast(&util::humanize(&e));
                        win.nav().pop();
                    }
                }
            });
        });
    }
    {
        let win = win.clone();
        no.connect_clicked(move |_| {
            if let Some(sas) = sas_cell.borrow_mut().take() {
                rt::rt().spawn(async move {
                    let _ = sas.mismatch().await;
                });
            }
            win.toast(crate::i18n::t("Verification cancelled: the emoji didn't match."));
            win.nav().pop();
        });
    }
    page
}

/// Incoming verification requests (another of your devices, or someone else): asks whether to
/// start, then shows the emoji.
pub fn listen_incoming(win: &Window, session: &std::sync::Arc<crate::matrix::session::Session>) {
    use matrix_sdk::ruma::events::key::verification::request::ToDeviceKeyVerificationRequestEvent;
    use matrix_sdk::ruma::events::room::message::{MessageType, OriginalSyncRoomMessageEvent};
    let (tx, rx) = async_channel::unbounded::<(matrix_sdk::ruma::OwnedUserId, String)>();
    let client = session.client.clone();
    {
        let tx = tx.clone();
        client.add_event_handler(move |ev: ToDeviceKeyVerificationRequestEvent| {
            let tx = tx.clone();
            async move {
                let _ = tx.send((ev.sender, ev.content.transaction_id.to_string())).await;
            }
        });
    }
    client.add_event_handler(move |ev: OriginalSyncRoomMessageEvent, c: matrix_sdk::Client| {
        let tx = tx.clone();
        async move {
            if let MessageType::VerificationRequest(r) = &ev.content.msgtype {
                if Some(&r.to) == c.user_id().map(|u| u.to_owned()).as_ref() {
                    let _ = tx.send((ev.sender, ev.event_id.to_string())).await;
                }
            }
        }
    });
    crate::matrix::verification::answer_at_once(&session.client, &session.sync);
    let w = win.clone();
    let s = session.clone();
    rt::spawn_local(async move {
        while let Ok((sender, flow)) = rx.recv().await {
            let client = s.client.clone();
            let (snd, fl) = (sender.clone(), flow.clone());
            let request = rt::run(async move { client.encryption().get_verification_request(&snd, &fl).await }).await;
            let Some(request) = request else { continue };
            if request.we_started() {
                continue;
            }
            let own = Some(&sender) == s.client.user_id().map(|u| u.to_owned()).as_ref();
            let name = if own { crate::i18n::t("Your other device").to_string() } else { sender.to_string() };
            let d = adw::AlertDialog::new(Some(&crate::i18n::f("{name} wants to verify", &[("name", &name)])), Some(crate::i18n::t("Compare emojis to make sure you're talking to the right person.")));
            d.add_responses(&[("ignore", crate::i18n::t("Ignore")), ("start", crate::i18n::t("Start verification"))]);
            d.set_response_appearance("start", adw::ResponseAppearance::Suggested);
            d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
            let w2 = w.clone();
            d.connect_response(None, move |_, r| {
                let req = request.clone();
                if r != "start" {
                    rt::rt().spawn(async move {
                        let _ = req.cancel().await;
                    });
                    return;
                }
                let started = async move {
                    use futures_util::StreamExt;
                    use matrix_sdk::encryption::verification::VerificationRequestState;
                    req.accept().await?;
                    let mut changes = req.changes();
                    loop {
                        if let VerificationRequestState::Transitioned { verification } = req.state() {
                            if let Some(sas) = verification.sas() {
                                return Ok(sas);
                            }
                        }
                        if let VerificationRequestState::Cancelled(i) = req.state() {
                            anyhow::bail!(crate::matrix::verification::cancelled(&i));
                        }
                        if changes.next().await.is_none() {
                            anyhow::bail!(crate::ui::util::Said::t("The verification ended before it was finished. Try again."));
                        }
                    }
                };
                let title = if own { crate::i18n::t("Verify this device") } else { crate::i18n::t("Verify user") };
                let done = if own { crate::i18n::t("Device verified") } else { crate::i18n::t("User verified") };
                crate::ui::security::emoji_page(&w2, title, crate::i18n::t("Getting the emojis ready…"), started, done);
            });
            d.present(Some(w.widget()));
        }
    });
}
