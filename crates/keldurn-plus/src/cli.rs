//! CLI modes are selected before constructing any account/keyring/network service.

use std::path::PathBuf;

use clap::Parser;

#[derive(Parser)]
#[command(version, about = "Native desktop client for Keldurn")]
pub struct Args {
    #[arg(long, required_unless_present = "logout")]
    pub data: Option<PathBuf>,
    #[arg(long)]
    pub state_dir: Option<PathBuf>,
    #[arg(long, conflicts_with_all = ["offline", "logout"])]
    pub check_data: bool,
    #[arg(long, requires = "check_data")]
    pub verify_hashes: bool,
    #[arg(long, conflicts_with = "logout")]
    pub offline: bool,
    #[arg(long)]
    pub logout: bool,
}

/// Call only on the main thread before starting helper/game runtime threads.
pub fn clear_inherited_game_environment() {
    let variables = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| {
            let key = key.to_string_lossy();
            matches!(
                key.as_ref(),
                "WOW_USER"
                    | "WOW_PASS"
                    | "WOW_CHAR"
                    | "WOW_HOST"
                    | "WOW_REALM"
                    | "WOW_PIN"
                    | "WOW_PIN_TOTP"
                    | "WOW_RIG"
                    | "WOW_ALLOW_ACCOUNT"
                    | "WOW_MOVE_TRACE_CHAT"
            ) || key.starts_with("WOW_PROBE_")
                || key.starts_with("WOW_CAPTURE")
                || key.starts_with("KELDURN_")
        })
        .collect::<Vec<_>>();
    for key in variables {
        std::env::remove_var(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_validation_is_local_and_requires_data() {
        assert!(Args::try_parse_from([
            "client",
            "--data",
            "/fixture",
            "--check-data",
            "--verify-hashes"
        ])
        .is_ok());
        assert!(Args::try_parse_from(["client", "--data", "/fixture", "--offline"]).is_ok());
        assert!(Args::try_parse_from(["client", "--verify-hashes"]).is_err());
        assert!(Args::try_parse_from(["client", "--offline"]).is_err());
        assert!(Args::try_parse_from(["client", "--logout"]).is_ok());
        assert!(Args::try_parse_from([
            "client",
            "--data",
            "/fixture",
            "--check-data",
            "--offline"
        ])
        .is_err());
    }
}
