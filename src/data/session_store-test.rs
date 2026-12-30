// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::data::lock;
use std::collections::BTreeMap;

/// The keyring of the tests, and the kind that can't be written (a keyring that refuses).
static RING: Mutex<(BTreeMap<String, Vec<u8>>, &'static str)> = Mutex::new((BTreeMap::new(), ""));
/// The keyring and the lock's key are one for all: one test at a time.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn ask(kind: &str, what: Secret) -> Result<Option<Vec<u8>>> {
    let mut r = RING.lock().unwrap();
    let refused = !r.1.is_empty() && kind.starts_with(r.1);
    match what {
        Secret::Get | Secret::GetKey => return Ok(r.0.get(kind).cloned()),
        _ if refused => anyhow::bail!("refused"),
        Secret::Put { value, .. } => drop(r.0.insert(kind.into(), value)),
        Secret::PutNew { value, .. } => drop(r.0.entry(kind.into()).or_insert(value)),
        Secret::Delete => drop(r.0.remove(kind)),
    }
    Ok(None)
}

fn who(name: &str) -> StoredSession {
    serde_json::from_value(serde_json::json!({
        "auth": { "Matrix": { "user_id": format!("@{name}:example.org"), "device_id": "TEST", "access_token": "t" } },
        "homeserver_url": "https://example.org", "db_passphrase": format!("key of {name}"), "directory": name,
    }))
    .unwrap()
}
/// The app, started anew, with this in the keyring.
fn start(raw: &[u8]) {
    *RING.lock().unwrap() = (BTreeMap::from([(NOW.to_string(), raw.to_vec())]), "");
    *KNOWN.lock().unwrap() = None;
    lock::set_key(None);
}
fn ring(kind: &str) -> Option<Vec<u8>> {
    RING.lock().unwrap().0.get(kind).cloned()
}
async fn name() -> Option<String> {
    match load().await.unwrap() {
        Loaded::Session(s) => Some(s.directory),
        _ => None,
    }
}

#[tokio::test]
async fn an_unreadable_sign_in_stays_beside_the_new_one() {
    let _one = ONE.lock().await;
    let sealed = {
        lock::set_key(Some([1; 32]));
        lock::seal(&serde_json::to_string(&who("alice")).unwrap()).unwrap().into_bytes()
    };
    for (old, key) in [
        (b"{\"auth\":{\"Mat".to_vec(), None),
        (vec![0xff, 0, 1], None),
        (Vec::new(), None),
        (sealed.clone(), None),           // the lock is gone, and its key
        (sealed.clone(), Some([2; 32])), // the lock has another key
    ] {
        start(&old);
        lock::set_key(key);
        assert!(name().await.is_none());
        write(&who("bob"), false).await.unwrap();
        assert_eq!((name().await.unwrap().as_str(), ring(ASIDE)), ("bob", Some(old.clone())));
        // New tokens of the same sign-in put nothing aside, and the old one stays.
        write(&who("bob"), false).await.unwrap();
        assert_eq!((ring(ASIDE), RING.lock().unwrap().0.len()), (Some(old.clone()), 2));
        // Another one later: the first stays, and so does the second. The same one again is kept once.
        for _ in 0..2 {
            RING.lock().unwrap().0.insert(NOW.into(), b"rubbish".to_vec());
            write(&who("carol"), false).await.unwrap();
            assert_eq!((ring(ASIDE), ring(&aside(2)), ring(&aside(3))), (Some(old.clone()), Some(b"rubbish".to_vec()), None));
        }
        clear().await.unwrap();
        assert!(has_unreadable().await.unwrap() && ring(NOW).is_none());
        clear_unreadable().await.unwrap();
        assert!(!has_unreadable().await.unwrap() && RING.lock().unwrap().0.is_empty());
    }
    lock::set_key(None);
}

#[tokio::test]
async fn what_cannot_be_put_aside_is_not_replaced() {
    let _one = ONE.lock().await;
    start(b"rubbish");
    RING.lock().unwrap().1 = ASIDE;
    let e = write(&who("bob"), false).await.unwrap_err();
    assert!(e.is::<Said>());
    assert_eq!((ring(NOW), ring(ASIDE)), (Some(b"rubbish".to_vec()), None));
    // It works again: the next try keeps both.
    RING.lock().unwrap().1 = "";
    write(&who("bob"), false).await.unwrap();
    assert_eq!((name().await.unwrap().as_str(), ring(ASIDE)), ("bob", Some(b"rubbish".to_vec())));
}

