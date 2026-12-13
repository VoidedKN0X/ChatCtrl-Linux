// SPDX-License-Identifier: GPL-3.0-only
//! Confirming it's you on a new device: with the recovery key, or by comparing
//! emoji with another signed-in device (SAS). Mirrors VerificationService.kt.

use anyhow::{anyhow, Result};
use futures_util::StreamExt;
use matrix_sdk::encryption::verification::{SasState, SasVerification, VerificationRequestState};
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
        .ok_or_else(|| anyhow!("this account has no cross-signing identity yet"))?;
    let request = identity.request_verification().await?;
    let mut changes = request.changes();
    loop {
        match request.state() {
            VerificationRequestState::Ready { .. } => break,
            VerificationRequestState::Cancelled(info) => {
                return Err(anyhow!("verification cancelled: {}", info.reason()))
            }
            VerificationRequestState::Done => return Err(anyhow!("verification already finished")),
            VerificationRequestState::Transitioned { verification } => {
                if let Some(sas) = verification.sas() {
                    return wait_for_emoji(sas).await;
                }
            }
            _ => {}
        }
        if changes.next().await.is_none() {
            return Err(anyhow!("verification request ended"));
        }
    }
    let sas = request.start_sas().await?.ok_or_else(|| anyhow!("the other device didn't start emoji verification"))?;
    wait_for_emoji(sas).await
}

async fn wait_for_emoji(sas: SasVerification) -> Result<SasVerification> {
    if !sas.we_started() {
        sas.accept().await?;
    }
    let mut changes = sas.changes();
    loop {
        match sas.state() {
            SasState::KeysExchanged { .. } => return Ok(sas),
            SasState::Cancelled(info) => return Err(anyhow!("verification cancelled: {}", info.reason())),
            SasState::Done { .. } => return Ok(sas),
            _ => {}
        }
        if changes.next().await.is_none() {
            return Err(anyhow!("verification ended"));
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
            SasState::Cancelled(info) => return Err(anyhow!("verification cancelled: {}", info.reason())),
            _ => {}
        }
        if changes.next().await.is_none() {
            return Err(anyhow!("verification ended"));
        }
    }
}
