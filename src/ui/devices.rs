// SPDX-License-Identifier: GPL-3.0-only
//! Devices (DevicesScreen.kt, Devices.kt): every session signed in to your account. Rename them,
//! sign them out (with your password, or on your account page for OAuth accounts), or sign out
//! every session you haven't used for a while in one go. Also Link new device.

use std::sync::Arc;

use adw::prelude::*;
use matrix_sdk::ruma::api::client::device::Device;
use matrix_sdk::ruma::api::client::uiaa::{AuthData, AuthType, MatrixUserIdentifier, Password, UserIdentifier};
use matrix_sdk::ruma::OwnedDeviceId;
use matrix_sdk::Client;

use crate::i18n::{f, plural, t};
use crate::matrix::session::Session;
use crate::rt;
use crate::ui::{util, widgets::*, window::Window};

/// Your server's account page (OAuth / Matrix Authentication Service), at a device's page when given.
pub async fn account_page(client: &Client, device: Option<&str>) -> Option<String> {
    let meta = client.oauth().server_metadata().await.ok()?;
    let mut url = meta.account_management_uri?;
    if let Some(d) = device {
        url.query_pairs_mut().append_pair("action", "org.matrix.session_view").append_pair("device_id", d);
    } else {
        url.query_pairs_mut().append_pair("action", "org.matrix.profile");
    }
    Some(url.to_string())
}

pub fn open(win: &Window, session: Arc<Session>) {
    let content = column();
    let (page, header, _) = page(t("Devices"), &scrolled(&content));
    let refresh_b = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text(t("Refresh")).build();
    header.pack_end(&refresh_b);
    let reload: std::rc::Rc<dyn Fn()> = {
        let (w, s, c) = (win.clone(), session.clone(), content.clone());
        std::rc::Rc::new(move || load(&w, &s, &c))
    };
    {
        let r = reload.clone();
        refresh_b.connect_clicked(move |_| r());
    }
    reload();
    win.push(&page);
}

fn load(win: &Window, session: &Arc<Session>, content: &gtk::Box) {
    clear(content);
    content.append(&spinner());
    let (w, s, c) = (win.clone(), session.clone(), content.clone());
    rt::spawn_local(async move {
        let client = s.client.clone();
        let res = rt::run(async move { client.devices().await.map(|r| r.devices) }).await;
        match res {
            Ok(devices) => fill(&w, &s, &c, devices),
            Err(e) => {
                clear(&c);
                w.toast(&format!("{}: {}", t("Couldn't load devices"), util::humanize(&e.into())));
            }
        }
    });
}

fn device_row(d: &Device) -> adw::ActionRow {
    let name = d.display_name.clone().unwrap_or_else(|| d.device_id.to_string());
    let sub = match d.last_seen_ts {
        Some(ts) => f("{id} · active {time}", &[("id", &d.device_id), ("time", &util::short_time(u64::from(ts.0)))]),
        None => d.device_id.to_string(),
    };
    let r = row(&name, Some(&sub), Some(if name.to_lowercase().contains("phone") || name.to_lowercase().contains("android") || name.contains("Fairphone") { "phone-symbolic" } else { "computer-symbolic" }));
    r.set_activatable(true);
    r
}

