// SPDX-License-Identifier: GPL-3.0-only
//! Sticker packs as other Matrix apps (FluffyChat, Cinny, Nheko) store them (Stickers.kt):
//! "image packs" from MSC2545 under their unstable names. Your own pack is the account data
//! event `im.ponies.user_emotes`; a room's packs are `im.ponies.room_emotes` state events;
//! `im.ponies.emote_rooms` lists the room packs you turned on everywhere. A sticker is sent as
//! an `m.sticker` event pointing at the pack's picture, so nothing is uploaded when sending.

use anyhow::{bail, Result};
use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState;
use matrix_sdk::ruma::events::room::ImageInfo;
use matrix_sdk::ruma::events::sticker::StickerEventContent;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::{OwnedMxcUri, OwnedRoomId};
use matrix_sdk::{Client, Room};
use serde_json::{json, Map, Value};

const USER: &str = "im.ponies.user_emotes";
const ROOM: &str = "im.ponies.room_emotes";
const ENABLED: &str = "im.ponies.emote_rooms";
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Sticker {
    pub shortcode: String,
    pub url: String,
    pub body: String,
    pub info: Value,
}

#[derive(Clone, Debug)]
pub struct Pack {
    pub name: String,
    pub own: bool,
    pub stickers: Vec<Sticker>,
}

/// The pictures of a pack that may be used as stickers.
fn parse_images(pack: &Value) -> Vec<Sticker> {
    let pack_usage: Vec<String> = pack.pointer("/pack/usage").and_then(|u| u.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let pack_ok = pack_usage.is_empty() || pack_usage.iter().any(|u| u == "sticker");
    let Some(images) = pack.get("images").and_then(|i| i.as_object()) else { return vec![] };
    let mut out: Vec<Sticker> = images
        .iter()
        .filter_map(|(code, img)| {
            let url = img.get("url")?.as_str()?.to_string();
            if !url.starts_with("mxc://") {
                return None;
            }
            let usage: Vec<&str> = img.get("usage").and_then(|u| u.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
            let ok = if usage.is_empty() { pack_ok } else { usage.contains(&"sticker") };
            ok.then(|| Sticker { shortcode: code.clone(), url, body: img.get("body").and_then(|b| b.as_str()).unwrap_or(code).to_string(), info: img.get("info").cloned().unwrap_or(json!({})) })
        })
        .collect();
    out.sort_by(|a, b| a.shortcode.cmp(&b.shortcode));
    out
}

/// The phone's own copy, for showing only (never to change and send back: see whole.rs).
async fn kept(client: &Client, kind: &str) -> Result<Option<Value>> {
    Ok(super::whole::kept(client, kind).await?.and_then(|text| serde_json::from_str(&text).ok()))
}

async fn room_packs(room: &Room, only: Option<&[String]>) -> Vec<(String, Value)> {
    let Ok(events) = room.get_state_events(StateEventType::from(ROOM)).await else { return vec![] };
    events
        .into_iter()
        .filter_map(|e| {
            let json = match e {
                RawAnySyncOrStrippedState::Sync(r) => r.json().get().to_string(),
                RawAnySyncOrStrippedState::Stripped(r) => r.json().get().to_string(),
            };
            let v: Value = serde_json::from_str(&json).ok()?;
            let key = v.get("state_key")?.as_str()?.to_string();
            if only.is_some_and(|o| !o.contains(&key)) {
                return None;
            }
            Some((key, v.get("content")?.clone()))
        })
        .collect()
}

/// Your own pack, the packs you enabled from other rooms, and this room's packs. The second value
/// is why your own pack isn't known, when neither the server nor the phone's copy tells.
pub async fn packs(client: &Client, room: Option<&Room>) -> (Vec<Pack>, Option<String>) {
    let mut out = Vec::new();
    let mut unread = None;
    // From the server: a sticker added a moment ago isn't in the phone's copy before the next sync.
    let mine = match super::whole::read(client, USER).await {
        Ok(map) => Value::Object(map),
        Err(why) => match kept(client, USER).await {
            Ok(Some(v)) => v,
            _ => {
                unread = Some(why);
                json!({})
            }
        },
    };
    out.push(Pack { name: "".into(), own: true, stickers: parse_images(&mine) });
    let enabled = kept(client, ENABLED).await.ok().flatten().unwrap_or(json!({}));
    let mut seen = std::collections::HashSet::new();
    if let Some(rooms) = enabled.get("rooms").and_then(|r| r.as_object()) {
        for (room_id, keys) in rooms {
            let Ok(rid) = OwnedRoomId::try_from(room_id.as_str()) else { continue };
            let Some(r) = client.get_room(&rid) else { continue };
            let keys: Vec<String> = keys.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
            for (key, content) in room_packs(&r, Some(&keys)).await {
                let k = format!("{room_id}|{key}");
                if seen.insert(k) {
                    let name = content.pointer("/pack/display_name").and_then(|n| n.as_str()).map(str::to_string).or_else(|| r.cached_display_name().map(|n| n.to_string())).unwrap_or_else(|| key.clone());
                    out.push(Pack { name, own: false, stickers: parse_images(&content) });
                }
            }
        }
    }
    if let Some(room) = room {
        for (key, content) in room_packs(room, None).await {
            let k = format!("{}|{key}", room.room_id());
            if seen.insert(k) {
                let name = content.pointer("/pack/display_name").and_then(|n| n.as_str()).map(str::to_string).unwrap_or_default();
                out.push(Pack { name, own: false, stickers: parse_images(&content) });
            }
        }
    }
    out.retain(|p| p.own || !p.stickers.is_empty());
    (out, unread)
}

/// The `m.sticker` content for [s].
pub fn content(s: &Sticker) -> Result<StickerEventContent> {
    let url = OwnedMxcUri::from(s.url.as_str());
    let info: ImageInfo = serde_json::from_value(s.info.clone()).unwrap_or_default();
    Ok(StickerEventContent::new(s.body.clone(), info, url))
}

/// A shortcode other apps accept (letters, digits, "-" and "_") that the pack doesn't use yet.
fn free_shortcode(images: &serde_json::Map<String, Value>, body: &str) -> String {
    let base: String = body.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '_' }).collect::<String>().trim_matches('_').chars().take(24).collect();
    let base = if base.is_empty() { "sticker".to_string() } else { base };
    let mut code = base.clone();
    let mut n = 2;
    while images.contains_key(&code) {
        code = format!("{base}_{n}");
        n += 1;
    }
    code
}

