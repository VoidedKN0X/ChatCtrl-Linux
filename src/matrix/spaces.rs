// SPDX-License-Identifier: GPL-3.0-only
//! Making and managing spaces: what is sent to the server (the request for a new space, the
//! events that put a chat in a space or take it out) and what you may change in a space, from
//! its power levels. No UI here.

use matrix_sdk::ruma::api::client::room::create_room::v3::{CreationContent, Request as CreateRoomRequest, RoomPreset};
use matrix_sdk::ruma::api::client::room::create_room::RoomPowerLevelsContentOverride;
use matrix_sdk::ruma::api::client::room::Visibility;
use matrix_sdk::ruma::events::room::history_visibility::{HistoryVisibility, RoomHistoryVisibilityEventContent};
use matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels;
use matrix_sdk::ruma::events::{InitialStateEvent, StateEventType};
use matrix_sdk::ruma::room::RoomType;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{Int, ServerName, UserId};
use serde_json::{json, Value};

/// The request that makes a space, or None without a name. A space is a room of the type
/// `m.space` where only admins post (events_default 100, as Element does); it is never encrypted.
/// Private: only people who are invited can join, and moderators invite. Public: anyone who has
/// its link can join and look inside before joining.
pub fn create_request(name: &str, topic: &str, public: bool) -> Option<CreateRoomRequest> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut req = CreateRoomRequest::new();
    req.name = Some(name.to_string());
    let topic = topic.trim();
    if !topic.is_empty() {
        req.topic = Some(topic.to_string());
    }
    let mut creation = CreationContent::new();
    creation.room_type = Some(RoomType::Space);
    req.creation_content = Some(Raw::new(&creation).ok()?);
    let mut levels = RoomPowerLevelsContentOverride::new();
    levels.events_default = Some(Int::from(100));
    levels.invite = Some(Int::from(if public { 0 } else { 50 }));
    req.power_level_content_override = Some(Raw::new(&levels).ok()?);
    req.visibility = Visibility::Private;
    if public {
        req.preset = Some(RoomPreset::PublicChat);
        let history = InitialStateEvent::with_empty_state_key(RoomHistoryVisibilityEventContent::new(HistoryVisibility::WorldReadable));
        req.initial_state = vec![history.to_raw_any()];
    } else {
        req.preset = Some(RoomPreset::PrivateChat);
    }
    Some(req)
}

/// `m.space.child` in the space (state key: the chat's room ID): the chat is in the space.
pub fn child_content(server: &ServerName) -> Value {
    json!({ "via": [server.as_str()] })
}

/// `m.space.parent` in the chat (state key: the space's room ID): this space is the chat's main one.
pub fn parent_content(server: &ServerName) -> Value {
    json!({ "via": [server.as_str()], "canonical": true })
}

/// The content that takes a chat out of a space, or a space off a chat: an empty one.
pub fn removed_content() -> Value {
    json!({})
}

/// What you may change in a space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpacePerms {
    pub name: bool,
    pub topic: bool,
    pub picture: bool,
    /// Add chats to the space and take them out.
    pub chats: bool,
    pub invite: bool,
}

impl SpacePerms {
    pub fn any(&self) -> bool {
        self.name || self.topic || self.picture || self.chats || self.invite
    }
}

pub fn perms(levels: &RoomPowerLevels, me: &UserId) -> SpacePerms {
    SpacePerms {
        name: levels.user_can_send_state(me, StateEventType::RoomName),
        topic: levels.user_can_send_state(me, StateEventType::RoomTopic),
        picture: levels.user_can_send_state(me, StateEventType::RoomAvatar),
        chats: levels.user_can_send_state(me, StateEventType::SpaceChild),
        invite: levels.user_can_invite(me),
    }
}

