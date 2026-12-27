// SPDX-License-Identifier: GPL-3.0-only
//! Avatars: loads mxc:// thumbnails once and caches the textures.

use std::cell::RefCell;
use std::collections::HashMap;

use adw::prelude::*;
use gtk::{gdk, glib};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
use matrix_sdk::ruma::{OwnedMxcUri, UInt};
use matrix_sdk::Client;

thread_local! {
    static CACHE: RefCell<HashMap<String, gdk::Texture>> = RefCell::new(HashMap::new());
}

/// Shows `mxc` (if any) on `avatar`, loading it in the background the first time.
pub fn set(avatar: &adw::Avatar, client: &Client, mxc: Option<OwnedMxcUri>) {
    let Some(mxc) = mxc else {
        avatar.set_custom_image(None::<&gdk::Paintable>);
        return;
    };
    let key = mxc.to_string();
    if let Some(tex) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        avatar.set_custom_image(Some(&tex));
        return;
    }
    avatar.set_custom_image(None::<&gdk::Paintable>);
    avatar.set_widget_name(&key);
    let client = client.clone();
    let weak = avatar.downgrade();
    crate::rt::spawn_local(async move {
        let fetch_key = key.clone();
        let tex = crate::rt::run(async move {
            let request = MediaRequestParameters {
                source: matrix_sdk::ruma::events::room::MediaSource::Plain(mxc),
                format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(UInt::from(96u32), UInt::from(96u32))),
            };
            let bytes = client.media().get_media_content(&request, true).await.ok().filter(|b| crate::picsize::sent_opens(b))?;
            let _turn = crate::picsize::turn_for(&bytes);
            gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok()
        })
        .await;
        let Some(tex) = tex else { return };
        CACHE.with(|c| c.borrow_mut().insert(fetch_key.clone(), tex.clone()));
        if let Some(avatar) = weak.upgrade() {
            // The row may have been reused for another room meanwhile.
            if avatar.widget_name() == fetch_key {
                avatar.set_custom_image(Some(&tex));
            }
        }
    });
}
