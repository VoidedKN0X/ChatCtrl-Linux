// SPDX-License-Identifier: GPL-3.0-only
//! What the first sync after a sign-in brings is history: it was there before, so it doesn't notify. Nor does an
//! event that notified before, when the server sends the rooms again from the start. Kept in the account's own
//! encrypted database, so it goes with the account.

use matrix_sdk::ruma::events::receipt::{ReceiptThread, ReceiptType};
use matrix_sdk::ruma::{EventId, RoomId};
use matrix_sdk::{Client, Room};

const SIGNED_IN: &[u8] = b"chatctrl.signed_in";
/// Invites come without a time: those of the first minute after a sign-in were there before.
const INVITES_MS: u64 = 60_000;
/// Events remembered per room: more than the server sends of one room at once.
const KEEP: usize = 40;

/// Just signed in: what's older than now is history.
pub async fn signed_in(client: &Client) {
    if let Err(e) = client.state_store().set_custom_value(SIGNED_IN, super::now_ms().to_string().into_bytes()).await {
        tracing::warn!("the time of the sign-in isn't kept: {e}");
    }
}

/// When this account signed in; 0 = by an older version, which kept no time.
pub async fn since(client: &Client) -> u64 {
    let v = client.state_store().get_custom_value(SIGNED_IN).await.ok().flatten();
    v.and_then(|v| String::from_utf8(v).ok()?.parse().ok()).unwrap_or(0)
}

/// Whether an event was there before the sign-in. [ts]: when it was sent, by its own server's clock. [age]: how long
/// ago that was, by this account's server; better, as the phone's clock may differ. Neither for an invite.
pub fn is_old(since: u64, now: u64, ts: Option<u64>, age: Option<u64>) -> bool {
    // (The phone's clock was put back since: then the time of the sign-in says nothing.)
    if since == 0 || now < since {
        return false;
    }
    match age.map(|a| now.saturating_sub(a)).or(ts) {
        Some(sent) => sent < since,
        None => now - since < INVITES_MS,
    }
}

fn key(room: &RoomId) -> Vec<u8> {
    format!("chatctrl.notified.{room}").into_bytes()
}

async fn list(client: &Client, room: &RoomId) -> Vec<String> {
    let v = client.state_store().get_custom_value(&key(room)).await.ok().flatten();
    v.and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default()
}

/// Whether [id] notified before.
pub async fn known(client: &Client, room: &RoomId, id: &str) -> bool {
    list(client, room).await.iter().any(|x| x == id)
}

pub async fn remember(client: &Client, room: &RoomId, id: &str) {
    let l = add(list(client, room).await, id);
    if let Err(e) = client.state_store().set_custom_value(&key(room), serde_json::to_vec(&l).unwrap_or_default()).await {
        tracing::warn!("a notification isn't remembered: {e}");
    }
}

/// Whether you've read [id] by now, here or on another device: your own receipt is at it or at a later event. By the
/// order the room's events have on this phone; when that doesn't say, it isn't read. Asks the server nothing.
pub async fn read(room: &Room, id: &EventId, in_thread: bool) -> bool {
    let me = room.own_user_id();
    // (What you read of the chat itself says nothing about its threads.)
    let threads: &[ReceiptThread] = if in_thread { &[ReceiptThread::Unthreaded] } else { &[ReceiptThread::Main, ReceiptThread::Unthreaded] };
    let mut mine = Vec::new();
    for thread in threads {
        for kind in [ReceiptType::Read, ReceiptType::ReadPrivate] {
            if let Ok(Some((at, _))) = room.load_user_receipt(kind, thread, me).await {
                mine.push(at);
            }
        }
    }
    if mine.is_empty() {
        return false;
    }
    let client = room.client();
    let Some(cache) = client.event_cache() else { return false };
    let Ok((events, _held)) = cache.room(room.room_id()).await else { return false };
    // From the newest back: the receipt comes before the event, or is at it.
    let mut passed = false;
    let found = events.rfind_map_event_in_memory_by(|e| {
        let this = e.event_id()?;
        passed |= mine.iter().any(|m| *m == this);
        (this == id).then_some(passed)
    });
    found.await.ok().flatten().unwrap_or(false)
}

fn add(mut l: Vec<String>, id: &str) -> Vec<String> {
    l.retain(|x| x != id);
    l.push(id.to_string());
    let over = l.len().saturating_sub(KEEP);
    l.drain(..over);
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN: u64 = 1_800_000_000_000;

    #[test]
    fn history_does_not_notify_and_new_messages_do() {
        // The first sync, 5 s after the sign-in.
        assert!(is_old(IN, IN + 5_000, Some(IN - 1), None));
        assert!(is_old(IN, IN + 5_000, Some(IN - 86_400_000), Some(86_405_000)));
        assert!(is_old(IN, IN + 5_000, None, None));
        assert!(!is_old(IN, IN + 5_000, Some(IN + 1), None));
        // A later start: what came while the app was closed notifies.
        assert!(!is_old(IN, IN + 90_000_000, Some(IN + 80_000_000), Some(10_000_000)));
        assert!(!is_old(IN, IN + 90_000_000, None, None));
        // The whole room list again, later: still history.
        assert!(is_old(IN, IN + 90_000_000, Some(IN - 1_000), Some(90_001_000)));
    }

    #[test]
    fn clocks_that_differ() {
        // The phone is ten minutes ahead: a new message bears an earlier time, its age tells.
        assert!(!is_old(IN, IN + 20_000, Some(IN - 590_000), Some(1_000)));
        // Ten minutes behind: an old message bears a later one.
        assert!(is_old(IN, IN + 5_000, Some(IN + 540_000), Some(60_000)));
        // The phone's clock was put back after the sign-in, or an older version signed in: everything notifies.
        assert!(!is_old(IN, IN - 5_000, Some(IN - 9_000), None));
        assert!(!is_old(0, IN, Some(1), None));
        assert!(!is_old(0, IN, None, None));
    }

    #[test]
    fn the_last_ones_of_a_room_are_remembered() {
        let mut l = Vec::new();
        for i in 0..KEEP + 5 {
            l = add(l, &format!("$e{i}"));
        }
        l = add(l, "$e10");
        assert_eq!(l.len(), KEEP);
        assert_eq!((l[0].as_str(), l[KEEP - 1].as_str()), ("$e5", "$e10"));
    }
}
