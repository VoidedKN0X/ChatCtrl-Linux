// SPDX-License-Identifier: GPL-3.0-only
//! Editing a message that was sent: whether it is a text or the words under a picture, also when it isn't loaded, and
//! what the server refuses without anything showing it: an edit, a reaction, a vote, a deletion. The library keeps those in
//! the chat's queue, where they aren't seen and hold up everything written after them. They're taken out, and the words of
//! an edit go back to the box. (A refused message stays: it says so itself, and can be tried again.)

use matrix_sdk::config::RequestConfig;
use matrix_sdk::room::edit::EditedContent;
use matrix_sdk::ruma::events::room::message::{MessageType, Relation, RoomMessageEventContent, RoomMessageEventContentWithoutRelation};
use matrix_sdk::ruma::events::{AnyMessageLikeEventContent, AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{EventId, OwnedEventId};
use matrix_sdk::send_queue::LocalEchoContent;
use matrix_sdk::Room;
use matrix_sdk_ui::timeline::{Timeline, TimelineEventItemId};

/// The words under a picture, video, sound or file ("" when it has none); None for every other message.
pub fn caption(m: &MessageType) -> Option<String> {
    let c = match m {
        MessageType::Image(i) => i.caption(),
        MessageType::Video(v) => v.caption(),
        MessageType::Audio(a) => a.caption(),
        MessageType::File(f) => f.caption(),
        _ => return None,
    };
    Some(c.unwrap_or("").to_string())
}

/// Whether an edit of this message is one of a caption. None when that can't be told: deleted, not readable, no message.
fn of_caption(ev: &Raw<AnySyncTimelineEvent>) -> Option<bool> {
    match ev.deserialize().ok()? {
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(SyncMessageLikeEvent::Original(m))) => Some(caption(&m.content.msgtype).is_some()),
        _ => None,
    }
}

/// The same for a message that may not be loaded. (Never guessed: a text sent for a caption takes the picture's place.)
pub async fn is_caption(room: Room, id: OwnedEventId) -> Option<bool> {
    let ev = room.load_or_fetch_event(&id, Some(RequestConfig::short_retry())).await.ok()?;
    of_caption(ev.raw())
}

/// The edit itself, of a message that is loaded or not.
pub async fn send(tl: &Timeline, id: &TimelineEventItemId, caption: bool, words: &str, text: RoomMessageEventContentWithoutRelation) -> anyhow::Result<()> {
    let new = if caption {
        EditedContent::MediaCaption { caption: Some(words.to_string()).filter(|c| !c.is_empty()), formatted_caption: None, mentions: None }
    } else {
        EditedContent::RoomMessage(text)
    };
    match id {
        TimelineEventItemId::EventId(e) => {
            let content = tl.room().make_edit_event(e, new).await?;
            tl.send(content).await?;
        }
        _ => tl.edit(id, new).await?,
    }
    Ok(())
}

/// What an edit says: the message, whether it's a caption, the words.
pub struct Edit {
    pub id: OwnedEventId,
    pub caption: bool,
    pub words: String,
}

fn edit_in(c: &RoomMessageEventContent) -> Option<Edit> {
    let Some(Relation::Replacement(r)) = &c.relates_to else { return None };
    let m = &r.new_content.msgtype;
    let under = caption(m);
    Some(Edit { id: r.event_id.clone(), caption: under.is_some(), words: under.unwrap_or_else(|| m.body().to_string()) })
}

/// What was refused and isn't seen in the chat.
enum Unseen {
    Edit(Edit),
    /// A reaction or a vote.
    Other,
}

fn unseen(c: &AnyMessageLikeEventContent) -> Option<Unseen> {
    match c {
        AnyMessageLikeEventContent::RoomMessage(m) => edit_in(m).map(Unseen::Edit),
        AnyMessageLikeEventContent::Reaction(_) | AnyMessageLikeEventContent::UnstablePollResponse(_) | AnyMessageLikeEventContent::UnstablePollEnd(_) => Some(Unseen::Other),
        _ => None,
    }
}

