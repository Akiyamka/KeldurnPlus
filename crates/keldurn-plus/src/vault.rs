//! The guild vault window addon, owned like the finder: written below the launcher's local
//! state, never into the game install.

use std::path::Path;

use anyhow::Result;

const OWNER: &str = "keldurn-plus guild vault\n";
const MARKER: &str = ".keldurn-plus-owned";
const FILES: [(&str, &str); 2] = [
    (
        "KeldurnVault.toc",
        include_str!("../addons/KeldurnVault/KeldurnVault.toc"),
    ),
    (
        "KeldurnVault.lua",
        include_str!("../addons/KeldurnVault/KeldurnVault.lua"),
    ),
];

pub fn install(state: &Path) -> Result<()> {
    crate::finder::install_owned(state, "KeldurnVault", MARKER, OWNER, &FILES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_beside_the_finder_and_refuses_a_foreign_folder() {
        let state =
            std::env::temp_dir().join(format!("keldurn-vault-addon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        std::fs::create_dir_all(&state).unwrap();
        install(&state).unwrap();
        crate::finder::install(&state).unwrap();
        let lua =
            std::fs::read_to_string(state.join("AddOns/KeldurnVault/KeldurnVault.lua")).unwrap();
        assert!(lua.contains("KeldurnVaultSnapshot"));
        install(&state).unwrap();
        std::fs::remove_file(state.join("AddOns/KeldurnVault").join(MARKER)).unwrap();
        assert!(install(&state).is_err());
        std::fs::remove_dir_all(state).unwrap();
    }
}
