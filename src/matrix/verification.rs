// SPDX-License-Identifier: GPL-3.0-only
//! Confirming it's you on a new device: with the recovery key, or by comparing
//! emoji with another signed-in device (SAS). Mirrors VerificationService.kt.

use crate::ui::util::Said;
use anyhow::{anyhow, Result};
use futures_util::StreamExt;
use matrix_sdk::encryption::verification::{CancelInfo, SasState, SasVerification, VerificationRequestState};
use matrix_sdk::encryption::VerificationState;
use matrix_sdk::ruma::events::key::verification::{accept::OriginalSyncKeyVerificationAcceptEvent, key::OriginalSyncKeyVerificationKeyEvent, mac::OriginalSyncKeyVerificationMacEvent};
use matrix_sdk::ruma::{OwnedEventId, OwnedUserId};
use matrix_sdk::Client;
use matrix_sdk_ui::sync_service::{State, SyncService};
use std::sync::{Arc, Weak};

pub async fn is_verified(client: &Client) -> bool {
    let mut state = client.encryption().verification_state();
    // Wait briefly for the SDK to know.
    for _ in 0..20 {
        match state.get() {
            VerificationState::Verified => return true,
            VerificationState::Unverified => return false,
            VerificationState::Unknown => {
                let _ = tokio::time::timeout(std::time::Duration::from_millis(500), state.next()).await;
            }
        }
    }
    matches!(state.get(), VerificationState::Verified)
}

pub async fn recover(client: &Client, key: String) -> Result<()> {
    use matrix_sdk::encryption::{recovery::RecoveryError, secret_storage::SecretStorageError};
    client.encryption().recovery().recover(key.trim()).await.map_err(|e| match e {
        // (The library's own sentence is about letters and lengths, in English.)
        RecoveryError::SecretStorage(SecretStorageError::SecretStorageKey(_)) => Said::t("That recovery key didn't work. Check it and try again.").into(),
        e => anyhow::Error::from(e),
    })
}

/// Sends a self-verification request to the account's other devices and waits until
/// one accepts and the emoji are ready to compare.
pub async fn start_with_other_device(client: &Client) -> Result<SasVerification> {
    let user_id = client.user_id().ok_or_else(|| anyhow!("not signed in"))?.to_owned();
    let identity = client
        .encryption()
        .get_user_identity(&user_id)
        .await?
        .ok_or_else(|| Said::t("This account has no verification set up yet"))?;
    let request = identity.request_verification().await?;
    let mut changes = request.changes();
    loop {
        match request.state() {
            VerificationRequestState::Ready { .. } => break,
            VerificationRequestState::Cancelled(info) => {
                return Err(cancelled(&info).into())
            }
            VerificationRequestState::Done => return Err(Said::t("The verification ended before it was finished. Try again.").into()),
            VerificationRequestState::Transitioned { verification } => {
                if let Some(sas) = verification.sas() {
                    return wait_for_emoji(sas).await;
                }
            }
            _ => {}
        }
        if changes.next().await.is_none() {
            return Err(Said::t("The verification ended before it was finished. Try again.").into());
        }
    }
    let sas = request.start_sas().await?.ok_or_else(|| Said::t("The other device didn't start comparing emojis"))?;
    wait_for_emoji(sas).await
}

/// Comparing emoji with another person goes through a chat, so the other side's steps come with the list of
/// chats. What the SDK then wants to answer waits for the next round of its other connection, the one for
/// keys: up to 30 seconds when nothing else happens. Starting both again sends it at once.
pub fn answer_at_once(client: &Client, sync: &Arc<SyncService>) {
    fn now(c: Client, sender: OwnedUserId, flow: OwnedEventId, sync: &Weak<SyncService>) {
        if c.user_id() == Some(&*sender) {
            return;
        }
        let sync = sync.clone();
        // (On its own: the round that brought this step has to end first.)
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            // (Only for a comparison that is going on here, not for an old one that comes in with a chat.)
            if c.encryption().get_verification(&sender, flow.as_str()).await.is_none() {
                return;
            }
            let Some(sync) = sync.upgrade() else { return };
            if matches!(sync.state().get(), State::Running) {
                sync.stop().await;
                sync.start().await;
            }
        });
    }
    let (a, k, m) = (Arc::downgrade(sync), Arc::downgrade(sync), Arc::downgrade(sync));
    client.add_event_handler(move |ev: OriginalSyncKeyVerificationAcceptEvent, c: Client| async move { now(c, ev.sender, ev.content.relates_to.event_id, &a) });
    client.add_event_handler(move |ev: OriginalSyncKeyVerificationKeyEvent, c: Client| async move { now(c, ev.sender, ev.content.relates_to.event_id, &k) });
    client.add_event_handler(move |ev: OriginalSyncKeyVerificationMacEvent, c: Client| async move { now(c, ev.sender, ev.content.relates_to.event_id, &m) });
}

/// Why the other side (or this one) ended a verification.
pub fn cancelled(info: &CancelInfo) -> Said {
    use matrix_sdk::ruma::events::key::verification::cancel::CancelCode;
    Said::t(match info.cancel_code() {
        CancelCode::MismatchedSas => "Verification cancelled: the emoji didn't match.",
        CancelCode::Timeout => "The verification ended before it was finished. Try again.",
        _ => "Verification was cancelled.",
    })
}

async fn wait_for_emoji(sas: SasVerification) -> Result<SasVerification> {
    if !sas.we_started() {
        sas.accept().await?;
    }
    let mut changes = sas.changes();
    loop {
        match sas.state() {
            SasState::KeysExchanged { .. } => return Ok(sas),
            SasState::Cancelled(info) => return Err(cancelled(&info).into()),
            SasState::Done { .. } => return Ok(sas),
            _ => {}
        }
        if changes.next().await.is_none() {
            return Err(Said::t("The verification ended before it was finished. Try again.").into());
        }
    }
}

/// After the person confirmed the emoji match: waits until both sides are done.
pub async fn confirm(sas: SasVerification) -> Result<()> {
    sas.confirm().await?;
    let mut changes = sas.changes();
    loop {
        match sas.state() {
            SasState::Done { .. } => return Ok(()),
            SasState::Cancelled(info) => return Err(cancelled(&info).into()),
            _ => {}
        }
        if changes.next().await.is_none() {
            return Err(Said::t("The verification ended before it was finished. Try again.").into());
        }
    }
}
