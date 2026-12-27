// SPDX-License-Identifier: GPL-3.0-only
//! Account data that is changed as a whole: the server has no "add one", the app sends the whole
//! object back. So the object it starts from must be the one the server has now. A read that failed,
//! an answer that isn't the server's, or the phone's own copy before the first sync is no reason to
//! believe there is nothing yet: then nothing is written and the reason is said.

use anyhow::Result;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::ruma::api::client::config::{get_global_account_data, set_global_account_data};
use matrix_sdk::ruma::api::error::{DeserializationError, ErrorBody, ErrorKind, IntoHttpError};
use matrix_sdk::ruma::api::path_builder::PathBuilder;
use matrix_sdk::ruma::api::{IncomingResponse, Metadata, OutgoingRequest};
use matrix_sdk::ruma::events::{AnyGlobalAccountDataEventContent, GlobalAccountDataEventType};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::exports::http;
use matrix_sdk::ruma::{OwnedServerName, RoomId, RoomOrAliasId, UserId};
use matrix_sdk::{Client, HttpError, Room, RoomState};
use serde_json::{json, Map, Value};

use crate::i18n::{f, t};
use crate::ui::util::{humanize, Said};

pub const IGNORED: &str = "m.ignored_user_list";
const DIRECT: &str = "m.direct";

/// Reading, changing and writing belong together: two changes at the same time would each start
/// from the same object, and the last one would undo the first.
pub(super) static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Someone is waiting for the answer: the library's own patience (it goes on trying) is too long here.
pub(super) fn patience() -> RequestConfig {
    RequestConfig::new().retry_limit(2).timeout(std::time::Duration::from_secs(12))
}

/// Why there is no good answer, in plain words.
pub(super) fn why(e: HttpError) -> String {
    let api = e.as_client_api_error().map(|a| {
        let said = match &a.body {
            ErrorBody::Standard(s) => s.message.trim().to_string(),
            _ => String::new(),
        };
        if said.is_empty() { format!("HTTP {}", a.status_code.as_u16()) } else { said }
    });
    match (api, &e) {
        (Some(said), _) => said,
        (None, HttpError::Api(_)) => t("the answer isn't one of a Matrix server").to_string(),
        _ => humanize(&e.into()),
    }
}

/// The library's own request, but with the answer as the server sent it: the library reads a 200 without a word
/// (and a 204) as "{}", and then nothing tells it from an account that has nothing yet.
#[derive(Clone, Debug)]
struct Get(get_global_account_data::v3::Request);

type Inner = get_global_account_data::v3::Request;

impl Metadata for Get {
    const METHOD: http::Method = Inner::METHOD;
    const RATE_LIMITED: bool = Inner::RATE_LIMITED;
    type Authentication = <Inner as Metadata>::Authentication;
    type PathBuilder = <Inner as Metadata>::PathBuilder;
    const PATH_BUILDER: Self::PathBuilder = Inner::PATH_BUILDER;
}

impl OutgoingRequest for Get {
    type Body = <Inner as OutgoingRequest>::Body;
    type EndpointError = <Inner as OutgoingRequest>::EndpointError;
    type IncomingResponse = Got;

    fn try_into_http_request_inner(self, base_url: &str, input: <Self::PathBuilder as PathBuilder>::Input<'_>) -> std::result::Result<http::Request<Self::Body>, IntoHttpError> {
        self.0.try_into_http_request_inner(base_url, input)
    }
}

struct Got(Map<String, Value>);

impl IncomingResponse for Got {
    type EndpointError = <Inner as OutgoingRequest>::EndpointError;

    fn try_from_http_response_inner(answer: http::Response<&[u8]>) -> std::result::Result<Self, DeserializationError> {
        said(answer.status().as_u16(), answer.body()).map(Self).map_err(Into::into)
    }
}

/// What the account has: only a 200 with a JSON object says it.
fn said(status: u16, body: &[u8]) -> serde_json::Result<Map<String, Value>> {
    if status != 200 {
        return Err(serde::de::Error::custom("not a 200"));
    }
    serde_json::from_slice(body)
}