fn fill(win: &Window, session: &Arc<Session>, content: &gtk::Box, mut devices: Vec<Device>) {
    clear(content);
    let me = session.client.device_id().map(|d| d.to_owned());
    devices.sort_by_key(|d| std::cmp::Reverse(d.last_seen_ts.map(|t| u64::from(t.0)).unwrap_or(0)));
    let g = group(None, None);
    {
        let (w, s) = (win.clone(), session.clone());
        g.add(&nav_row(t("Link new device"), Some(t("Sign a new phone or computer in with a QR code")), Some("phone-symbolic"), move || crate::ui::link_device::open(&w, s.clone())));
    }
    content.append(&g);
    if let Some(this) = devices.iter().find(|d| Some(&d.device_id) == me.as_ref()) {
        let g = group(Some(t("This device")), None);
        let r = device_row(this);
        let (w, s, c, d) = (win.clone(), session.clone(), content.clone(), this.clone());
        r.connect_activated(move |_| details(&w, &s, &c, &d, true));
        g.add(&r);
        content.append(&g);
    }
    let others: Vec<Device> = devices.iter().filter(|d| Some(&d.device_id) != me.as_ref()).cloned().collect();
    if !others.is_empty() {
        let g = group(Some(&f("Other devices · {n}", &[("n", &others.len())])), None);
        for d in &others {
            let r = device_row(d);
            let (w, s, c, d2) = (win.clone(), session.clone(), content.clone(), d.clone());
            r.connect_activated(move |_| details(&w, &s, &c, &d2, false));
            g.add(&r);
        }
        content.append(&g);
        let g = group(None, Some(t("Every signed-in device gets a copy of the key for each encrypted chat, so old sessions you no longer use make sending slower. Sign out the ones that haven't been active for a while in one go.")));
        {
            let (w, s, c, o) = (win.clone(), session.clone(), content.clone(), others.clone());
            g.add(&action_row(t("Sign out old devices"), None, Some("document-open-recent-symbolic"), move || old_devices(&w, &s, &c, &o)));
        }
        {
            let (w, s, c, ids) = (win.clone(), session.clone(), content.clone(), others.iter().map(|d| d.device_id.clone()).collect::<Vec<_>>());
            g.add(&danger_row(t("Sign out all other devices"), None, "system-log-out-symbolic", move || confirm_sign_out(&w, &s, &c, ids.clone())));
        }
        content.append(&g);
    }
    let g = group(None, Some(t("For accounts using an OAuth sign-in server")));
    {
        let (w, client) = (win.clone(), session.client.clone());
        g.add(&nav_row(t("Manage on your account page"), None, Some("web-browser-symbolic"), move || {
            let (w, client) = (w.clone(), client.clone());
            rt::spawn_local(async move {
                match rt::run(async move { account_page(&client, None).await }).await {
                    Some(u) => {
                        crate::data::away::expect_return();
                        util::open_uri(u);
                    }
                    None => w.toast(t("Your server has no account page")),
                }
            });
        }));
    }
    content.append(&g);
}

fn details(win: &Window, session: &Arc<Session>, content: &gtk::Box, d: &Device, this: bool) {
    let col = vbox(10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(18);
    col.append(&label(&f("Session ID: {id}", &[("id", &d.device_id)]), &["monospace"]));
    if let Some(ts) = d.last_seen_ts {
        col.append(&label(&f("Last active: {time}", &[("time", &util::short_time(u64::from(ts.0)))]), &[]));
    }
    if let Some(ip) = &d.last_seen_ip {
        col.append(&label(&f("IP address: {ip}", &[("ip", ip)]), &[]));
    }
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    col.append(&lb);
    let name = d.display_name.clone().unwrap_or_else(|| d.device_id.to_string());
    let dlg = sheet(win.widget(), &name, &col);
    {
        let (w, s, c, id, dlg, cur) = (win.clone(), session.clone(), content.clone(), d.device_id.clone(), dlg.clone(), d.display_name.clone().unwrap_or_default());
        let r = sheet_action(t("Rename"), "document-edit-symbolic", false);
        r.connect_activated(move |_| {
            dlg.close();
            let (w2, s2, c2, id2) = (w.clone(), s.clone(), c.clone(), id.clone());
            text_input(w.widget(), t("Rename device"), &cur, None, t("Save"), false, move |v| {
                let (w3, s3, c3, id3) = (w2.clone(), s2.clone(), c2.clone(), id2.clone());
                rt::spawn_local(async move {
                    let client = s3.client.clone();
                    let v = v.trim().to_string();
                    match rt::run(async move { client.rename_device(&id3, &v).await }).await {
                        Ok(_) => load(&w3, &s3, &c3),
                        Err(e) => w3.toast(&format!("{}: {}", t("Couldn't rename"), util::humanize(&e.into()))),
                    }
                });
            });
        });
        lb.append(&r);
    }
    if !this {
        let (w, s, c, id, dlg) = (win.clone(), session.clone(), content.clone(), d.device_id.clone(), dlg.clone());
        let r = sheet_action(t("Sign out"), "system-log-out-symbolic", true);
        r.connect_activated(move |_| {
            dlg.close();
            confirm_sign_out(&w, &s, &c, vec![id.clone()]);
        });
        lb.append(&r);
    }
}

fn sheet_action(title: &str, icon: &str, danger: bool) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(title).activatable(true).build();
    let i = gtk::Image::from_icon_name(icon);
    if danger {
        r.add_css_class("error");
    }
    r.add_prefix(&i);
    r
}

