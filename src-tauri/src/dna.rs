//! DNA installation and app client setup for ProofPoll.
//!
//! Supports multiple DNA versions for migration. The "active" version is v1.1;
//! v1.0 is kept installed (read-only) when migrating existing data.
//!
//! ## For forking developers
//!
//! This file manages the Holochain app lifecycle:
//!   - `install_dnas()` — Installs your hApp bundles, handles version upgrades
//!   - `setup_app_interface()` — Creates WebSocket connections for zome calls
//!
//! Change the version constants at the top to match your app/hApp names.
//! Every `AdminWebsocket::connect()` and `AppWebsocket::connect()` presents
//! `conductor::node_origin()`, the private origin made once per run that the
//! conductor config allows; nothing here is named after the app.
//! The installation and WebSocket logic is otherwise app-agnostic.

use holochain_client::{
    AdminWebsocket, AllowedOrigins, AppStatusFilter, AppWebsocket, CellInfo, InstallAppPayload,
    IssueAppAuthenticationTokenPayload, LairAgentSigner,
};
use holochain_types::app::AppBundleSource;
use holochain_types::prelude::AgentPubKey;
use std::path::Path;

// ── Version constants ─────────────────────────────────────────────────
//
// When adding a new version:
//   1. Add APP_ID_V1_X and HAPP_FILE_V1_X constants
//   2. Update ACTIVE_APP_ID to point to the new version
//   3. Update install_dnas() to install the new version
//   4. Add migration logic in migration.rs

pub const APP_ID_V1_0: &str = "proofpoll_v1_0";
pub const APP_ID_V1_1: &str = "proofpoll_v1_1";
pub const APP_ID_V1_2: &str = "proofpoll_v1_2";
pub const APP_ID_V1_3: &str = "proofpoll_v1_3";
/// v1.4: the Holochain 0.7 generation of v1.3, on the 0.7.1 conductor.
pub const APP_ID_V1_4: &str = "proofpoll_v1_4";
/// v1.5: v1.4 plus records carried from v1.3 and v1.4 that the network
/// checks against their original signatures, on the same conductor.
pub const APP_ID_V1_5: &str = "proofpoll_v1_5";

const HAPP_FILE_V1_0: &str = "proofpoll_v1_0_happ.happ";
const HAPP_FILE_V1_1: &str = "proofpoll_v1_1_happ.happ";
const HAPP_FILE_V1_2: &str = "proofpoll_v1_2_happ.happ";
const HAPP_FILE_V1_3: &str = "proofpoll_v1_3_happ.happ";
const HAPP_FILE_V1_4: &str = "proofpoll_v1_4_happ.happ";
const HAPP_FILE_V1_5: &str = "proofpoll_v1_5_happ.happ";

/// The active version for all new reads and writes (on the 0.7.1 conductor).
/// v1.4 beside it is read until its records are carried (`carry_move.rs`).
pub const ACTIVE_APP_ID: &str = APP_ID_V1_5;
/// The newest version on the 0.6.1 conductor: the migration source, and the
/// home of polls whose authors have not upgraded yet.
pub const ACTIVE_APP_ID_06: &str = APP_ID_V1_3;

/// Result of the DNA installation phase.
pub struct InstallResult {
    pub agent_pub_key: AgentPubKey,
    /// True if v1.2 data exists and needs to be migrated to v1.3.
    pub needs_migration: bool,
    /// True if v1.0 is installed and usable (for legacy reads).
    pub v1_0_available: bool,
    /// True if v1.1 is installed and usable (for migration reads).
    pub v1_1_available: bool,
    /// True if v1.2 is installed and usable (for migration reads).
    pub v1_2_available: bool,
    /// True if v1.3 was installed on this start.
    pub installed_now: bool,
}