/// The object to start from. `kept` is the phone's own copy: a server that answers with an empty object while there
/// is something in the copy isn't believed.
fn object(answer: Option<Map<String, Value>>, kept: Option<&str>) -> std::result::Result<Map<String, Value>, String> {
    let had = kept.and_then(|k| serde_json::from_str::<Map<String, Value>>(k).ok()).is_some_and(|m| !m.is_empty());
    if answer.as_ref().is_some_and(|m| m.is_empty()) && had {
        return Err(t("the answer was empty").to_string());
    }
    Ok(answer.unwrap_or_default())
}

/// The phone's own copy, as the last sync left it.
pub async fn kept(client: &Client, kind: &str) -> Result<Option<String>> {
    Ok(client.account().account_data_raw(GlobalAccountDataEventType::from(kind)).await?.map(|r| r.json().get().to_string()))
}

/// What the server has now; empty only when it says that there is none. The error is the reason.
pub async fn read(client: &Client, kind: &str) -> std::result::Result<Map<String, Value>, String> {
    let me = client.user_id().ok_or_else(|| t("Sign in first").to_string())?;
    let request = Get(Inner::new(me.to_owned(), GlobalAccountDataEventType::from(kind)));
    let answer = match client.send(request).with_request_config(patience()).await {
        Ok(got) => Some(got.0),
        Err(e) if nothing_yet(&e) => None,
        Err(e) => return Err(why(e)),
    };
    let own = kept(client, kind).await.ok().flatten();
    object(answer, own.as_deref())
}

/// The server's own word that the account has none of these.
fn nothing_yet(e: &HttpError) -> bool {
    e.as_client_api_error().is_some_and(|a| a.status_code == http::StatusCode::NOT_FOUND) && matches!(e.client_api_error_kind(), Some(ErrorKind::NotFound))
}

fn unread(why: String) -> Said {
    Said(f("Nothing was changed, because what your server has now couldn't be read: {reason}", &[("reason", &why)]))
}

/// Changes the object the server has now. `change` says whether there is anything to write.
pub async fn change(client: &Client, kind: &str, change: impl FnOnce(&mut Map<String, Value>) -> Result<bool>) -> Result<()> {
    let _one = ONE_AT_A_TIME.lock().await;
    let mut map = read(client, kind).await.map_err(unread)?;
    if change(&mut map)? {
        let raw: Raw<AnyGlobalAccountDataEventContent> = Raw::from_json(serde_json::value::to_raw_value(&map)?);
        let me = client.user_id().ok_or_else(|| Said::t("Sign in first"))?;
        let request = set_global_account_data::v3::Request::new_raw(me.to_owned(), GlobalAccountDataEventType::from(kind), raw);
        if let Err(e) = client.send(request).with_request_config(patience()).await {
            let refused = e.as_client_api_error().is_some();
            let why = why(e);
            let said = if refused { "Your server didn't take the change: {reason}" } else { "It isn't known whether your server took the change: {reason}" };
            return Err(Said(f(said, &[("reason", &why)])).into());
        }
    }
    Ok(())
}

/// The object `key` inside `map`; there from now on, but never put over something that isn't one.
pub fn inner<'a>(map: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut Map<String, Value>> {
    map.entry(key).or_insert(json!({})).as_object_mut().ok_or_else(|| Said::t("Nothing was changed: what your server has is in a form ChatCtrl doesn't know.").into())
}

fn put_ignored(map: &mut Map<String, Value>, user: &str, on: bool) -> Result<bool> {
    if !on && !map.contains_key("ignored_users") {
        return Ok(false);
    }
    let users = inner(map, "ignored_users")?;
    Ok(if !on {
        users.remove(user).is_some()
    } else if users.contains_key(user) {
        false
    } else {
        users.insert(user.to_string(), json!({}));
        true
    })
}

pub async fn ignore(client: &Client, user: &UserId, on: bool) -> Result<()> {
    change(client, IGNORED, |map| put_ignored(map, user.as_str(), on)).await
}

/// The people you ignore, from the server; without an answer the phone's own copy, if there is one.
pub async fn ignored(client: &Client) -> std::result::Result<Vec<String>, String> {
    let map = match read(client, IGNORED).await {
        Ok(m) => m,
        Err(why) => serde_json::from_str(&kept(client, IGNORED).await.ok().flatten().ok_or_else(|| why.clone())?).map_err(|_| why)?,
    };
    Ok(map.get("ignored_users").and_then(|u| u.as_object()).map(|u| u.keys().cloned().collect()).unwrap_or_default())
}

