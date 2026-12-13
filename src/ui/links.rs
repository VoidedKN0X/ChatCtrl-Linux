// SPDX-License-Identifier: GPL-3.0-only
//! Matrix links (DeepLinks.kt): matrix.to and matrix: links to people, rooms and messages open
//! inside ChatCtrl. A room you're not in shows what the server can tell about it first, with
//! Join and Cancel.

use adw::prelude::*;
use matrix_sdk::ruma::matrix_uri::MatrixId;
use matrix_sdk::ruma::{MatrixToUri, MatrixUri, OwnedRoomOrAliasId, OwnedServerName};

use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::{util, window::Window};

/// Handles [uri] when it's a Matrix link; false when it's an ordinary web link.
pub fn handle(win: &Window, uri: &str) -> bool {
    let parsed = if uri.starts_with("https://matrix.to/") {
        MatrixToUri::parse(uri).ok().map(|u| (u.id().clone(), u.via().to_vec()))
    } else if uri.starts_with("matrix:") {
        MatrixUri::parse(uri).ok().map(|u| (u.id().clone(), u.via().to_vec()))
    } else {
        None
    };
    let Some((id, via)) = parsed else { return false };
    let Some(session) = win.session() else { return true };
    match id {
        MatrixId::User(u) => crate::ui::room::details::open_user_global(win, session, &u),
        MatrixId::Room(r) => open_room(win, r.into(), via, None),
        MatrixId::RoomAlias(a) => open_room(win, a.into(), via, None),
        MatrixId::Event(r, e) => open_room(win, r, via, Some(e.to_string())),
        _ => win.toast(t("Couldn't open link")),
    }
    true
}

fn open_room(win: &Window, target: OwnedRoomOrAliasId, via: Vec<OwnedServerName>, event: Option<String>) {
    let Some(session) = win.session() else { return };
    let w = win.clone();
    rt::spawn_local(async move {
        let client = session.client.clone();
        let t2 = target.clone();
        // Resolve an alias, and see whether we're in the room already.
        let (room_id, preview) = rt::run(async move {
            let rid = match matrix_sdk::ruma::OwnedRoomId::try_from(t2.as_str()) {
                Ok(r) => Some(r),
                Err(_) => match matrix_sdk::ruma::OwnedRoomAliasId::try_from(t2.as_str()) {
                    Ok(a) => client.resolve_room_alias(&a).await.ok().map(|r| r.room_id),
                    Err(_) => None,
                },
            };
            let joined = rid.as_ref().and_then(|r| client.get_room(r)).filter(|r| r.state() == matrix_sdk::RoomState::Joined);
            if joined.is_some() {
                return (rid, None);
            }
            let preview = client.get_room_preview(&t2, via.clone()).await.ok();
            (rid, Some(preview))
        })
        .await;
        match preview {
            None => {
                if let Some(r) = room_id {
                    w.open_room_at(r.as_str(), event);
                }
            }
            Some(p) => join_dialog(&w, target, p, event),
        }
    });
}

/// "Join #room?" with what the server can show before you join.
pub fn join_dialog(win: &Window, target: OwnedRoomOrAliasId, preview: Option<matrix_sdk::room_preview::RoomPreview>, event: Option<String>) {
    let title_name = preview.as_ref().and_then(|p| p.name.clone().or_else(|| p.canonical_alias.as_ref().map(|a| a.to_string()))).unwrap_or_else(|| target.to_string());
    let body = match &preview {
        Some(p) => {
            let members = plural(p.num_joined_members as i64, "{n} member", "{n} members", &[]);
            match &p.topic {
                Some(tp) if !tp.is_empty() => format!("{members}\n\n{tp}"),
                _ => members,
            }
        }
        None => t("Your server can't show this room before you join. Only join if you trust the link.").to_string(),
    };
    let d = adw::AlertDialog::new(Some(&f("Join {name}?", &[("name", &title_name)])), Some(&body));
    d.add_responses(&[("cancel", t("Cancel")), ("join", t("Join"))]);
    d.set_response_appearance("join", adw::ResponseAppearance::Suggested);
    let w = win.clone();
    d.connect_response(None, move |_, r| {
        if r != "join" {
            return;
        }
        let Some(session) = w.session() else { return };
        let (w, target, event) = (w.clone(), target.clone(), event.clone());
        rt::spawn_local(async move {
            let client = session.client.clone();
            match rt::run(async move { client.join_room_by_id_or_alias(&target, &[]).await }).await {
                Ok(room) => w.open_room_at(room.room_id().as_str(), event),
                Err(e) => w.toast(&format!("{}: {}", t("Couldn't join"), util::humanize(&e.into()))),
            }
        });
    });
    d.present(Some(win.widget()));
}