/// Install ProofPoll DNAs, handling upgrades across all versions.
///
/// - Fresh install: installs v1.3 only.
/// - Upgrade from v1.2: installs v1.3 alongside v1.2, flags migration needed.
/// - Already current: re-enables v1.3, keeps older versions for migration reads.
pub async fn install_dnas(
    admin_port: u16,
    resource_dir: &Path,
    lair_client: &lair_keystore_api::prelude::LairClient,
    data_dir: &Path,
) -> Result<InstallResult, String> {
    let admin_ws = AdminWebsocket::connect(
        format!("localhost:{}", admin_port),
        Some(crate::conductor::node_origin()),
    )
    .await
    .map_err(|e| format!("Failed to connect to admin WebSocket: {}", e))?;

    let existing_apps = admin_ws
        .list_apps(None)
        .await
        .map_err(|e| format!("Failed to list apps: {}", e))?;

    let mut v1_0_installed = false;
    let mut v1_0_agent_key: Option<AgentPubKey> = None;
    let mut v1_1_installed = false;
    let mut v1_1_agent_key: Option<AgentPubKey> = None;
    let mut v1_2_installed = false;
    let mut v1_2_agent_key: Option<AgentPubKey> = None;
    let mut v1_3_installed = false;
    let mut v1_3_agent_key: Option<AgentPubKey> = None;

    for app in &existing_apps {
        if app.installed_app_id == APP_ID_V1_0 {
            if matches!(app.status, holochain_types::prelude::AppStatus::Disabled(_)) {
                // Disabled v1.0 — try to re-enable for legacy reads
                log::warn!("v1.0 DNA disabled, attempting re-enable...");
                match admin_ws.enable_app(APP_ID_V1_0.to_string()).await {
                    Ok(_) => {
                        v1_0_installed = true;
                        v1_0_agent_key = Some(app.agent_pub_key.clone());
                    }
                    Err(e) => {
                        log::warn!("Could not re-enable v1.0: {}. Legacy reads will be unavailable.", e);
                    }
                }
            } else {
                v1_0_installed = true;
                v1_0_agent_key = Some(app.agent_pub_key.clone());
            }
        }
        if app.installed_app_id == APP_ID_V1_1 {
            if matches!(app.status, holochain_types::prelude::AppStatus::Disabled(_)) {
                // Disabled v1.1 — try to re-enable for migration reads
                log::warn!("v1.1 DNA disabled, attempting re-enable...");
                match admin_ws.enable_app(APP_ID_V1_1.to_string()).await {
                    Ok(_) => {
                        v1_1_installed = true;
                        v1_1_agent_key = Some(app.agent_pub_key.clone());
                    }
                    Err(e) => {
                        log::warn!("Could not re-enable v1.1: {}. Migration reads may be unavailable.", e);
                    }
                }
            } else {
                v1_1_installed = true;
                v1_1_agent_key = Some(app.agent_pub_key.clone());
                // Re-enable to recover any disabled cells
                if let Err(e) = admin_ws.enable_app(APP_ID_V1_1.to_string()).await {
                    log::warn!("Could not re-enable v1.1: {}", e);
                }
            }
        }
        if app.installed_app_id == APP_ID_V1_2 {
            if matches!(app.status, holochain_types::prelude::AppStatus::Disabled(_)) {
                log::warn!("v1.2 DNA disabled, attempting re-enable...");
                match admin_ws.enable_app(APP_ID_V1_2.to_string()).await {
                    Ok(_) => {
                        v1_2_installed = true;
                        v1_2_agent_key = Some(app.agent_pub_key.clone());
                    }
                    Err(e) => {
                        log::warn!("Could not re-enable v1.2: {}. Migration reads may be unavailable.", e);
                    }
                }
            } else {
                v1_2_installed = true;
                v1_2_agent_key = Some(app.agent_pub_key.clone());
                if let Err(e) = admin_ws.enable_app(APP_ID_V1_2.to_string()).await {
                    log::warn!("Could not re-enable v1.2: {}", e);
                }
            }
        }
        if app.installed_app_id == APP_ID_V1_3 {
            if matches!(app.status, holochain_types::prelude::AppStatus::Disabled(_)) {
                // Never uninstall a cell that can hold data: it deletes this
                // device's chain (its polls, votes, drafts and reasons).
                // Enable it again; if that fails, stop with nothing changed.
                log::warn!("v1.3 DNA disabled, enabling it again...");
                admin_ws
                    .enable_app(APP_ID_V1_3.to_string())
                    .await
                    .map_err(|e| format!("ProofPoll v1.3 is disabled and could not be enabled again ({}). Nothing was changed.", e))?;
                v1_3_installed = true;
                v1_3_agent_key = Some(app.agent_pub_key.clone());
            } else {
                v1_3_installed = true;
                v1_3_agent_key = Some(app.agent_pub_key.clone());
                admin_ws
                    .enable_app(APP_ID_V1_3.to_string())
                    .await
                    .map_err(|e| format!("Failed to re-enable v1.3: {}", e))?;
            }
        }
    }

    // Install v1.3 if not present — reuse the most recent agent
    // key so identity links survive.
    if !v1_3_installed {
        let agent_key = match v1_2_agent_key.as_ref()
            .or(v1_1_agent_key.as_ref())
            .or(v1_0_agent_key.as_ref())
            .cloned()
        {
            Some(k) => Some(k),
            // Brand-new install: the agent seed originates app-side so the
            // canonical backup can escrow it - the export carries the means
            // of authorship, and a restore resumes the SAME agent.
            None => Some(
                crate::device_seed::ensure_device_agent(lair_client, data_dir).await?,
            ),
        };

        let happ_path = resource_dir.join(HAPP_FILE_V1_3);
        if !happ_path.exists() {
            return Err(format!(
                "ProofPoll v1.3 hApp bundle not found at {:?}",
                happ_path
            ));
        }

        log::info!("Installing ProofPoll v1.3 DNA from {:?}...", happ_path);
        let payload = InstallAppPayload {
            source: AppBundleSource::Path(happ_path),
            agent_key,
            installed_app_id: Some(APP_ID_V1_3.to_string()),
            network_seed: None,
            roles_settings: None,
            ignore_genesis_failure: false,
        };

        let app_info = admin_ws
            .install_app(payload)
            .await
            .map_err(|e| format!("Failed to install v1.3 DNA: {}", e))?;

        admin_ws
            .enable_app(APP_ID_V1_3.to_string())
            .await
            .map_err(|e| format!("Failed to enable v1.3 DNA: {}", e))?;

        v1_3_agent_key = Some(app_info.agent_pub_key);
        log::info!("ProofPoll v1.3 DNA installed and enabled");
    }

    // Force re-enable v1.3 to recover any disabled cells from previous runs
    if let Err(e) = admin_ws.enable_app(APP_ID_V1_3.to_string()).await {
        log::warn!("Could not re-enable v1.3: {}", e);
    }

    // Verify v1.3 is enabled
    let enabled_apps = admin_ws
        .list_apps(Some(AppStatusFilter::Enabled))
        .await
        .map_err(|e| format!("Failed to verify installed apps: {}", e))?;

    let v1_3_enabled = enabled_apps
        .iter()
        .any(|app| app.installed_app_id == APP_ID_V1_3);

    if !v1_3_enabled {
        return Err("ProofPoll v1.3 DNA installation verification failed".to_string());
    }

    let agent_pub_key = v1_3_agent_key.ok_or("No agent key after installation")?;

    // Migration needed if v1.2 exists and v1.3 was just installed
    let needs_migration = v1_2_installed && !v1_3_installed;

    Ok(InstallResult {
        agent_pub_key,
        needs_migration,
        v1_0_available: v1_0_installed,
        v1_1_available: v1_1_installed,
        v1_2_available: v1_2_installed,
        installed_now: !v1_3_installed,
    })
}