/// `mine` has every direct chat that `theirs` has.
fn has_all(mine: &Map<String, Value>, theirs: &Map<String, Value>) -> bool {
    let rooms = |v: &Value| v.as_array().cloned().unwrap_or_default();
    theirs.iter().all(|(user, list)| {
        let own = mine.get(user).map(rooms).unwrap_or_default();
        rooms(list).iter().all(|room| own.contains(room))
    })
}

/// The library writes the list of direct chats (m.direct) back as a whole by itself: when you accept an invitation to
/// one, from the phone's copy, and when you start one, from an answer in which a 200 without a word counts as an empty
/// list. So nothing of that starts before the server's list has been read well and, for the first, the copy has all of it.
async fn direct_is_known(client: &Client, from_copy: bool) -> Result<()> {
    let theirs = read(client, DIRECT).await.map_err(unread)?;
    if !from_copy {
        return Ok(());
    }
    // Something that was added a moment ago, or before the first sync: it comes by itself.
    for _ in 0..20 {
        let mine = kept(client, DIRECT).await?.and_then(|k| serde_json::from_str(&k).ok()).unwrap_or_default();
        if has_all(&mine, &theirs) {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    Err(Said::t("Nothing was changed: the list of your direct chats hasn't arrived here yet. Try again in a moment.").into())
}

/// An encrypted direct chat with `user`.
pub async fn create_dm(client: &Client, user: &UserId) -> Result<Room> {
    let _one = ONE_AT_A_TIME.lock().await;
    direct_is_known(client, false).await?;
    Ok(client.create_dm(user).await?)
}

/// An invitation to a direct chat.
async fn direct_invite(client: &Client, id: &RoomId) -> Option<Room> {
    let room = client.get_room(id).filter(|r| r.state() == RoomState::Invited)?;
    room.is_direct().await.unwrap_or(true).then_some(room)
}

/// Accepts an invitation.
pub async fn accept(room: &Room) -> Result<()> {
    let client = room.client();
    let Some(direct) = direct_invite(&client, room.room_id()).await else { return Ok(room.join().await?) };
    let _one = ONE_AT_A_TIME.lock().await;
    direct_is_known(&client, true).await?;
    in_it(direct.join().await, &direct)
}

/// Leaves a room or declines an invitation. The library forgets a declined one, and takes it out of the list of direct
/// chats when the phone's copy has it there: from that copy, as when accepting.
pub async fn leave(room: &Room) -> Result<()> {
    if room.state() != RoomState::Invited || room.direct_targets_length() == 0 {
        return Ok(room.leave().await?);
    }
    let _one = ONE_AT_A_TIME.lock().await;
    direct_is_known(&room.client(), true).await?;
    Ok(room.leave().await?)
}

/// You are in the room, even when the list of direct chats couldn't be written after that.
fn in_it(res: matrix_sdk::Result<()>, room: &Room) -> Result<()> {
    match res {
        Err(e) if room.state() != RoomState::Joined => Err(e.into()),
        _ => Ok(()),
    }
}

/// Joins a room by its address or ID; one you were invited to may be a direct chat.
pub async fn join(client: &Client, target: &RoomOrAliasId, via: &[OwnedServerName]) -> Result<Room> {
    let id = match <&RoomId>::try_from(target) {
        Ok(id) => Some(id.to_owned()),
        Err(_) if client.invited_rooms().is_empty() => None,
        Err(alias) => Some(client.resolve_room_alias(alias).await?.room_id),
    };
    let direct = match id {
        Some(id) => direct_invite(client, &id).await,
        None => None,
    };
    let Some(direct) = direct else { return Ok(client.join_room_by_id_or_alias(target, via).await?) };
    let _one = ONE_AT_A_TIME.lock().await;
    direct_is_known(client, true).await?;
    in_it(client.join_room_by_id_or_alias(target, via).await.map(|_| ()), &direct)?;
    Ok(direct)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_servers_own_no_is_nothing() {
        let obj = |s: &str| serde_json::from_str::<Map<String, Value>>(s).unwrap();
        assert!(object(None, None).unwrap().is_empty());
        assert!(object(None, Some(r#"{"a":1}"#)).unwrap().is_empty());
        assert_eq!(object(Some(obj(r#"{"images":{},"x":1}"#)), None).unwrap().len(), 2);
        assert!(object(Some(Map::new()), None).unwrap().is_empty());
        assert!(object(Some(Map::new()), Some("{}")).unwrap().is_empty());
        assert!(object(Some(Map::new()), Some(r#"{"images":{}}"#)).is_err());
    }

    /// The whole way of an answer, as the library hands it over.
    #[test]
    fn only_a_200_with_an_object_or_a_matrix_404_starts_a_change() {
        use matrix_sdk::ruma::api::IncomingResponseExt;
        let read = |status: u16, body: &'static str| {
            let answer = http::Response::builder().status(status).body(body.as_bytes()).unwrap();
            match Got::try_from_http_response(answer).map_err(HttpError::from) {
                Ok(got) => Ok(Some(got.0.len())),
                Err(e) if nothing_yet(&e) => Ok(None),
                Err(_) => Err(()),
            }
        };
        assert_eq!(read(200, r#"{"images":{},"x":1}"#), Ok(Some(2)));
        assert_eq!(read(200, "{}"), Ok(Some(0)));
        assert_eq!(read(404, r#"{"errcode":"M_NOT_FOUND","error":"Account data not found"}"#), Ok(None));
        for (status, body) in [
            (200, ""), (200, " "), (200, "null"), (200, "[]"), (200, "\"x\""), (200, "3"), (200, "<html></html>"), (200, "{\"a\":"),
            (204, ""), (204, "{}"), (202, "{}"), (304, ""),
            (404, ""), (404, "<html></html>"), (404, "{}"), (404, r#"{"errcode":"M_UNRECOGNIZED","error":"x"}"#),
            (401, r#"{"errcode":"M_UNKNOWN_TOKEN","error":"x"}"#), (500, r#"{"errcode":"M_NOT_FOUND","error":"x"}"#), (502, "<html></html>"),
        ] {
            assert_eq!(read(status, body), Err(()), "{status} {body}");
        }
    }

    #[test]
    fn a_copy_without_all_direct_chats_is_not_enough() {
        let obj = |s: &str| serde_json::from_str::<Map<String, Value>>(s).unwrap();
        let theirs = obj(r#"{"@a:example.org":["!1:x","!2:x"],"@b:example.org":["!3:x"]}"#);
        assert!(has_all(&theirs, &theirs) && has_all(&Map::new(), &Map::new()));
        assert!(has_all(&obj(r#"{"@a:example.org":["!2:x","!1:x"],"@b:example.org":["!3:x","!4:x"],"@c:example.org":[]}"#), &theirs));
        assert!(!has_all(&Map::new(), &theirs));
        assert!(!has_all(&obj(r#"{"@a:example.org":["!1:x"],"@b:example.org":["!3:x"]}"#), &theirs));
    }

    #[test]
    fn ignoring_keeps_the_others_and_unknown_fields() {
        let mut m = serde_json::from_str::<Map<String, Value>>(r#"{"ignored_users":{"@a:example.org":{"since":3}},"other":true}"#).unwrap();
        assert!(put_ignored(&mut m, "@b:example.org", true).unwrap());
        assert!(!put_ignored(&mut m, "@b:example.org", true).unwrap());
        assert_eq!(Value::Object(m.clone()), json!({"ignored_users":{"@a:example.org":{"since":3},"@b:example.org":{}},"other":true}));
        assert!(put_ignored(&mut m, "@b:example.org", false).unwrap());
        assert!(!put_ignored(&mut m, "@b:example.org", false).unwrap());
        assert_eq!(Value::Object(m), json!({"ignored_users":{"@a:example.org":{"since":3}},"other":true}));
        let mut none = Map::new();
        assert!(!put_ignored(&mut none, "@b:example.org", false).unwrap());
        assert!(none.is_empty());
        assert!(put_ignored(&mut none, "@b:example.org", true).unwrap());
        let mut odd = serde_json::from_str::<Map<String, Value>>(r#"{"ignored_users":["@a:example.org"]}"#).unwrap();
        assert!(put_ignored(&mut odd, "@b:example.org", true).is_err());
        assert_eq!(Value::Object(odd), json!({"ignored_users":["@a:example.org"]}));
    }
}
