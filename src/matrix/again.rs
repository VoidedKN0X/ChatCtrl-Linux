// SPDX-License-Identifier: GPL-3.0-only
//! A request ends after three tries (client.rs), so that a page hears in time that the server doesn't answer. What nobody
//! waits for is asked for again here, for a quarter of an hour: after 5 s, 10 s, then every 30 s.

use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType;
use matrix_sdk::ruma::OwnedEventId;
use matrix_sdk::{Client, Error, Room};
use matrix_sdk_ui::timeline::{EncryptedMessage, LatestEventValue, MsgLikeKind, RoomExt, Timeline, TimelineItemContent};

fn pauses() -> impl Iterator<Item = Duration> {
    [5, 10].into_iter().chain(std::iter::repeat_n(30, 29)).map(Duration::from_secs)
}

/// The server answered, and it means no: asking again changes nothing.
fn refused(e: &Error) -> bool {
    e.as_client_api_error().is_some_and(|e| e.status_code.is_client_error() && e.status_code.as_u16() != 429)
}

/// Asks until the server took it. Whether it did.
pub async fn again<T, F: Future<Output = Result<T, Error>>>(ask: impl FnMut() -> F) -> bool {
    asked(pauses(), ask).await
}

/// The same where somebody waits for it, or it is worth nothing later: for 20 s.
pub async fn soon<T, F: Future<Output = Result<T, Error>>>(ask: impl FnMut() -> F) -> bool {
    tokio::time::timeout(Duration::from_secs(20), again(ask)).await.unwrap_or(false)
}

/// Marks what `timeline` shows now as read, and not what comes later.
pub async fn read(timeline: &Timeline, receipt: ReceiptType) {
    let newest = timeline.latest_event_id().await;
    let first = AtomicBool::new(true);
    again(|| async {
        match &newest {
            Some(id) if !first.swap(false, Ordering::Relaxed) => timeline.send_single_receipt(receipt.clone(), id.clone()).await,
            _ => timeline.mark_as_read(receipt.clone()).await,
        }
    })
    .await;
}

async fn asked<T, F: Future<Output = Result<T, Error>>>(mut pauses: impl Iterator<Item = Duration>, mut ask: impl FnMut() -> F) -> bool {
    loop {
        match ask().await {
            Ok(_) => return true,
            Err(e) if refused(&e) => return false,
            Err(_) => {}
        }
        let Some(pause) = pauses.next() else { return false };
        tokio::time::sleep(pause).await;
    }
}

/// The keys being asked for, and those the server doesn't have.
static KEYS: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);

/// A message shows up without its key. The SDK asks the key storage for it once, when the message comes; if the server
/// didn't answer then, it is asked again here. `event`: the message, or None for the newest one of the chat.
pub fn key(client: &Client, room: &matrix_sdk::ruma::RoomId, event: Option<OwnedEventId>, m: &EncryptedMessage) {
    let EncryptedMessage::MegolmV1AesSha2 { session_id, .. } = m else { return };
    let (room, session) = (room.to_owned(), session_id.clone());
    let name = (room.to_string(), session.clone());
    if !KEYS.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().insert(name.clone()) {
        return;
    }
    // (Weak: a session that was closed must not be kept.)
    let client = client.downgrade();
    crate::rt::rt().spawn(async move {
        for pause in pauses() {
            tokio::time::sleep(pause).await;
            let Some(room) = client.get().and_then(|c| c.get_room(&room)) else { break };
            if !missing(&room, event.as_ref(), &session).await {
                break;
            }
            match room.client().encryption().backups().download_room_key(room.room_id(), &session).await {
                Ok(_) => break,
                // (Not in the key storage: not asked for again until the app starts anew. If it comes, it comes by itself.)
                Err(e) if refused(&e) => return,
                Err(_) => {}
            }
        }
        if let Some(keys) = KEYS.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            keys.remove(&name);
        }
    });
}

/// Whether the message still has no key.
async fn missing(room: &Room, event: Option<&OwnedEventId>, session: &str) -> bool {
    let Some(event) = event else {
        let LatestEventValue::Remote { content: TimelineItemContent::MsgLike(m), .. } = room.latest_event().await else { return false };
        return matches!(&m.kind, MsgLikeKind::UnableToDecrypt(EncryptedMessage::MegolmV1AesSha2 { session_id, .. }) if session_id == session);
    };
    let client = room.client();
    let Some(Ok((cache, _guards))) = (match client.event_cache() {
        Some(c) => Some(c.room(room.room_id()).await),
        None => None,
    }) else { return true };
    !matches!(cache.find_event(event).await, Ok(Some(e)) if !e.kind.is_utd())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::Duration;

    #[test]
    fn a_quarter_of_an_hour() {
        let all: Vec<u64> = super::pauses().map(|p| p.as_secs()).collect();
        assert_eq!(all[..3], [5, 10, 30]);
        assert!((840..=900).contains(&all.iter().sum::<u64>()), "{all:?}");
    }

    #[tokio::test]
    async fn asked_until_it_is_taken() {
        let n = Cell::new(0);
        let took = super::asked(super::pauses().map(|_| Duration::ZERO), || {
            n.set(n.get() + 1);
            let ok = n.get() == 4;
            async move { if ok { Ok(()) } else { Err(matrix_sdk::Error::NoOlmMachine) } }
        });
        assert!(took.await);
        assert_eq!(n.get(), 4);
        n.set(10);
        let never = super::asked(super::pauses().map(|_| Duration::ZERO), || {
            n.set(n.get() + 1);
            async { Err::<(), _>(matrix_sdk::Error::NoOlmMachine) }
        });
        assert!(!never.await);
        assert_eq!(n.get(), 10 + 32);
    }
}