/// Attach an app interface, authorize signing credentials, and connect
/// AppWebsockets for all installed versions.
///
/// Returns (app_port, v1.3_active_client, optional_v1_2_client, optional_v1_1_client, optional_v1_0_client).
pub async fn setup_app_interface(
    admin_port: u16,
    lair_client: &lair_keystore_api::LairClient,
    v1_0_available: bool,
    v1_1_available: bool,
    v1_2_available: bool,
) -> Result<(u16, Option<crate::hc::AppClient>, Option<crate::hc::AppClient>, Option<crate::hc::AppClient>, Option<crate::hc::AppClient>), String> {
    use crate::hc::AppClient;
    let admin_ws = AdminWebsocket::connect(
        format!("localhost:{}", admin_port),
        Some(crate::conductor::node_origin()),
    )
    .await
    .map_err(|e| format!("Failed to connect to admin WebSocket: {}", e))?;

    let app_port = admin_ws
        .attach_app_interface(0, None, AllowedOrigins::Origins(std::collections::HashSet::from([crate::conductor::node_origin()])), None)
        .await
        .map_err(|e| format!("Failed to attach app interface: {}", e))?;

    log::info!("App interface attached on port {}", app_port);

    // Enabled before anything is asked of them: a conductor can come back
    // from a restart with its apps disabled.
    let enabled = ensure_apps_enabled(&admin_ws).await;

    // Calls are signed with the device's own key in the key store. A cell
    // takes its own agent's calls, so no signing grant is written to any
    // chain (a grant is a chain action that then has to reach the network,
    // one per cell at every start).
    let mut signer = LairAgentSigner::new(std::sync::Arc::new(lair_client.clone()));
    let apps = admin_ws
        .list_apps(Some(AppStatusFilter::Enabled))
        .await
        .map_err(|e| format!("Failed to list apps: {}", e))?;
    for app in &apps {
        for cells in app.cell_info.values() {
            for cell in cells {
                if let CellInfo::Provisioned(provisioned) = cell {
                    signer.add_credentials(provisioned.cell_id.clone(), provisioned.cell_id.agent_pubkey().clone());
                }
            }
        }
    }
    let signer_arc: std::sync::Arc<dyn holochain_client::AgentSigner + Send + Sync> = std::sync::Arc::new(signer);

    // Connect the active (v1.3) AppWebsocket.
    let token_v1_3 = admin_ws
        .issue_app_auth_token(
            IssueAppAuthenticationTokenPayload::for_installed_app_id(ACTIVE_APP_ID_06.into())
                .expiry_seconds(0)
                .single_use(false),
        )
        .await
        .map_err(|e| format!("Failed to issue v1.3 auth token: {}", e))?;

    let app_ws_v1_3 = AppWebsocket::connect(
        format!("localhost:{}", app_port),
        token_v1_3.token,
        signer_arc.clone(),
        Some(crate::conductor::node_origin()),
    )
    .await
    .map(AppClient::V06)
    .map_err(|e| format!("Failed to connect v1.3 app WebSocket: {}", e))?;

    log::info!("v1.3 App WebSocket connected on port {}", app_port);

    // The conductor can list an app as enabled while its cells still start:
    // wait until the active cell answers, enabling the apps again between
    // tries. The question writes nothing.
    for attempt in 1..=READY_TRIES {
        match cell_answer(&app_ws_v1_3.call_zome(crate::names::ROLE_NAME, crate::commands::POLLS_ZOME, IS_THE_CELL_RUNNING, vec![0xc0]).await) {
            CellAnswer::Runs => {
                log::info!("cells ready{}", if attempt > 1 { format!(" after {} s", (attempt - 1) * 3) } else { String::new() });
                break;
            }
            CellAnswer::NotYet if attempt < READY_TRIES => {
                log::info!("cells not ready yet (attempt {}), waiting 3 s", attempt);
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                for id in &enabled {
                    let _ = admin_ws.enable_app(id.clone()).await;
                }
            }
            other => {
                log::warn!("the cell readiness check ended without an answer ({:?})", other);
                break;
            }
        }
    }

    // Connect the v1.2 AppWebsocket if available (for migration reads).
    let app_ws_v1_2 = if v1_2_available {
        match admin_ws
            .issue_app_auth_token(
                IssueAppAuthenticationTokenPayload::for_installed_app_id(APP_ID_V1_2.into())
                    .expiry_seconds(0)
                    .single_use(false),
            )
            .await
        {
            Ok(token_v1_2) => {
                match AppWebsocket::connect(
                    format!("localhost:{}", app_port),
                    token_v1_2.token,
                    signer_arc.clone(),
                    Some(crate::conductor::node_origin()),
                )
                .await
                {
                    Ok(ws) => {
                        log::info!("v1.2 App WebSocket connected for migration reads");
                        Some(AppClient::V06(ws))
                    }
                    Err(e) => {
                        log::warn!("Could not connect v1.2 WebSocket: {}. Migration reads will be skipped.", e);
                        None
                    }
                }
            }
            Err(e) => {
                log::warn!("Could not issue v1.2 auth token: {}. Migration reads will be skipped.", e);
                None
            }
        }
    } else {
        None
    };

    // Connect the v1.1 AppWebsocket if available (for migration reads).
    let app_ws_v1_1 = if v1_1_available {
        match admin_ws
            .issue_app_auth_token(
                IssueAppAuthenticationTokenPayload::for_installed_app_id(APP_ID_V1_1.into())
                    .expiry_seconds(0)
                    .single_use(false),
            )
            .await
        {
            Ok(token_v1_1) => {
                match AppWebsocket::connect(
                    format!("localhost:{}", app_port),
                    token_v1_1.token,
                    signer_arc.clone(),
                    Some(crate::conductor::node_origin()),
                )
                .await
                {
                    Ok(ws) => {
                        log::info!("v1.1 App WebSocket connected for migration reads");
                        Some(AppClient::V06(ws))
                    }
                    Err(e) => {
                        log::warn!("Could not connect v1.1 WebSocket: {}. Migration reads will be skipped.", e);
                        None
                    }
                }
            }
            Err(e) => {
                log::warn!("Could not issue v1.1 auth token: {}. Migration reads will be skipped.", e);
                None
            }
        }
    } else {
        None
    };

    // Connect the v1.0 AppWebsocket if available (for legacy reads).
    let app_ws_v1_0 = if v1_0_available {
        match admin_ws
            .issue_app_auth_token(
                IssueAppAuthenticationTokenPayload::for_installed_app_id(APP_ID_V1_0.into())
                    .expiry_seconds(0)
                    .single_use(false),
            )
            .await
        {
            Ok(token_v1_0) => {
                match AppWebsocket::connect(
                    format!("localhost:{}", app_port),
                    token_v1_0.token,
                    signer_arc,
                    Some(crate::conductor::node_origin()),
                )
                .await
                {
                    Ok(ws) => {
                        log::info!("v1.0 App WebSocket connected for legacy reads");
                        Some(AppClient::V06(ws))
                    }
                    Err(e) => {
                        log::warn!("Could not connect v1.0 WebSocket: {}. Legacy reads will be skipped.", e);
                        None
                    }
                }
            }
            Err(e) => {
                log::warn!("Could not issue v1.0 auth token: {}. Legacy reads will be skipped.", e);
                None
            }
        }
    } else {
        None
    };

    Ok((app_port, Some(app_ws_v1_3), app_ws_v1_2, app_ws_v1_1, app_ws_v1_0))
}