/// Puts a picture in the pack; false when it is there already.
fn put(pack: &mut Map<String, Value>, url: &str, body: &str, info: Value) -> Result<bool> {
    let images = super::whole::inner(pack, "images")?;
    if images.values().any(|i| i.get("url").and_then(|u| u.as_str()) == Some(url)) {
        return Ok(false);
    }
    let code = free_shortcode(images, body);
    images.insert(code, json!({ "url": url, "body": body, "info": info, "usage": ["sticker"] }));
    Ok(true)
}

/// Takes a picture out of the pack; false when it isn't there (any more).
fn take(pack: &mut Map<String, Value>, shortcode: &str) -> Result<bool> {
    if !pack.contains_key("images") {
        return Ok(false);
    }
    Ok(super::whole::inner(pack, "images")?.remove(shortcode).is_some())
}

/// Adds a picture that is already on a homeserver (a sticker someone sent) to your own pack.
pub async fn add_existing(client: &Client, url: &str, body: &str, info: Value) -> Result<()> {
    if !url.starts_with("mxc://") {
        bail!("{}", crate::i18n::t("Couldn't add the sticker"));
    }
    super::whole::change(client, USER, |pack| put(pack, url, body, info)).await
}

/// Uploads a picture from the phone (pack pictures are never encrypted) into your own pack.
pub async fn add_file(client: &Client, data: Vec<u8>, mime: &str, name: &str, width: u32, height: u32) -> Result<()> {
    if !mime.starts_with("image/") {
        bail!("{}", crate::i18n::t("That file isn't a picture"));
    }
    if data.len() > MAX_BYTES {
        bail!("{}", crate::i18n::t("That picture is too big for a sticker (2 MB at most)"));
    }
    let m: mime::Mime = mime.parse()?;
    let size = data.len();
    let resp = client.media().upload(&m, data, None).await?;
    let info = json!({ "mimetype": mime, "size": size, "w": width, "h": height });
    add_existing(client, resp.content_uri.as_str(), name, info).await
}

/// Takes a sticker out of your own pack. The picture itself stays on the homeserver.
pub async fn remove(client: &Client, shortcode: &str) -> Result<()> {
    super::whole::change(client, USER, |pack| take(pack, shortcode)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack() -> Map<String, Value> {
        serde_json::from_value(json!({
            "images": {
                "fox": {"url": "mxc://example.org/fox", "body": "Fox", "com.example.extra": 7},
                "owl": {"url": "mxc://example.org/owl", "body": "Owl"},
                "lantern": {"url": "mxc://example.org/lantern", "body": "Lantern"}
            },
            "pack": {"display_name": "Mine", "attribution": "Me"},
            "com.example.other": [1, 2]
        }))
        .unwrap()
    }

    #[test]
    fn a_fourth_leaves_the_three() {
        let (mut p, old) = (pack(), pack());
        assert!(put(&mut p, "mxc://example.org/new", "Fox", json!({"w": 2})).unwrap());
        let images = p["images"].as_object().unwrap();
        assert_eq!(images.len(), 4);
        assert_eq!(images["fox_2"], json!({"url": "mxc://example.org/new", "body": "Fox", "info": {"w": 2}, "usage": ["sticker"]}));
        for k in ["fox", "owl", "lantern"] {
            assert_eq!(images[k], old["images"][k]);
        }
        assert_eq!((&p["pack"], &p["com.example.other"]), (&old["pack"], &old["com.example.other"]));
        // The same picture twice: nothing to write.
        assert!(!put(&mut p, "mxc://example.org/new", "Again", json!({})).unwrap());
    }

    #[test]
    fn one_out_and_the_rest_stays() {
        let mut p = pack();
        assert!(take(&mut p, "owl").unwrap());
        assert!(!take(&mut p, "owl").unwrap());
        let mut old = pack();
        old["images"].as_object_mut().unwrap().remove("owl");
        assert_eq!(p, old);
        assert!(!take(&mut Map::new(), "owl").unwrap());
    }

    #[test]
    fn an_unknown_form_is_left_alone() {
        let mut p: Map<String, Value> = serde_json::from_value(json!({"images": ["fox"]})).unwrap();
        assert!(put(&mut p, "mxc://example.org/new", "New", json!({})).is_err());
        assert!(take(&mut p, "fox").is_err());
        assert_eq!(Value::Object(p), json!({"images": ["fox"]}));
    }
}
