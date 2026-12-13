// SPDX-License-Identifier: GPL-3.0-only
//! One line of text for any timeline content: chat list previews, notices and
//! placeholders for message types not drawn yet (Describe.kt).

use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk_ui::timeline::{AnyOtherStateEventContentChange, MembershipChange, MsgLikeKind, TimelineItemContent};

pub fn message_type(msgtype: &MessageType) -> String {
    match msgtype {
        MessageType::Image(i) => caption_or("📷 Photo", i.caption()),
        MessageType::Video(v) => caption_or("🎬 Video", v.caption()),
        MessageType::Audio(a) if a.voice.is_some() => "🎤 Voice message".into(),
        MessageType::Audio(a) => caption_or("🎵 Audio", a.caption()),
        MessageType::File(f) => format!("📎 {}", f.filename()),
        MessageType::Location(l) => format!("📍 {}", l.body),
        MessageType::Emote(e) => format!("* {}", e.body),
        MessageType::Notice(n) => n.body.clone(),
        MessageType::Text(t) => t.body.clone(),
        other => other.body().to_string(),
    }
}

fn caption_or(label: &str, caption: Option<&str>) -> String {
    match caption {
        Some(c) if !c.is_empty() => format!("{label}: {c}"),
        _ => label.to_string(),
    }
}

/// `who` is the sender's display name (for state events).
pub fn content(c: &TimelineItemContent, who: &str) -> String {
    match c {
        TimelineItemContent::MsgLike(m) => match &m.kind {
            MsgLikeKind::Message(msg) => message_type(msg.msgtype()),
            MsgLikeKind::Sticker(_) => "Sticker".into(),
            MsgLikeKind::Poll(p) => p.fallback_text().map(|q| format!("📊 {q}")).unwrap_or_else(|| "📊 Poll".into()),
            MsgLikeKind::Redacted => "Message deleted".into(),
            MsgLikeKind::UnableToDecrypt(_) => "🔒 Waiting for this message".into(),
            MsgLikeKind::LiveLocation(_) => "📍 Live location".into(),
            _ => "Unsupported message".into(),
        },
        TimelineItemContent::MembershipChange(m) => {
            let target = m.display_name().unwrap_or_else(|| m.user_id().to_string());
            match m.change() {
                Some(MembershipChange::Joined) => format!("{target} joined"),
                Some(MembershipChange::Left) => format!("{target} left"),
                Some(MembershipChange::Invited) => format!("{who} invited {target}"),
                Some(MembershipChange::InvitationAccepted) => format!("{target} accepted the invite"),
                Some(MembershipChange::Kicked) | Some(MembershipChange::KickedAndBanned) => format!("{who} removed {target}"),
                Some(MembershipChange::Banned) => format!("{who} banned {target}"),
                Some(MembershipChange::Unbanned) => format!("{who} unbanned {target}"),
                _ => format!("{target}'s membership changed"),
            }
        }
        TimelineItemContent::ProfileChange(_) => format!("{who} changed their profile"),
        TimelineItemContent::OtherState(s) => match s.content() {
            AnyOtherStateEventContentChange::RoomCreate(_) => format!("{who} created the room"),
            AnyOtherStateEventContentChange::RoomEncryption(_) => "Messages here are end-to-end encrypted".into(),
            AnyOtherStateEventContentChange::RoomName(_) => format!("{who} changed the room name"),
            AnyOtherStateEventContentChange::RoomTopic(_) => format!("{who} changed the topic"),
            AnyOtherStateEventContentChange::RoomAvatar(_) => format!("{who} changed the room picture"),
            _ => format!("{who} changed the room settings"),
        },
        _ => "Unsupported message".into(),
    }
}