/// Enable every installed app (a conductor can come back from a restart
/// with them disabled) and say which. Safe to call more than once; a
/// failure is logged and the app left as it is.
pub async fn ensure_apps_enabled(admin_ws: &AdminWebsocket) -> Vec<String> {
    let apps = match admin_ws.list_apps(None).await {
        Ok(a) => a,
        Err(e) => {
            log::warn!("ensure_apps_enabled: list_apps failed: {}", e);
            return Vec::new();
        }
    };
    for app in &apps {
        if let Err(e) = admin_ws.enable_app(app.installed_app_id.clone()).await {
            log::warn!("ensure_apps_enabled: failed to enable {}: {}", app.installed_app_id, e);
        }
    }
    apps.into_iter().map(|a| a.installed_app_id).collect()
}

/// A function no zome has. Calling it asks whether the cell runs without
/// writing anything: a running cell answers that the function is missing,
/// one that is not running says so (0.6: CellDisabled, 0.7: CellNotRunning).
const IS_THE_CELL_RUNNING: &str = "__is_the_cell_running";
/// Tries of that question, 3 s apart.
const READY_TRIES: u32 = 6;

#[derive(Debug, PartialEq)]
enum CellAnswer {
    Runs,
    NotYet,
    Other(String),
}

fn cell_answer(result: &Result<Vec<u8>, String>) -> CellAnswer {
    use flowsta_hc_lines::client::{kind_of_message, ZomeErrorKind};
    match result {
        Ok(_) => CellAnswer::Runs,
        Err(e) => match kind_of_message(e) {
            ZomeErrorKind::MissingFunction => CellAnswer::Runs,
            ZomeErrorKind::CellNotRunning => CellAnswer::NotYet,
            _ => CellAnswer::Other(e.chars().take(200).collect()),
        },
    }
}


// ── The Holochain 0.7 line (DNA v1.4, and v1.5 beside it) ────────────

/// One app on the 0.7 conductor, with the version a backup's cell names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct App07 {
    pub app_id: &'static str,
    happ: &'static str,
    pub dna_version: &'static str,
}

/// The apps on the 0.7 conductor, in install order: v1.4 (the active one),
/// then v1.5 (carried records; installed beside v1.4, not called yet).
pub const APPS_07: [App07; 2] = [
    App07 { app_id: APP_ID_V1_4, happ: HAPP_FILE_V1_4, dna_version: "1.4" },
    App07 { app_id: APP_ID_V1_5, happ: HAPP_FILE_V1_5, dna_version: "1.5" },
];

/// What `install_dnas_07` did with one app on this start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install07 {
    /// Installed before; it is enabled again.
    Present,
    /// Installed now, with a new chain.
    Installed,
    /// Rebuilding this key's existing chain from the network (installed now
    /// with `restore_from_dht`, or a restore still running from an earlier
    /// start); `wait_for_restore_07` finishes it.
    Restoring,
}

/// What `install_dnas_07` did with each of `APPS_07`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installs07(pub Vec<(App07, Install07)>);

impl Installs07 {
    /// The apps still rebuilding their chain from the network.
    pub fn restoring(&self) -> Vec<App07> {
        self.0.iter().filter(|(_, i)| *i == Install07::Restoring).map(|(a, _)| *a).collect()
    }

    /// Whether anything was installed on this start (a restore included).
    pub fn any_new(&self) -> bool {
        self.0.iter().any(|(_, i)| *i != Install07::Present)
    }
}

