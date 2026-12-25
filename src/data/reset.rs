// SPDX-License-Identifier: GPL-3.0-only
//! "Forgot PIN?": signs out and erases what ChatCtrl keeps on this phone, and only then takes the
//! app lock off. That a reset has started is written down first and forgotten last, so one that is
//! cut off (the app killed, the battery empty) is finished at the next start, before anything shows.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::data::{guard, lock, prefs, session_store};
use crate::matrix::session::Session;

/// How long the server gets to end the session before the phone's copy goes without its answer.
const SERVER_WAIT: Duration = Duration::from_secs(12);

/// What the marker says once the server has ended the session.
const SIGNED_OUT: &[u8] = b"signed-out";

fn marker() -> PathBuf {
    gtk::glib::user_data_dir().join("chatctrl").join("reset-started")
}

/// A reset was started and isn't finished: nothing of the account may be opened, saved or shown.
pub fn pending() -> bool {
    marker().exists()
}

fn sync_dir(path: &Path) -> std::io::Result<()> {
    path.parent().map_or(Ok(()), |d| std::fs::File::open(d)?.sync_all())
}

fn mark(text: &[u8]) -> Result<()> {
    guard::write_private(&marker(), text)?;
    sync_dir(&marker())?;
    Ok(())
}

/// For testing: CHATCTRL_TEST_RESET_KILL=<step> ends the app there, as a kill would.
fn step(_name: &str) {
    #[cfg(feature = "testhooks")]
    {
        eprintln!("TEST reset: {_name}");
        if crate::hook!("CHATCTRL_TEST_RESET_KILL").is_ok_and(|v| v == _name) {
            std::process::abort();
        }
    }
}

/// Starts a reset and runs it to the end. Ok(true): the server ended the session too. An error
/// with [pending] false: nothing was erased; with [pending] true: some of it may still be there,
/// and the lock is still on.
pub async fn run(session: Option<Arc<Session>>) -> Result<bool> {
    mark(b"started").context("writing down that a reset has started")?;
    step("marked");
    if let Some(s) = session {
        let left = crate::matrix::session::leave_server(&s, SERVER_WAIT).await;
        step("server");
        if left {
            let _ = mark(SIGNED_OUT);
        }
    }
    finish().await
}

/// The rest of a reset that has started: erase, then the lock, then the marker.
pub async fn finish() -> Result<bool> {
    let signed_out = std::fs::read(marker()).is_ok_and(|t| t == SIGNED_OUT);
    // The saved sign-in first: it also holds the key to the message and key databases.
    session_store::clear().await?;
    session_store::clear_unreadable().await?;
    step("keyring");
    tokio::task::spawn_blocking(|| {
        for dir in [gtk::glib::user_data_dir().join("chatctrl").join("sessions"), gtk::glib::user_cache_dir().join("chatctrl")] {
            erase_dir(&dir).with_context(|| format!("erasing {}", dir.display()))?;
            step("folder");
        }
        anyhow::Ok(())
    })
    .await??;
    // What the settings still know about the account.
    prefs::update(|p| {
        p.push_ntfy = false;
        p.ntfy_topic.clear();
        p.recent_servers.clear();
    });
    step("erased");
    anyhow::ensure!(lock::reset().await, "the keyring didn't answer, so the lock is still on");
    for dir in [prefs::config_dir(), gtk::glib::user_data_dir().join("chatctrl")] {
        let _ = crate::intact::forget(&dir);
    }
    step("lock");
    std::fs::remove_file(marker())?;
    let _ = sync_dir(&marker());
    Ok(signed_out)
}

/// Deletes a folder. A database that is still closing can make a file while its folder is being
/// emptied, so a failure is tried again a few times.
pub fn erase_dir(dir: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return sync_dir(dir),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) if tries >= 10 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erases_a_folder_and_says_when_it_cannot() {
        let base = std::env::temp_dir().join(format!("chatctrl-reset-test-{}", std::process::id()));
        let dir = base.join("sessions");
        std::fs::create_dir_all(dir.join("one")).unwrap();
        std::fs::write(dir.join("one").join("store.sqlite3"), b"x").unwrap();
        erase_dir(&dir).unwrap();
        assert!(!dir.exists());
        erase_dir(&dir).unwrap();
        std::fs::write(&dir, b"a file, not a folder").unwrap();
        assert!(erase_dir(&dir).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
