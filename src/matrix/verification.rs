// SPDX-License-Identifier: GPL-3.0-only
//! Confirming it's you on a new device: with the recovery key, or by comparing
//! emoji with another signed-in device (SAS). Mirrors VerificationService.kt.

use crate::ui::util::Said;
use anyhow::{anyhow, Result};
use futures_util::StreamExt;
use matrix_sdk::encryption::verification::{CancelInfo, SasState, SasVerification, VerificationRequestState};
use matrix_sdk::encryption::VerificationState;
use matrix_sdk::Client;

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
    client.encryption().recovery().recover(key.trim()).await?;
    Ok(())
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