/// Install `APPS_07` on the 0.7.1 conductor under the same agent key the 0.6
/// conductor uses (the key lives in the shared lair; the DNA hashes differ,
/// so one key on two conductors is allowed). Re-enables an installed app.
///
/// `restore`: the versions whose chain this key already has on the network
/// (an adopted key, from its backup's cells); those install without genesis
/// and rebuild that chain from peers. A fresh genesis under such a key starts
/// a second chain: in 0.7.1 it shares one store with the old chain arriving
/// from peers, and the device's writes fail or fork the chain. An installed
/// v1.5 has a chain even before the app writes to it (its genesis).
pub async fn install_dnas_07(
    admin_port: u16,
    resource_dir: &Path,
    agent_key_raw39: &[u8],
    restore: &[String],
) -> Result<Installs07, String> {
    use holochain_client_07::AdminWebsocket;

    let admin_ws = AdminWebsocket::connect(
        format!("localhost:{}", admin_port),
        Some(crate::conductor::node_origin()),
    )
    .await
    .map_err(|e| format!("Failed to connect to the 0.7 admin WebSocket: {}", e))?;
    let existing = admin_ws
        .list_apps(None)
        .await
        .map_err(|e| format!("Failed to list apps (0.7): {}", e))?;
    let mut done = Vec::new();
    for app in APPS_07 {
        let restore = restore.iter().any(|v| v == app.dna_version);
        done.push((app, install_one_07(&admin_ws, &existing, resource_dir, agent_key_raw39, app, restore).await?));
    }
    Ok(Installs07(done))
}

async fn install_one_07(
    admin_ws: &holochain_client_07::AdminWebsocket,
    existing: &[holochain_client_07::AppInfo],
    resource_dir: &Path,
    agent_key_raw39: &[u8],
    app: App07,
    restore: bool,
) -> Result<Install07, String> {
    use holochain_client_07::InstallAppPayload;
    use holochain_types_07::app::{AppBundleSource, AppStatus};
    use holochain_types_07::prelude::AgentPubKey;

    let v = app.dna_version;
    if let Some(info) = existing.iter().find(|a| a.installed_app_id == app.app_id) {
        match &info.status {
            // The conductor resumes a restore by itself after a restart.
            AppStatus::AwaitingRestore => {
                log::info!("ProofPoll v{} is still restoring its chain from the network (0.7)", v);
                return Ok(Install07::Restoring);
            }
            AppStatus::Unrecoverable(_, reason) => {
                return Err(unrecoverable_message(&format!("{:?}", reason)));
            }
            // A restore that finished while ProofPoll was closed: the chain
            // is there and not yet enabled. `wait_for_restore_07` compares
            // it with the backup before enabling it.
            AppStatus::Disabled(_) if restore => {
                log::info!("ProofPoll v{} finished restoring while ProofPoll was closed (0.7)", v);
                return Ok(Install07::Restoring);
            }
            _ => {}
        }
        admin_ws
            .enable_app(app.app_id.to_string())
            .await
            .map_err(|e| format!("Failed to re-enable v{}: {}", v, e))?;
        log::info!("ProofPoll v{} DNA present and enabled (0.7)", v);
        return Ok(Install07::Present);
    }
    let happ_path = resource_dir.join(app.happ);
    if !happ_path.exists() {
        return Err(format!("ProofPoll v{} hApp bundle not found at {:?}", v, happ_path));
    }
    log::info!(
        "Installing ProofPoll v{} DNA from {:?} (0.7{})...",
        v,
        happ_path,
        if restore { ", restoring this key's chain from the network" } else { "" }
    );
    let payload = InstallAppPayload {
        source: AppBundleSource::Path(happ_path),
        agent_key: Some(AgentPubKey::from_raw_39(agent_key_raw39.to_vec())),
        installed_app_id: Some(app.app_id.to_string()),
        network_seed: None,
        roles_settings: None,
        ignore_genesis_failure: false,
        restore_from_dht: restore,
    };
    admin_ws
        .install_app(payload)
        .await
        .map_err(|e| format!("Failed to install v{} DNA: {}", v, e))?;
    if restore {
        return Ok(Install07::Restoring);
    }
    admin_ws
        .enable_app(app.app_id.to_string())
        .await
        .map_err(|e| format!("Failed to enable v{} DNA: {}", v, e))?;
    log::info!("ProofPoll v{} DNA installed and enabled (0.7)", v);
    Ok(Install07::Installed)
}

/// What a restore that can never finish says (a validated chain-integrity
/// warrant against the key: Holochain's terminal `Unrecoverable`).
fn unrecoverable_message(reason: &str) -> String {
    format!(
        "This key's history on the network cannot be restored: the network holds a \
         warrant against it ({}). Your published polls and votes are unchanged. Use a new \
         key on this device instead (Identity, Backups and recovery).",
        reason
    )
}

/// Set when the person chose to go on with a restore that is missing the
/// old device's last records (the start screen's button). Read by
/// `wait_for_restore_07`; never cleared, the choice holds for this start.
pub static RESTORE_ACCEPT_SHORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set by the start screen's "Try again" while a short restore is set aside;
/// taken (and cleared) by the start's wait in `conductor.rs`.
pub static RESTORE_TRY_AGAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// When a short restore was last set aside (unix seconds; 0: none is).
pub static RESTORE_SET_ASIDE_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long after a short restore is set aside "Try again" is taken. Each
/// try puts this device on the network under the key for a moment, and the
/// peers then follow it and not the old device until the old device's notes
/// are back: tried every minute, the old device's last action on one chain
/// never arrived in twenty (matrix 2026-11-13); tried once after eight, both
/// chains came back whole.
pub const RETRY_AFTER_SECS: u64 = 5 * 60;