/// Takes what was refused out of the chat's queue: whether there was something, and the edit in it. Edits only when `free`,
/// and one at a time, as there is one box. What waits for the connection stays there and is sent later.
pub async fn take_refused(room: Room, free: bool) -> (bool, Option<Edit>) {
    let Ok((waiting, _)) = room.send_queue().subscribe().await else { return (false, None) };
    let mut some = false;
    for w in waiting {
        let (handle, edit) = match w.content {
            LocalEchoContent::Event { serialized_event, send_handle, send_error: Some(_) } => match serialized_event.deserialize().ok().and_then(|c| unseen(&c)) {
                Some(Unseen::Edit(e)) if free => (send_handle, Some(e)),
                Some(Unseen::Other) => (send_handle, None),
                _ => continue,
            },
            LocalEchoContent::Redaction { send_handle, send_error: Some(_), .. } => (send_handle, None),
            _ => continue,
        };
        // (Not when it went out after all.)
        if handle.abort().await.unwrap_or(false) {
            some = true;
            if edit.is_some() {
                return (true, edit);
            }
        }
    }
    (some, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn event(content: Value) -> Raw<AnySyncTimelineEvent> {
        event_of("m.room.message", content)
    }

    fn event_of(kind: &str, content: Value) -> Raw<AnySyncTimelineEvent> {
        Raw::from_json_string(json!({"type": kind, "event_id": "$a:mock", "sender": "@a:mock", "origin_server_ts": 1, "content": content}).to_string()).unwrap()
    }

    fn picture(kind: &str) -> Value {
        json!({"msgtype": kind, "body": "Old words", "filename": "a.bin", "url": "mxc://mock/a"})
    }

    #[test]
    fn a_caption_only_where_there_is_something_above_it() {
        for kind in ["m.image", "m.video", "m.audio", "m.file"] {
            assert_eq!(of_caption(&event(picture(kind))), Some(true), "{kind}");
        }
        assert_eq!(of_caption(&event(json!({"msgtype": "m.text", "body": "a"}))), Some(false));
        assert_eq!(of_caption(&event(json!({"msgtype": "m.emote", "body": "a"}))), Some(false));
    }

    #[test]
    fn not_known_is_not_guessed() {
        assert_eq!(of_caption(&event(json!({}))), None, "deleted");
        assert_eq!(of_caption(&event_of("m.room.encrypted", json!({"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x", "session_id": "x", "sender_key": "x", "device_id": "x"}))), None);
        assert_eq!(of_caption(&event_of("m.sticker", json!({"body": "a", "url": "mxc://mock/a", "info": {}}))), None);
    }

    fn sent(new: Value, relation: Value) -> RoomMessageEventContent {
        let mut c = new.clone();
        c["m.relates_to"] = relation;
        c["m.new_content"] = new;
        serde_json::from_value(c).unwrap()
    }

    #[test]
    fn the_words_of_an_edit() {
        let edit = json!({"rel_type": "m.replace", "event_id": "$a:mock"});
        let e = edit_in(&sent(json!({"msgtype": "m.text", "body": "New *words*"}), edit.clone())).unwrap();
        assert_eq!((e.id.as_str(), e.caption, e.words.as_str()), ("$a:mock", false, "New *words*"));
        let e = edit_in(&sent(picture("m.image"), edit.clone())).unwrap();
        assert_eq!((e.caption, e.words.as_str()), (true, "Old words"));
        // A caption that was taken away: the file's name isn't the words.
        let e = edit_in(&sent(json!({"msgtype": "m.image", "body": "a.png", "url": "mxc://mock/a"}), edit)).unwrap();
        assert_eq!((e.caption, e.words.as_str()), (true, ""));
    }

    #[test]
    fn a_reaction_is_not_seen() {
        let c: matrix_sdk::ruma::events::reaction::ReactionEventContent =
            serde_json::from_value(json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$a:mock", "key": "a"}})).unwrap();
        assert!(matches!(unseen(&AnyMessageLikeEventContent::Reaction(c)), Some(Unseen::Other)));
    }

    #[test]
    fn other_messages_that_were_refused_stay() {
        let reply = json!({"m.in_reply_to": {"event_id": "$a:mock"}});
        assert!(unseen(&AnyMessageLikeEventContent::RoomMessage(sent(json!({"msgtype": "m.text", "body": "a"}), reply))).is_none());
        assert!(unseen(&AnyMessageLikeEventContent::RoomMessage(RoomMessageEventContent::text_plain("a"))).is_none());
    }
}
