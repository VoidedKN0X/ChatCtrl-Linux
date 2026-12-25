// SPDX-License-Identifier: GPL-3.0-only
//! Sign-in against one homeserver: discovery, password, OAuth (Matrix Authentication
//! Service, used by matrix.org, including account creation) and legacy SSO.
//! Mirrors the Android app's AuthService.
//!
//! On Linux the browser hands the result back through a loopback address
//! (http://127.0.0.1:<port>/, RFC 8252), served by the SDK's local server.

use crate::ui::util::Said;
use anyhow::{anyhow, bail, Context, Result};
use matrix_sdk::authentication::oauth::registration::{
    ApplicationType, ClientMetadata, Localized, OAuthGrantType,
};
use matrix_sdk::authentication::oauth::ClientRegistrationData;
use matrix_sdk::utils::UrlOrQuery;
use matrix_sdk::ruma::api::client::session::get_login_types::v3::LoginType;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::utils::local_server::{LocalServerBuilder, LocalServerResponse};
use matrix_sdk::Client;
use url::Url;

use crate::data::session_store::{self, SessionPaths, StoredAuth, StoredSession};
use crate::matrix::client;

/// What a homeserver lets you do on the sign-in screen.
#[derive(Clone, Debug)]
pub struct ServerDetails {
    pub address: String,
    pub url: String,
    pub supports_oauth: bool,
    pub supports_password: bool,
    pub supports_sso: bool,
    pub can_register: bool,
}

/// A sign-in in progress: the temporary client and its (still empty) databases.
pub struct PendingLogin {
    pub client: Client,
    pub paths: SessionPaths,
    pub details: ServerDetails,
}

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>ChatCtrl</title>\
<body style=\"font-family:sans-serif;text-align:center;padding-top:20vh\">\
<h1>You're signed in</h1><p>You can close this page and go back to ChatCtrl.</p></body>";

/// Looks the server up, checks it supports sliding sync and reads its sign-in options.
pub async fn discover(address: String) -> Result<PendingLogin> {
    let paths = SessionPaths::new_random();
    let built = client::login_client(&paths, &address).await;
    let client = match built {
        Ok(c) => c,
        Err(e) => {
            paths.delete_all();
            // As it is: the error says itself whether the server is out of reach, isn't a Matrix server
            // or lacks sliding sync, and util::humanize tells them apart by that.
            tracing::warn!("no sign-in there: {}", crate::ui::util::redact_secrets(&format!("{e:#}")));
            return Err(e);
        }
    };
    let oauth_meta = client.oauth().server_metadata().await.ok();
    let (supports_password, supports_sso) = match client.matrix_auth().get_login_types().await {
        Ok(r) => (
            r.flows.iter().any(|f| matches!(f, LoginType::Password(_))),
            r.flows.iter().any(|f| matches!(f, LoginType::Sso(_))),
        ),
        Err(_) => (false, false),
    };
    let can_register = oauth_meta
        .as_ref()
        .is_some_and(|m| m.prompt_values_supported.iter().any(|v| v.as_str() == "create"));
    let details = ServerDetails {
        address,
        url: client.homeserver().to_string(),
        supports_oauth: oauth_meta.is_some(),
        supports_password,
        supports_sso,
        can_register,
    };
    Ok(PendingLogin { client, paths, details })
}

pub async fn login_password(p: &PendingLogin, user: &str, password: &str) -> Result<()> {
    p.client
        .matrix_auth()
        .login_username(user.trim(), password)
        .initial_device_display_name(&client::device_name())
        .await?;
    Ok(())
}

fn registration(redirect: &Url) -> Result<ClientRegistrationData> {
    let client_uri = Url::parse("https://github.com/VoidedKN0X/ChatCtrl")?;
    let mut metadata = ClientMetadata::new(
        ApplicationType::Native,
        vec![OAuthGrantType::AuthorizationCode { redirect_uris: vec![redirect.clone()] }],
        Localized::new(client_uri, []),
    );
    metadata.client_name = Some(Localized::new("ChatCtrl".to_string(), []));
    Ok(Raw::new(&metadata)?.into())
}

/// OAuth sign-in (or account creation when `register`): opens the browser through
/// `open_url` and waits for it to come back to the loopback address.
pub async fn login_oauth(
    p: &PendingLogin,
    register: bool,
    open_url: impl Fn(String) + Send + 'static,
) -> Result<()> {
    let (redirect, waiter) = LocalServerBuilder::new()
        .response(LocalServerResponse::Html(DONE_PAGE.to_string()))
        .spawn()
        .await
        .context("could not open a local address for the browser to return to")?;
    let oauth = p.client.oauth();
    let mut builder = oauth.login(redirect.clone(), None, Some(registration(&redirect)?), None);
    if register {
        builder = builder.prompt(vec![matrix_sdk::ruma::api::client::discovery::get_authorization_server_metadata::v1::Prompt::Create]);
    }
    let data = builder.build().await?;
    open_url(data.url.to_string());
    let query = waiter.await.ok_or_else(|| anyhow!("sign-in was cancelled in the browser"))?;
    oauth.finish_login(UrlOrQuery::Query(query.0)).await?;
    Ok(())
}