fn unix_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Seconds until "Try again" is taken; 0 when it is, or nothing is set aside.
pub fn retry_in_secs() -> u32 {
    retry_in(RESTORE_SET_ASIDE_AT.load(std::sync::atomic::Ordering::SeqCst), unix_secs())
}

pub(crate) fn retry_in(set_aside_at: u64, now: u64) -> u32 {
    if set_aside_at == 0 {
        return 0;
    }
    (set_aside_at + RETRY_AFTER_SECS).saturating_sub(now) as u32
}

/// The person pressed "Try again": taken once the wait is over.
pub fn ask_to_try_again() -> bool {
    if retry_in_secs() > 0 {
        return false;
    }
    RESTORE_TRY_AGAIN.store(true, std::sync::atomic::Ordering::SeqCst);
    true
}

pub(crate) fn note_set_aside(now_set_aside: bool) {
    RESTORE_SET_ASIDE_AT.store(if now_set_aside { unix_secs() } else { 0 }, std::sync::atomic::Ordering::SeqCst);
}

/// What a finished restore came back with (the library's type): `Whole`
/// is enabled; `Short` is not, the network's copy ending at `have` and the
/// backup at `want` (the peers a restore asks agreed on a head from before
/// the old device's last writes reached them).
pub use flowsta_hc_lines::restore::Restored;

/// Wait for `app`'s restore to finish, then enable it. Holochain retries by
/// itself (no peers, too few peers agreeing on the chain head, a gap), so
/// there is no time limit here: `progress` hears the seconds waited every
/// few seconds, for the start screen.
///
/// `backup_head`: the highest seq the backup holds for this version. A
/// restore that ends before it is not enabled (`Restored::Short`) unless the
/// person chose to go on: a chain enabled there would be written on from a
/// point the old device already wrote past.
pub async fn wait_for_restore_07(
    admin_port: u16,
    app: App07,
    backup_head: Option<u32>,
    progress: impl Fn(u64),
) -> Result<Restored, String> {
    use flowsta_hc_lines::restore::{finish, RestoreError};
    let admin = admin_07(admin_port).await?;
    let accept = RESTORE_ACCEPT_SHORT.load(std::sync::atomic::Ordering::SeqCst);
    match finish(&admin, app.app_id, backup_head, accept, |waited| progress(waited.as_secs())).await {
        Ok(restored) => Ok(restored),
        Err(RestoreError::Unrecoverable(reason)) => Err(unrecoverable_message(&reason)),
        Err(RestoreError::NotInstalled(_)) => Err(format!("v{} is not installed (0.7)", app.dna_version)),
        Err(e) => Err(format!("v{}: {}", app.dna_version, e)),
    }
}

/// The v1.5 cell's `polls` coordinator revision. A coordinator is not part
/// of the DNA hash: a change to it reaches the same network, delivered with
/// the app. Rev 2 (0.6.0): `remove_carried_link`, so Disconnect can remove
/// an identity link made on an older DNA and carried to v1.5.
pub const POLLS_COORDINATOR_REV_V1_5: u32 = 2;
const POLLS_COORDINATOR_WASM_V1_5: &str = "polls_coordinator_v1_5.wasm";

/// Hot-swap the v1.5 cell's `polls` coordinator to the bundled one. Run at
/// every start: the call is cheap and repeatable, and an install that got
/// v1.5 from an earlier build keeps that build's coordinator otherwise. A
/// failure is logged and tried again at the next start.
pub async fn ensure_polls_coordinator_07(admin_port: u16, resource_dir: &Path) -> Result<(), String> {
    let wasm = std::fs::read(resource_dir.join(POLLS_COORDINATOR_WASM_V1_5)).map_err(|e| format!("read {}: {}", POLLS_COORDINATOR_WASM_V1_5, e))?;
    let admin = admin_07(admin_port).await?;
    let apps = admin.list_apps().await.map_err(|e| format!("list_apps: {}", e))?;
    let Some(app) = apps.iter().find(|a| a.app_id == APP_ID_V1_5) else {
        return Ok(());
    };
    let cell = app.first_cell().ok_or("no provisioned v1.5 cell")?;
    admin
        .update_coordinators(cell, flowsta_hc_lines::CoordinatorZome { name: "polls", wasm })
        .await
        .map_err(|e| format!("update_coordinators: {}", e))?;
    log::info!("[0.7] polls coordinator ensured at rev {} on {}", POLLS_COORDINATOR_REV_V1_5, APP_ID_V1_5);
    Ok(())
}

/// The library's admin client on the 0.7 conductor.
async fn admin_07(admin_port: u16) -> Result<flowsta_hc_lines::AdminClient, String> {
    flowsta_hc_lines::AdminClient::connect(crate::hc::Line::V07, admin_port, &crate::conductor::node_origin())
        .await
        .map_err(|e| format!("Failed to connect to the 0.7 admin WebSocket: {}", e))
}