/// Whether you may mark a space as the chat's own space, in the chat ([levels] are the chat's).
pub fn may_set_parent(levels: &RoomPowerLevels, me: &UserId) -> bool {
    levels.user_can_send_state(me, StateEventType::SpaceParent)
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::events::room::power_levels::{RoomPowerLevelsEventContent, RoomPowerLevelsSource};
    use matrix_sdk::ruma::events::TimelineEventType;
    use matrix_sdk::ruma::room_version_rules::AuthorizationRules;
    use matrix_sdk::ruma::{server_name, user_id, OwnedUserId};

    use super::*;

    fn json_of<T>(raw: &Option<Raw<T>>) -> Value {
        serde_json::from_str(raw.as_ref().expect("set").json().get()).expect("json")
    }

    /// A space as create_request makes it: alice is its admin, bob a moderator, carol a member.
    fn levels(public: bool, child_level: Option<i64>) -> RoomPowerLevels {
        let rules = AuthorizationRules::V11;
        let mut c = RoomPowerLevelsEventContent::new(&rules);
        c.events_default = Int::from(100);
        c.invite = Int::from(if public { 0 } else { 50 });
        c.users.insert(user_id!("@alice:example.org").to_owned(), Int::from(100));
        c.users.insert(user_id!("@bob:example.org").to_owned(), Int::from(50));
        if let Some(l) = child_level {
            c.events.insert(TimelineEventType::SpaceChild, Int::try_from(l).expect("level"));
        }
        RoomPowerLevels::new(RoomPowerLevelsSource::Original(c), &rules, Vec::<OwnedUserId>::new())
    }

    #[test]
    fn create_request_private_space() {
        let req = create_request("  Family  ", " Everything at home ", false).expect("request");
        assert_eq!(req.name.as_deref(), Some("Family"));
        assert_eq!(req.topic.as_deref(), Some("Everything at home"));
        assert_eq!(req.preset, Some(RoomPreset::PrivateChat));
        assert_eq!(req.visibility, Visibility::Private);
        assert_eq!(json_of(&req.creation_content), json!({ "type": "m.space" }));
        assert_eq!(json_of(&req.power_level_content_override), json!({ "events_default": 100, "invite": 50 }));
        // Never encrypted, nothing else set from the start.
        assert!(req.initial_state.is_empty());
        assert!(req.invite.is_empty());
        assert!(req.room_alias_name.is_none());
    }

    #[test]
    fn create_request_public_space() {
        let req = create_request("Example club", "", true).expect("request");
        assert_eq!(req.topic, None);
        assert_eq!(req.preset, Some(RoomPreset::PublicChat));
        assert_eq!(json_of(&req.creation_content), json!({ "type": "m.space" }));
        assert_eq!(json_of(&req.power_level_content_override), json!({ "events_default": 100, "invite": 0 }));
        let state: Vec<Value> = req.initial_state.iter().map(|e| serde_json::from_str(e.json().get()).expect("json")).collect();
        assert_eq!(state, vec![json!({ "type": "m.room.history_visibility", "state_key": "", "content": { "history_visibility": "world_readable" } })]);
        assert!(!state.iter().any(|e| e["type"] == "m.room.encryption"));
    }

    #[test]
    fn create_request_needs_a_name() {
        assert!(create_request("", "a topic", false).is_none());
        assert!(create_request("   ", "", true).is_none());
    }

    #[test]
    fn child_and_parent_contents() {
        let server = server_name!("example.org");
        assert_eq!(child_content(server), json!({ "via": ["example.org"] }));
        assert_eq!(parent_content(server), json!({ "via": ["example.org"], "canonical": true }));
        assert_eq!(removed_content(), json!({}));
        // The server reads them as the events they are.
        use matrix_sdk::ruma::events::space::child::SpaceChildEventContent;
        use matrix_sdk::ruma::events::space::parent::SpaceParentEventContent;
        let child: SpaceChildEventContent = serde_json::from_value(child_content(server)).expect("child");
        assert_eq!(child.via, vec![server.to_owned()]);
        assert!(!child.suggested);
        let parent: SpaceParentEventContent = serde_json::from_value(parent_content(server)).expect("parent");
        assert_eq!(parent.via, vec![server.to_owned()]);
        assert!(parent.canonical);
    }

    #[test]
    fn perms_follow_power_levels() {
        let l = levels(false, None);
        let all = SpacePerms { name: true, topic: true, picture: true, chats: true, invite: true };
        assert_eq!(perms(&l, user_id!("@alice:example.org")), all);
        // A moderator (50) reaches the default level for a space's settings.
        assert_eq!(perms(&l, user_id!("@bob:example.org")), all);
        let carol = perms(&l, user_id!("@carol:example.org"));
        assert_eq!(carol, SpacePerms::default());
        assert!(!carol.any());
        assert!(all.any());
    }

    #[test]
    fn perms_per_change() {
        // Adding chats is for admins only here; a public space lets every member invite.
        let l = levels(true, Some(100));
        let bob = perms(&l, user_id!("@bob:example.org"));
        assert!(bob.name && bob.topic && bob.picture && bob.invite);
        assert!(!bob.chats);
        assert!(perms(&l, user_id!("@alice:example.org")).chats);
        let carol = perms(&l, user_id!("@carol:example.org"));
        assert_eq!(carol, SpacePerms { invite: true, ..Default::default() });
        assert!(carol.any());
    }

    #[test]
    fn parent_needs_the_chats_permission() {
        let l = levels(false, None);
        assert!(may_set_parent(&l, user_id!("@alice:example.org")));
        assert!(may_set_parent(&l, user_id!("@bob:example.org")));
        assert!(!may_set_parent(&l, user_id!("@carol:example.org")));
    }
}
