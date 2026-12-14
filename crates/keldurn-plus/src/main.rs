use std::sync::Arc;

use anyhow::{Context, Result};
use benilla_app::BuildId;
use clap::Parser;
use keldurn_plus::{
    auth::{AuthClient, DesktopBrowser},
    cli::{clear_inherited_game_environment, Args},
    data::check_data,
    session::{Session, SessionStore},
    transport::{BoundBridges, TransportConfig},
};

/// The account session's platform store: Secret Service through `secret-tool`, or the Windows
/// Credential Manager.
fn session_store() -> Arc<dyn SessionStore> {
    #[cfg(windows)]
    {
        Arc::new(keldurn_plus::session::WinCredStore)
    }
    #[cfg(not(windows))]
    {
        Arc::new(keldurn_plus::session::SecretToolStore::default())
    }
}

fn main() -> std::process::ExitCode {
    match launch() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Keldurn: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn launch() -> Result<()> {
    let args = Args::parse();
    if args.check_data {
        let report = check_data(
            args.data.as_deref().context("--data is required")?,
            args.verify_hashes,
        )?;
        println!(
            "Checked {} files, {} objects, {} logical bytes; SHA-256 verified {} objects.",
            report.files, report.objects, report.logical_bytes, report.verified_objects
        );
        return Ok(());
    }
    // No Tokio/reqwest/game threads exist while environment is configured.
    clear_inherited_game_environment();
    if let Some(data) = args.data.as_deref() {
        let data = std::fs::canonicalize(data).context("opening game data directory")?;
        benilla_formats::Chain::open(&data).context("opening game resources")?;
        std::env::set_var("WOW_DATA", data);
    }
    let state = args.state_dir.unwrap_or(
        std::env::current_exe()?
            .parent()
            .context("client binary has no directory")?
            .join(".keldurn-state"),
    );
    if !args.logout {
        std::fs::create_dir_all(&state).context("creating local client state")?;
    }
    std::env::set_var("BENILLA_HOME", &state);
    std::env::set_var("KELDURN_LOCAL_SETTINGS", "1");
    if args.offline {
        std::env::set_var("KELDURN_OFFLINE", "1");
        return run_game();
    }

    let (session, admission) = {
        // Dropping this current-thread runtime joins its blocking work before any
        // game credential environment is changed or background bridge is started.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let session = Session::load(session_store()).await;
            let client = AuthClient::production(session.clone())?;
            if args.logout {
                client.logout().await?;
                return Ok((session, None));
            }
            let admission = client.admission(&DesktopBrowser).await?;
            Ok::<_, anyhow::Error>((session, Some(admission)))
        })?
    };
    let Some(admission) = admission else {
        println!("Signed out of Keldurn.");
        return Ok(());
    };
    keldurn_plus::finder::install(&state)?;
    keldurn_plus::vault::install(&state)?;
    std::env::set_var("KELDURN_EXTENSIONS", "1");
    // Keldurn's realm runs Turtle WoW and checks the Turtle client's integrity hash at logon.
    std::env::set_var("KELDURN_TURTLE", "1");
    if keldurn_plus::finder::enabled(&admission.metadata) {
        std::env::set_var("KELDURN_DUNGEONS", "1");
    }
    // The account's turned-in quests, for the game's KeldurnGetCompletedQuestIds.
    std::env::set_var(
        keldurn_plus::quest_history::ENV,
        keldurn_plus::quest_history::encode(&admission.quest_history),
    );
    let bridges = BoundBridges::bind()?;
    std::env::set_var("WOW_HOST", bridges.login_addr.to_string());
    std::env::set_var("KELDURN_WORLD_HOST", bridges.world_addr.to_string());
    std::env::set_var("WOW_USER", &admission.user);
    std::env::set_var("WOW_PASS", &admission.password);
    std::env::set_var("WOW_REALM", &admission.realm);
    // Retain all admission metadata in memory for later Keldurn consumers.
    let _admission = admission;
    let config = TransportConfig::production(session.clone())?;
    let _bridges = bridges.start(session, config)?;
    run_game()
}

fn run_game() -> Result<()> {
    let result = benilla_app::run(BuildId {
        version: env!("CARGO_PKG_VERSION"),
        describe: env!("BENILLA_GIT_DESCRIBE"),
        sha: env!("BENILLA_GIT_SHA"),
        short: env!("BENILLA_GIT_SHORT"),
        date: env!("BENILLA_GIT_DATE"),
        profile: env!("BENILLA_PROFILE"),
        project_dir: env!("BENILLA_PROJECT_DIR"),
        ..Default::default()
    });
    if result.is_error() {
        anyhow::bail!("game exited unsuccessfully");
    }
    Ok(())
}