/// "Sign out old devices": inactive for 30 or 90 days, or with no last-active date.
fn old_devices(win: &Window, session: &Arc<Session>, content: &gtk::Box, others: &[Device]) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut options: Vec<(Vec<OwnedDeviceId>, String)> = Vec::new();
    for days in [90u64, 30] {
        let ids: Vec<OwnedDeviceId> = others.iter().filter(|d| d.last_seen_ts.is_some_and(|ts| now.saturating_sub(u64::from(ts.0)) >= days * 86_400_000)).map(|d| d.device_id.clone()).collect();
        if !ids.is_empty() && !options.iter().any(|(o, _)| *o == ids) {
            let n = ids.len() as i64;
            options.push((ids, plural(n, "Not active for {days} days ({n} device)", "Not active for {days} days ({n} devices)", &[("days", &days)])));
        }
    }
    let never: Vec<OwnedDeviceId> = others.iter().filter(|d| d.last_seen_ts.is_none()).map(|d| d.device_id.clone()).collect();
    if !never.is_empty() {
        let n = never.len() as i64;
        options.push((never, plural(n, "No last-active date ({n} device)", "No last-active date ({n} devices)", &[])));
    }
    if options.is_empty() {
        win.toast(t("No other device has been inactive for 30 days or more"));
        return;
    }
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_bottom(18).build();
    let d = sheet(win.widget(), t("Sign out old devices"), &lb);
    for (ids, text) in options {
        let r = adw::ActionRow::builder().title(text).activatable(true).build();
        let (w, s, c, d2) = (win.clone(), session.clone(), content.clone(), d.clone());
        r.connect_activated(move |_| {
            d2.close();
            confirm_sign_out(&w, &s, &c, ids.clone());
        });
        lb.append(&r);
    }
}

fn confirm_sign_out(win: &Window, session: &Arc<Session>, content: &gtk::Box, ids: Vec<OwnedDeviceId>) {
    let n = ids.len() as i64;
    let title = if n == 1 { t("Sign out this device?").to_string() } else { plural(n, "Sign out {n} device?", "Sign out {n} devices?", &[]) };
    let (w, s, c) = (win.clone(), session.clone(), content.clone());
    confirm(win.widget(), &title, t("They'll need to sign in again. Make sure recovery is set up so you don't lose access to encrypted messages."), t("Sign out"), true, move || sign_out(&w, &s, &c, ids.clone(), None));
}

/// Signs devices out, asking for your password or your account page if the server needs that.
fn sign_out(win: &Window, session: &Arc<Session>, content: &gtk::Box, ids: Vec<OwnedDeviceId>, auth: Option<AuthData>) {
    let (w, s, c) = (win.clone(), session.clone(), content.clone());
    rt::spawn_local(async move {
        let client = s.client.clone();
        let i2 = ids.clone();
        let res = rt::run(async move { client.delete_devices(&i2, auth).await }).await;
        match res {
            Ok(_) => {
                let n = ids.len() as i64;
                w.toast(&if n == 1 { t("Signed out").to_string() } else { plural(n, "Signed out {n} device", "Signed out {n} devices", &[]) });
                load(&w, &s, &c);
            }
            Err(e) => {
                let Some(info) = e.as_uiaa_response().cloned() else {
                    w.toast(&format!("{}: {}", t("Couldn't sign out"), util::humanize(&e.into())));
                    return;
                };
                let password = info.flows.iter().any(|f| f.stages == [AuthType::Password]);
                if password {
                    let d = adw::AlertDialog::new(Some(t("Confirm with your password")), None);
                    let pw = gtk::PasswordEntry::builder().placeholder_text(t("Password")).show_peek_icon(true).activates_default(true).build();
                    crate::ui::hint::fits(&pw);
                    d.set_extra_child(Some(&pw));
                    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Sign out"))]);
                    d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
                    d.set_default_response(Some("ok"));
                    let (w2, s2, c2, user) = (w.clone(), s.clone(), c.clone(), s.user_id());
                    d.connect_response(None, move |_, r| {
                        if r != "ok" {
                            return;
                        }
                        let mut p = Password::new(UserIdentifier::Matrix(MatrixUserIdentifier::new(user.clone())), pw.text().to_string());
                        p.session = info.session.clone();
                        sign_out(&w2, &s2, &c2, ids.clone(), Some(AuthData::Password(p)));
                    });
                    d.present(Some(w.widget()));
                } else {
                    // OAuth (Matrix Authentication Service): devices are managed on the account page.
                    let client = s.client.clone();
                    let first = ids.first().map(|d| d.to_string());
                    let page = rt::run(async move { account_page(&client, first.as_deref()).await }).await;
                    match page {
                        Some(u) => {
                            crate::data::away::expect_return();
                            util::open_uri(u);
                        }
                        None => w.toast(t("This server needs a sign-in method ChatCtrl can't do here")),
                    }
                }
            }
        }
    });
}
