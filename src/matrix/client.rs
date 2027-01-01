// SPDX-License-Identifier: GPL-3.0-only
//! Builds Matrix SDK clients configured the way the Android app (and Element X) does:
//! encrypted SQLite stores, cross-signing and key backup on, keys fetched from backup
//! after a decryption failure, threads, history sharing on invite.

use anyhow::Result;
use matrix_sdk::encryption::{BackupDownloadStrategy, EncryptionSettings};
use matrix_sdk::sliding_sync::{Version, VersionBuilder};
use matrix_sdk::{Client, ClientBuilder, ThreadingSupport};

use crate::data::session_store::SessionPaths;

pub const USER_AGENT: &str = concat!("ChatCtrl/", env!("CARGO_PKG_VERSION"), " (Linux)");

/// "ChatCtrl on <device>", the name other sessions see in their device lists.
pub fn device_name() -> String {
    let model = std::fs::read_to_string("/sys/firmware/devicetree/base/model")
        .ok()
        .map(|s| s.trim_end_matches('\0').trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| gtk::glib::host_name().to_string().into());
    match model {
        Some(m) => format!("ChatCtrl on {m}"),
        None => "ChatCtrl on Linux".to_string(),
    }
}

fn common(paths: &SessionPaths) -> ClientBuilder {
    use matrix_sdk_base::crypto::{CollectStrategy, DecryptionSettings, TrustRequirement};
    // "Verified devices only" (what Element X calls excluding insecure devices): keys only go to
    // devices their owner verified, and messages from devices that aren't aren't decrypted.
    let strict = crate::data::prefs::load().verified_only();
    Client::builder()
        .with_room_key_recipient_strategy(if strict { CollectStrategy::IdentityBasedStrategy } else { CollectStrategy::ErrorOnVerifiedUserProblem })
        .with_decryption_settings(DecryptionSettings {
            sender_device_trust_requirement: if strict { TrustRequirement::CrossSignedOrLegacy } else { TrustRequirement::Untrusted },
        })
        .sqlite_store_with_cache_path(&paths.data_dir, &paths.cache_dir, Some(&paths.passphrase))
        // One process uses the stores (pushes from NtfyCtrl reach this same process over D-Bus).
        // The SDK's default cross-process lock renews a lease in SQLite every 50 ms while held,
        // which kept the phone awake ~20 times a second even with the window closed.
        .cross_process_store_config(matrix_sdk::cross_process_lock::CrossProcessLockConfig::SingleProcess)
        .user_agent(USER_AGENT)
        // (Without a limit the SDK asks a server that fails again and again for 15 minutes, and a page only hears of it then.
        // Three times, as on Android; what nobody waits for is asked for again in again.rs.)
        .request_config(matrix_sdk::config::RequestConfig::short_retry())
        .with_encryption_settings(EncryptionSettings {
            auto_enable_cross_signing: true,
            backup_download_strategy: BackupDownloadStrategy::AfterDecryptionFailure,
            auto_enable_backups: true,
        })
        .with_enable_share_history_on_invite(true)
        .with_threading_support(ThreadingSupport::Enabled { with_subscriptions: false })
        .handle_refresh_tokens()
}

/// A client for the sign-in screens: discovers the server (.well-known) and checks
/// that it supports native sliding sync.
pub async fn login_client(paths: &SessionPaths, server: &str) -> Result<Client> {
    paths.create_dirs()?;
    Ok(common(paths)
        .server_name_or_homeserver_url(server)
        .sliding_sync_version_builder(VersionBuilder::Discover)
        .build()
        .await?)
}

/// A client for a saved session.
pub async fn restore_client(paths: &SessionPaths, homeserver_url: &str, sliding_sync: &str) -> Result<Client> {
    paths.create_dirs()?;
    // The version discovered at sign-in, so the app also opens offline.
    let version = match sliding_sync {
        "unstable" => VersionBuilder::Unstable,
        "stable" => VersionBuilder::Stable,
        _ => VersionBuilder::Discover,
    };
    Ok(common(paths)
        .homeserver_url(homeserver_url)
        .sliding_sync_version_builder(version)
        .build()
        .await?)
}

/// The sliding sync version a client settled on, as saved with the session.
pub fn version_name(client: &Client) -> String {
    match client.sliding_sync_version() {
        Version::Stable => "stable",
        Version::Unstable => "unstable",
        _ => "discover",
    }
    .to_string()
}