/// A team's network of this app for one generation of the team's space:
/// the active bundle installed under the space's own network seed (or
/// enabled when it is already there), and connected. Only someone whose
/// Vault gave them the seed can join it. Returns its installed id and its
/// client.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn open_team_07(
    admin_port: u16,
    app_port: u16,
    lair_client: &lair_keystore_api_07::LairClient,
    resource_dir: &Path,
    agent_key: &[u8],
    team: &str,
    generation: u32,
    network_seed: &str,
) -> Result<(String, crate::hc::AppClient), String> {
    use holochain_client_07::{AdminWebsocket, AppStatusFilter, AppWebsocket, CellInfo, IssueAppAuthenticationTokenPayload, LairAgentSigner};
    let bundle = resource_dir.join(HAPP_FILE_V1_5);
    let app_id = admin_07(admin_port)
        .await?
        .install_team(&flowsta_hc_lines::team::TeamInstall { own_prefix: crate::names::INSTALLED_APP_PREFIX, team, generation, network_seed, bundle: &bundle, agent_key })
        .await
        .map_err(|e| format!("The team's network was not installed: {}", e))?;
    let admin_ws = AdminWebsocket::connect(format!("localhost:{}", admin_port), Some(crate::conductor::node_origin()))
        .await
        .map_err(|e| format!("Failed to connect to the 0.7 admin WebSocket: {}", e))?;
    let apps = admin_ws.list_apps(Some(AppStatusFilter::Enabled)).await.map_err(|e| format!("Failed to list apps (0.7): {}", e))?;
    let app = apps.iter().find(|a| a.installed_app_id == app_id).ok_or("The team's network is installed and not running")?;
    // Signed with the device's own key, as every other call (`setup_app_interface_07`).
    let mut signer = LairAgentSigner::new(std::sync::Arc::new(lair_client.clone()));
    for cells in app.cell_info.values() {
        for cell in cells {
            if let CellInfo::Provisioned(provisioned) = cell {
                signer.add_credentials(provisioned.cell_id.clone(), provisioned.cell_id.agent_pubkey().clone());
            }
        }
    }
    let token = admin_ws
        .issue_app_auth_token(IssueAppAuthenticationTokenPayload::for_installed_app_id(app_id.clone()).expiry_seconds(0).single_use(false))
        .await
        .map_err(|e| format!("Failed to issue the team network's auth token: {}", e))?;
    let ws = AppWebsocket::connect(format!("localhost:{}", app_port), token.token, std::sync::Arc::new(signer), Some(crate::conductor::node_origin()))
        .await
        .map_err(|e| format!("Failed to connect to the team's network: {}", e))?;
    let client = crate::hc::AppClient::V07(ws);
    for attempt in 1..=READY_TRIES {
        match cell_answer(&client.call_zome(crate::names::ROLE_NAME, crate::commands::POLLS_ZOME, IS_THE_CELL_RUNNING, vec![0xc0]).await) {
            CellAnswer::Runs => break,
            CellAnswer::NotYet if attempt < READY_TRIES => {
                let _ = admin_ws.enable_app(app_id.clone()).await;
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
            other => {
                log::warn!("a team's cell did not say it runs ({:?})", other);
                break;
            }
        }
    }
    Ok((app_id, client))
}

/// Every team's network installed on the 0.7 line, each generation by itself.
pub(crate) async fn team_networks_07(admin_port: u16) -> Result<Vec<flowsta_hc_lines::team::TeamNetwork>, String> {
    admin_07(admin_port).await?.team_networks(crate::names::INSTALLED_APP_PREFIX).await.map_err(|e| e.to_string())
}

/// Switch a team's network off. What it holds stays on this device.
pub(crate) async fn switch_team_off_07(admin_port: u16, app_id: &str) -> Result<(), String> {
    admin_07(admin_port).await?.disable(app_id).await.map_err(|e| e.to_string())
}

/// Set a short restore aside: remove what was restored, which also takes
/// this device off the network under the key. While it restores, a device
/// announces itself as the key's agent, and the peers then follow it instead
/// of the old device (one address per key): the old device's gossip rounds
/// time out and its last records never leave it (matrix 2026-11-13, twenty
/// minutes). Away from the network, the old device can hand them over.
pub async fn set_short_restore_aside_07(admin_port: u16, app: App07) -> Result<(), String> {
    let admin = admin_07(admin_port).await?;
    flowsta_hc_lines::restore::set_aside(&admin, app.app_id, crate::names::INSTALLED_APP_PREFIX)
        .await
        .map_err(|e| format!("Failed to remove the short restore of v{}: {}", app.dna_version, e))?;
    log::info!("[restore] v{}: the short restore is set aside and this device is off the network under the key", app.dna_version);
    Ok(())
}

/// Ask the network again for `app`'s chain after a short restore was set aside.
pub async fn ask_again_07(
    admin_port: u16,
    resource_dir: &Path,
    agent_key_raw39: &[u8],
    app: App07,
) -> Result<(), String> {
    use holochain_client_07::AdminWebsocket;
    let admin_ws = AdminWebsocket::connect(
        format!("localhost:{}", admin_port),
        Some(crate::conductor::node_origin()),
    )
    .await
    .map_err(|e| format!("Failed to connect to the 0.7 admin WebSocket: {}", e))?;
    match install_one_07(&admin_ws, &[], resource_dir, agent_key_raw39, app, true).await? {
        Install07::Restoring => Ok(()),
        other => Err(format!("v{} did not start restoring again ({:?})", app.dna_version, other)),
    }
}

/// The 0.7 app interface: the port, the active (v1.5) client, and the v1.4
/// client when v1.4 is installed.
pub async fn setup_app_interface_07(admin_port: u16, lair_client: &lair_keystore_api_07::LairClient) -> Result<(u16, crate::hc::AppClient, Option<crate::hc::AppClient>), String> {
    use holochain_client_07::{
        AdminWebsocket, AllowedOrigins, AppStatusFilter, AppWebsocket, CellInfo,
        IssueAppAuthenticationTokenPayload, LairAgentSigner,
    };

    let admin_ws = AdminWebsocket::connect(
        format!("localhost:{}", admin_port),
        Some(crate::conductor::node_origin()),
    )
    .await
    .map_err(|e| format!("Failed to connect to the 0.7 admin WebSocket: {}", e))?;
    let app_port = admin_ws
        .attach_app_interface(0, None, AllowedOrigins::Origins(std::collections::HashSet::from([crate::conductor::node_origin()])), None)
        .await
        .map_err(|e| format!("Failed to attach the 0.7 app interface: {}", e))?;
    log::info!("0.7 app interface attached on port {}", app_port);

    // Signed with the device's own key in the 0.7 key store: no signing
    // grant is written to any chain (see `setup_app_interface`).
    let mut signer = LairAgentSigner::new(std::sync::Arc::new(lair_client.clone()));
    let apps = admin_ws
        .list_apps(Some(AppStatusFilter::Enabled))
        .await
        .map_err(|e| format!("Failed to list apps (0.7): {}", e))?;
    for app in &apps {
        for cells in app.cell_info.values() {
            for cell in cells {
                if let CellInfo::Provisioned(provisioned) = cell {
                    signer.add_credentials(provisioned.cell_id.clone(), provisioned.cell_id.agent_pubkey().clone());
                }
            }
        }
    }
    let signer_arc: std::sync::Arc<dyn holochain_client_07::AgentSigner + Send + Sync> = std::sync::Arc::new(signer);
    // One app websocket per app: a token names one installed app.
    let connect = |app_id: &'static str| {
        let (admin_ws, signer) = (&admin_ws, signer_arc.clone());
        async move {
            let token = admin_ws
                .issue_app_auth_token(
                    IssueAppAuthenticationTokenPayload::for_installed_app_id(app_id.into())
                        .expiry_seconds(0)
                        .single_use(false),
                )
                .await
                .map_err(|e| format!("Failed to issue the {} auth token: {}", app_id, e))?;
            let ws = AppWebsocket::connect(format!("localhost:{}", app_port), token.token, signer, Some(crate::conductor::node_origin()))
                .await
                .map_err(|e| format!("Failed to connect the {} app WebSocket: {}", app_id, e))?;
            log::info!("{} App WebSocket connected on port {} (0.7)", app_id, app_port);
            let client = crate::hc::AppClient::V07(ws);
            // Cells can take a few seconds after an install or a restart.
            for attempt in 1..=READY_TRIES {
                match cell_answer(&client.call_zome(crate::names::ROLE_NAME, crate::commands::POLLS_ZOME, IS_THE_CELL_RUNNING, vec![0xc0]).await) {
                    CellAnswer::Runs => break,
                    CellAnswer::NotYet if attempt < READY_TRIES => {
                        let _ = admin_ws.enable_app(app_id.to_string()).await;
                        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    }
                    other => {
                        log::warn!("the {} cell did not say it runs ({:?})", app_id, other);
                        break;
                    }
                }
            }
            Ok::<_, String>(client)
        }
    };
    let active = connect(ACTIVE_APP_ID).await?;
    let v1_4 = if apps.iter().any(|a| a.installed_app_id == APP_ID_V1_4) {
        match connect(APP_ID_V1_4).await {
            Ok(c) => Some(c),
            Err(e) => {
                log::warn!("v1.4 is not read this start: {}", e);
                None
            }
        }
    } else {
        None
    };
    Ok((app_port, active, v1_4))
}

