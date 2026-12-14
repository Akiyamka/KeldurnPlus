//! Our owned addon lives below the launcher's separate local state, never in the game install.

use std::path::Path;

use anyhow::{bail, Context, Result};

// The owner text and the `.keldurn-linux-owned` marker keep the pre-rename name: installs
// already carry them, and a changed value would make `install` refuse their KeldurnFinder.
const OWNER: &str = "keldurn-linux desktop finder\n";
const FILES: [(&str, &str); 2] = [
    (
        "KeldurnFinder.toc",
        include_str!("../addons/KeldurnFinder/KeldurnFinder.toc"),
    ),
    (
        "KeldurnFinder.lua",
        include_str!("../addons/KeldurnFinder/KeldurnFinder.lua"),
    ),
];

/// Native build 10 `/api/play` accepts the string `"1"`; JSON booleans/numbers do not enable it
/// (`0x1442720d5`, `0x14428996a..0x14428997b`).
pub fn enabled(metadata: &serde_json::Map<String, serde_json::Value>) -> bool {
    metadata
        .get("keldurn_dungeons_client_enable")
        .and_then(serde_json::Value::as_str)
        == Some("1")
}

pub fn install(state: &Path) -> Result<()> {
    install_owned(
        state,
        "KeldurnFinder",
        ".keldurn-linux-owned",
        OWNER,
        &FILES,
    )
}

/// Write an addon we own into the local state's `AddOns/<name>`, marked by `marker` holding
/// `owner`; refuse a folder without that marker, so a player's own addon of the same name stays.
pub(crate) fn install_owned(
    state: &Path,
    name: &str,
    marker: &str,
    owner: &str,
    files: &[(&str, &str)],
) -> Result<()> {
    let addons = state.join("AddOns");
    reject_symlink(&addons)?;
    std::fs::create_dir_all(&addons).context("creating local addon directory")?;
    let owned = addons.join(name);
    reject_symlink(&owned)?;
    let marker = owned.join(marker);
    if owned.exists() {
        reject_symlink(&marker)?;
        if std::fs::read_to_string(&marker).ok().as_deref() != Some(owner) {
            bail!("local {name} directory is not owned by this launcher");
        }
    } else {
        std::fs::create_dir(&owned).with_context(|| format!("creating owned {name} addon"))?;
        std::fs::write(&marker, owner).with_context(|| format!("marking owned {name} addon"))?;
    }
    for (file, content) in files {
        let path = owned.join(file);
        reject_symlink(&path)?;
        if std::fs::read_to_string(&path).ok().as_deref() != Some(*content) {
            std::fs::write(path, content)
                .with_context(|| format!("updating owned {name} addon"))?;
        }
    }
    Ok(())
}

fn reject_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            bail!("local finder path must not be a symbolic link")
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("checking local finder path"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "keldurn-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn only_native_string_one_enables_dungeons() {
        for (value, expected) in [
            (None, false),
            (Some(serde_json::json!("0")), false),
            (Some(serde_json::json!("1")), true),
            (Some(serde_json::json!(true)), false),
            (Some(serde_json::json!(1)), false),
            (Some(serde_json::json!("01")), false),
        ] {
            let mut metadata = serde_json::Map::new();
            if let Some(value) = value {
                metadata.insert("keldurn_dungeons_client_enable".to_owned(), value);
            }
            assert_eq!(enabled(&metadata), expected);
        }
    }

    #[test]
    fn installer_updates_only_owned_files_and_refuses_foreign_directories() {
        let state = temp_dir("finder-addon");
        install(&state).unwrap();
        let foreign = state.join("AddOns/OtherAddon");
        std::fs::create_dir(&foreign).unwrap();
        std::fs::write(foreign.join("keep.lua"), "user content").unwrap();
        std::fs::write(state.join("AddOns/KeldurnFinder/extra.lua"), "user extra").unwrap();
        install(&state).unwrap();
        assert_eq!(
            std::fs::read_to_string(foreign.join("keep.lua")).unwrap(),
            "user content"
        );
        assert_eq!(
            std::fs::read_to_string(state.join("AddOns/KeldurnFinder/extra.lua")).unwrap(),
            "user extra"
        );
        std::fs::remove_file(state.join("AddOns/KeldurnFinder/.keldurn-linux-owned")).unwrap();
        assert!(install(&state).is_err());
        std::fs::remove_dir_all(state).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn installer_never_follows_addon_symlinks() {
        let state = temp_dir("finder-symlink");
        let external = state.join("fixture-install");
        std::fs::create_dir_all(&external).unwrap();
        std::os::unix::fs::symlink(&external, state.join("AddOns")).unwrap();
        assert!(install(&state).is_err());
        assert!(std::fs::read_dir(&external).unwrap().next().is_none());
        std::fs::remove_dir_all(state).unwrap();
    }
}
