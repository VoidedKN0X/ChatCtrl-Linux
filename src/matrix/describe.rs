// SPDX-License-Identifier: GPL-3.0-only
//! One line of text for any timeline content: chat list previews, notices and
//! placeholders for message types not drawn yet (Describe.kt).

use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk_ui::timeline::{AnyOtherStateEventContentChange, MembershipChange, MsgLikeKind, TimelineItemContent};

pub fn message_type(msgtype: &MessageType) -> String {
    match msgtype {
        MessageType::Image(i) => caption_or(crate::i18n::t("📷 Photo"), i.caption()),
        MessageType::Video(v) => caption_or(crate::i18n::t("🎬 Video"), v.caption()),
        MessageType::Audio(a) if a.voice.is_some() => crate::i18n::t("🎤 Voice message").into(),
        MessageType::Audio(a) => caption_or(crate::i18n::t("🎵 Audio"), a.caption()),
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

/// A name or picture change in words. `name`: the old and new display name when that changed.
fn profile(who: &str, user_id: &str, name: Option<(Option<&str>, Option<&str>)>, picture: bool) -> String {
    use crate::i18n::f;
    match name {
        // (Their name is already the new one: the first name they set reads better after the address.)
        Some((None, Some(new))) => f("{who} set their name to {name}", &[("who", &user_id), ("name", &new)]),
        Some((Some(old), None)) => f("{who} removed their display name", &[("who", &old)]),
        Some((Some(old), Some(new))) => f("{who} changed their name to {name}", &[("who", &old), ("name", &new)]),
        _ if picture => f("{who} changed their avatar", &[("who", &who)]),
        _ => f("{who} updated their profile", &[("who", &who)]),
    }
}

/// `who` is the sender's display name (for state events).
pub fn content(c: &TimelineItemContent, who: &str) -> String {
    match c {
        TimelineItemContent::MsgLike(m) => match &m.kind {
            MsgLikeKind::Message(msg) => message_type(msg.msgtype()),
            MsgLikeKind::Sticker(_) => crate::i18n::t("Sticker").into(),
            MsgLikeKind::Poll(p) => p.fallback_text().map(|q| format!("📊 {q}")).unwrap_or_else(|| crate::i18n::t("📊 Poll").into()),
            MsgLikeKind::Redacted => crate::i18n::t("Message deleted").into(),
            MsgLikeKind::UnableToDecrypt(_) => crate::i18n::t("🔒 Waiting for this message").into(),
            MsgLikeKind::LiveLocation(_) => crate::i18n::t("📍 Live location").into(),
            _ => crate::i18n::t("Unsupported message").into(),
        },
        TimelineItemContent::MembershipChange(m) => {
            let target = m.display_name().unwrap_or_else(|| m.user_id().to_string());
            match m.change() {
                Some(MembershipChange::Joined) => crate::i18n::f("{target} joined", &[("target", &target as &dyn std::fmt::Display)]),
                Some(MembershipChange::Left) => crate::i18n::f("{target} left", &[("target", &target as &dyn std::fmt::Display)]),
                Some(MembershipChange::Invited) => crate::i18n::f("{who} invited {target}", &[("who", &who as &dyn std::fmt::Display), ("target", &target as &dyn std::fmt::Display)]),
                Some(MembershipChange::InvitationAccepted) => crate::i18n::f("{target} accepted the invite", &[("target", &target as &dyn std::fmt::Display)]),
                Some(MembershipChange::Kicked) | Some(MembershipChange::KickedAndBanned) => crate::i18n::f("{who} removed {target}", &[("who", &who as &dyn std::fmt::Display), ("target", &target as &dyn std::fmt::Display)]),
                Some(MembershipChange::Banned) => crate::i18n::f("{who} banned {target}", &[("who", &who as &dyn std::fmt::Display), ("target", &target as &dyn std::fmt::Display)]),
                Some(MembershipChange::Unbanned) => crate::i18n::f("{who} unbanned {target}", &[("who", &who as &dyn std::fmt::Display), ("target", &target as &dyn std::fmt::Display)]),
                _ => crate::i18n::f("{target}'s membership changed", &[("target", &target as &dyn std::fmt::Display)]),
            }
        }
        TimelineItemContent::ProfileChange(p) => {
            let name = p.displayname_change().map(|c| (c.old.as_deref(), c.new.as_deref()));
            profile(who, p.user_id().as_str(), name, p.avatar_url_change().is_some())
        }
        TimelineItemContent::OtherState(s) => match s.content() {
            AnyOtherStateEventContentChange::RoomCreate(_) => crate::i18n::f("{who} created the room", &[("who", &who as &dyn std::fmt::Display)]),
            AnyOtherStateEventContentChange::RoomEncryption(_) => crate::i18n::t("Messages here are end-to-end encrypted").into(),
            AnyOtherStateEventContentChange::RoomName(_) => crate::i18n::f("{who} changed the room name", &[("who", &who as &dyn std::fmt::Display)]),
            AnyOtherStateEventContentChange::RoomTopic(_) => crate::i18n::f("{who} changed the topic", &[("who", &who as &dyn std::fmt::Display)]),
            AnyOtherStateEventContentChange::RoomAvatar(_) => crate::i18n::f("{who} changed the room picture", &[("who", &who as &dyn std::fmt::Display)]),
            _ => crate::i18n::f("{who} changed the room settings", &[("who", &who as &dyn std::fmt::Display)]),
        },
        // A call shows as one line, as on Android (who is in it is the call bar's and the chat list's job).
        TimelineItemContent::CallInvite => crate::i18n::t("📞 Call started").into(),
        TimelineItemContent::RtcNotification { .. } => crate::i18n::t("📞 Call").into(),
        _ => crate::i18n::t("Unsupported message").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::profile;

    #[test]
    fn name_and_picture_changes_say_what_changed() {
        assert_eq!(profile("Robin", "@r:example.org", Some((Some("Rob"), Some("Robin"))), true), "Rob changed their name to Robin");
        assert_eq!(profile("Robin", "@r:example.org", Some((None, Some("Robin"))), false), "@r:example.org set their name to Robin");
        assert_eq!(profile("@r:example.org", "@r:example.org", Some((Some("Robin"), None)), false), "Robin removed their display name");
        assert_eq!(profile("Robin", "@r:example.org", None, true), "Robin changed their avatar");
        assert_eq!(profile("Robin", "@r:example.org", None, false), "Robin updated their profile");
    }
}