#[cfg(test)]
mod restore_tests {
    use flowsta_hc_lines::restore::short_by as restore_is_short;

    #[test]
    fn the_readiness_question_reads_each_line_s_answer() {
        use super::{cell_answer, CellAnswer};
        assert_eq!(cell_answer(&Ok(vec![0xc0])), CellAnswer::Runs);
        let missing = "ExternalApiWireError(InternalError(\"Attempted to call a zome function that doesn't exist: Zome: polls Fn __is_the_cell_running\"))";
        assert_eq!(cell_answer(&Err(missing.to_string())), CellAnswer::Runs);
        let off_07 = "ExternalApiWireError(InternalError(\"Conductor returned an error while using a ConductorApi: CellNotRunning(CellId(DnaHash(uhC0k), AgentPubKey(uhCAk)))\"))";
        assert_eq!(cell_answer(&Err(off_07.to_string())), CellAnswer::NotYet);
        let off_06 = "ExternalApiWireError(InternalError(\"Conductor returned an error while using a ConductorApi: CellDisabled(CellId(DnaHash(uhC0k), AgentPubKey(uhCAk)))\"))";
        assert_eq!(cell_answer(&Err(off_06.to_string())), CellAnswer::NotYet);
        assert!(matches!(cell_answer(&Err("Websocket closed".to_string())), CellAnswer::Other(_)));
    }

    #[test]
    fn try_again_waits_five_minutes_after_a_short_restore_is_set_aside() {
        use super::{retry_in, RETRY_AFTER_SECS};
        assert_eq!(retry_in(0, 1_000), 0, "nothing set aside, nothing to wait for");
        assert_eq!(retry_in(1_000, 1_000), RETRY_AFTER_SECS as u32);
        assert_eq!(retry_in(1_000, 1_000 + RETRY_AFTER_SECS - 1), 1);
        assert_eq!(retry_in(1_000, 1_000 + RETRY_AFTER_SECS), 0);
        assert_eq!(retry_in(1_000, 9_999), 0);
    }

    #[test]
    fn a_restore_is_short_only_when_it_ends_before_the_backup() {
        // The 11-12 matrix miss: the network agreed on seq 37, the backup held to 39.
        assert_eq!(restore_is_short(Some(37), Some(39)), Some((37, 39)));
        // As far as the backup, or further (the old device wrote after its backup).
        assert_eq!(restore_is_short(Some(39), Some(39)), None);
        assert_eq!(restore_is_short(Some(44), Some(39)), None);
        // A marker from before the per-version heads: nothing to compare.
        assert_eq!(restore_is_short(Some(3), None), None);
        // An empty chain against a backup with records; against one with none.
        assert_eq!(restore_is_short(None, Some(5)), Some((0, 5)));
        assert_eq!(restore_is_short(None, Some(0)), None);
    }
}