/// Legacy single sign-on: the SDK runs its own local server and calls `open_url`.
pub async fn login_sso(p: &PendingLogin, open_url: impl Fn(String) + Send + Sync + 'static) -> Result<()> {
    let open_url = std::sync::Arc::new(open_url);
    p.client
        .matrix_auth()
        .login_sso(move |url| {
            let open_url = open_url.clone();
            async move {
                open_url(url);
                Ok(())
            }
        })
        .initial_device_display_name(&client::device_name())
        .await?;
    Ok(())
}

/// Saves the new session to the keyring. The caller reopens it with `session::restore`,
/// so the login client must be dropped first (both use the same databases).
pub async fn finish(p: PendingLogin) -> Result<StoredSession> {
    let auth = match p.client.session() {
        Some(matrix_sdk::AuthSession::Matrix(s)) => StoredAuth::Matrix(s),
        Some(matrix_sdk::AuthSession::OAuth(s)) => StoredAuth::OAuth(*s),
        Some(_) | None => bail!(Said::t("Signed in, but the server gave no session. Try again.")),
    };
    let stored = StoredSession {
        auth,
        homeserver_url: p.client.homeserver().to_string(),
        db_passphrase: p.paths.passphrase.clone(),
        directory: p.paths.directory.clone(),
        sliding_sync: client::version_name(&p.client),
    };
    crate::notify::history::signed_in(&p.client).await;
    // (You are signing in: the keyring may show its password prompt.)
    crate::data::guard::ask_again();
    session_store::save(&stored).await.map_err(|e| {
        tracing::warn!("saving the sign-in: {e:#}");
        e.downcast::<Said>().unwrap_or_else(|_| Said::t("The sign-in couldn't be saved in the keyring."))
    })?;
    Ok(stored)
}

/// Throws away a half-finished sign-in and its empty databases.
pub fn abandon(p: PendingLogin) {
    let paths = p.paths.clone();
    drop(p);
    paths.delete_all();
}

/// What "Sign in with QR code" shows while it runs.
pub enum QrStep {
    Connecting,
    /// Enter this code on the other device.
    CheckCode(u8),
    /// Approve the sign-in on the other device; it should show this code.
    Approve(String),
    Syncing,
}

/// Sign in by reading the QR code another signed-in device shows ("Link new device" there).
/// The server comes from the code. Calls [progress] for every step.
pub async fn login_qr(data: matrix_sdk::authentication::oauth::qrcode::QrCodeData, progress: impl Fn(QrStep) + Send + Sync + 'static) -> Result<PendingLogin> {
    use futures_util::StreamExt;
    use matrix_sdk::authentication::oauth::qrcode::{LoginProgress, QrCodeIntentData};
    let server = match data.intent_data() {
        QrCodeIntentData::Msc4108 { data: d, .. } => match d {
            matrix_sdk::authentication::oauth::qrcode::Msc4108IntentData::Reciprocate { server_name } => server_name.clone(),
            _ => bail!(Said::t("This QR code is for signing in a new device. On your other device, choose Link new device and show its code.")),
        },
        QrCodeIntentData::Msc4388 { base_url, .. } => base_url.to_string(),
    };
    let paths = SessionPaths::new_random();
    let client = match client::login_client(&paths, &server).await {
        Ok(c) => c,
        Err(e) => {
            paths.delete_all();
            return Err(e);
        }
    };
    let client_uri = Url::parse("https://github.com/VoidedKN0X/ChatCtrl")?;
    let mut metadata = ClientMetadata::new(ApplicationType::Native, vec![OAuthGrantType::DeviceCode], Localized::new(client_uri, []));
    metadata.client_name = Some(Localized::new("ChatCtrl".to_string(), []));
    let registration: ClientRegistrationData = Raw::new(&metadata)?.into();
    let oauth = client.oauth();
    let login = oauth.login_with_qr_code(Some(&registration)).scan(&data);
    let mut steps = login.subscribe_to_progress();
    let follow = tokio::spawn(async move {
        while let Some(p) = steps.next().await {
            progress(match p {
                LoginProgress::Starting => QrStep::Connecting,
                LoginProgress::EstablishingSecureChannel(q) => QrStep::CheckCode(q.check_code),
                LoginProgress::WaitingForToken { user_code } => QrStep::Approve(user_code),
                LoginProgress::SyncingSecrets => QrStep::Syncing,
                LoginProgress::Done => QrStep::Syncing,
            });
        }
    });
    let res = login.await;
    follow.abort();
    if let Err(e) = res {
        drop(client);
        paths.delete_all();
        return Err(anyhow!("{e}"));
    }
    let details = ServerDetails { address: server, url: client.homeserver().to_string(), supports_oauth: true, supports_password: false, supports_sso: false, can_register: false };
    Ok(PendingLogin { client, paths, details })
}