#[tokio::test]
async fn sealed_with_the_lock() {
    let _one = ONE.lock().await;
    start(b"");
    RING.lock().unwrap().0.clear();
    lock::set_key(Some([1; 32]));
    write(&who("alice"), true).await.unwrap();
    assert_eq!(name().await.unwrap(), "alice");
    // Locked: asks for the PIN. New tokens that arrive now are of this very sign-in: nothing is put aside.
    lock::set_key(None);
    assert!(matches!(load().await.unwrap(), Loaded::Sealed));
    write(&who("alice"), false).await.unwrap();
    assert!(!has_unreadable().await.unwrap());
    // The PIN opened the lock with another key: not "locked" again, which would ask for the PIN for ever.
    lock::set_key(Some([1; 32]));
    write(&who("alice"), true).await.unwrap();
    start(&ring(NOW).unwrap());
    assert!(matches!(load().await.unwrap(), Loaded::Sealed));
    lock::set_key(Some([2; 32]));
    assert!(matches!(load().await.unwrap(), Loaded::Damaged));
    // And the lock can't be turned off then: its key may still be needed.
    assert!(!unseal_for_good().await);
    lock::set_key(None);
}

#[tokio::test]
async fn a_sign_in_that_is_gone_is_not_signed_out() {
    let _one = ONE.lock().await;
    start(b"");
    RING.lock().unwrap().0.clear();
    write(&who("alice"), false).await.unwrap();
    RING.lock().unwrap().0.clear();
    assert!(matches!(load().await.unwrap(), Loaded::Gone(s) if s == "https://example.org"));
    // Signing in again, and signing out.
    write(&who("alice"), false).await.unwrap();
    assert_eq!(name().await.unwrap(), "alice");
    clear().await.unwrap();
    assert!(matches!(load().await.unwrap(), Loaded::None));
}

#[tokio::test]
async fn turning_the_lock_off_opens_what_was_put_aside() {
    let _one = ONE.lock().await;
    start(b"");
    lock::set_key(Some([1; 32]));
    let old = lock::seal("{\"a newer version's\":1}").unwrap().into_bytes();
    RING.lock().unwrap().0.insert(NOW.into(), old.clone());
    write(&who("bob"), true).await.unwrap();
    assert_eq!(ring(ASIDE), Some(old.clone()));
    RING.lock().unwrap().1 = ASIDE;
    assert!(!unseal_for_good().await);
    assert_eq!(ring(ASIDE), Some(old));
    RING.lock().unwrap().1 = "";
    assert!(unseal_for_good().await);
    lock::set_key(None);
    assert_eq!((name().await.unwrap().as_str(), ring(ASIDE).unwrap().as_slice()), ("bob", &b"{\"a newer version's\":1}"[..]));
}

#[tokio::test]
async fn new_tokens_after_signing_out_dont_bring_it_back() {
    let _one = ONE.lock().await;
    start(b"");
    RING.lock().unwrap().0.clear();
    save(&who("alice")).await.unwrap();
    save_renewed(&who("alice")).await.unwrap();
    assert_eq!(name().await.unwrap(), "alice");
    clear().await.unwrap();
    save_renewed(&who("alice")).await.unwrap();
    assert!(ring(NOW).is_none());
    save(&who("bob")).await.unwrap();
    save_renewed(&who("alice")).await.unwrap();
    assert_eq!(name().await.unwrap(), "bob", "late tokens of the one before");
    save_renewed(&who("bob")).await.unwrap();
    assert_eq!(name().await.unwrap(), "bob");
}

#[tokio::test]
async fn sealing_waits_for_new_tokens_and_writes_nothing_twice() {
    let _one = ONE.lock().await;
    start(b"");
    RING.lock().unwrap().0.clear();
    write(&who("alice"), false).await.unwrap();
    let open = ring(NOW);
    // (No lock in the tests: a sign-in that isn't sealed is as it should be.)
    apply_sealing().await;
    assert_eq!(ring(NOW), open);
    // Sealed though it shouldn't be: opened again. Not before whoever is writing is done.
    lock::set_key(Some([1; 32]));
    write(&who("alice"), true).await.unwrap();
    let busy = SAVING.lock().await;
    let sealing = tokio::spawn(apply_sealing());
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(!sealing.is_finished());
    write(&who("carol"), true).await.unwrap();
    drop(busy);
    sealing.await.unwrap();
    lock::set_key(None);
    assert_eq!(name().await.unwrap(), "carol", "the newer one, not the one from before");
}
