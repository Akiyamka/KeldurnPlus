//! The installed Keldurn manifest and its complete, uncompressed local objects. No network I/O.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

use crate::{ChainEntry, ResolvedFile};

pub(crate) const ACTIVE: &str = "keldurn-resources.active";

pub(crate) struct ContentStore {
    manifest: PathBuf,
    files: BTreeMap<String, Entry>,
}

struct Entry {
    object: PathBuf,
    bytes: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    files: Vec<ManifestFile>,
}

#[derive(Deserialize)]
struct ManifestFile {
    name: String,
    bytes: u64,
    sha256: String,
}

impl ContentStore {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        let root = std::fs::canonicalize(root)
            .with_context(|| format!("resolving resource directory {}", root.display()))?;
        let active = root.join(ACTIVE);
        let selected = std::fs::read_to_string(&active)
            .with_context(|| format!("reading active resource manifest {}", active.display()))?;
        let selected = digest(selected.trim())
            .with_context(|| format!("invalid manifest selector in {}", active.display()))?;
        let manifest = root.join(format!("manifest-{selected}.json"));
        let bytes = std::fs::read(&manifest)
            .with_context(|| format!("reading resource manifest {}", manifest.display()))?;
        let parsed: Manifest = serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing resource manifest {}", manifest.display()))?;
        if parsed.schema != 1 {
            bail!(
                "unsupported resource manifest schema {} in {}",
                parsed.schema,
                manifest.display()
            );
        }
        let mut files = BTreeMap::new();
        for entry in parsed.files {
            let name = game_path(&entry.name).with_context(|| {
                format!(
                    "invalid resource name {:?} in {}",
                    entry.name,
                    manifest.display()
                )
            })?;
            let sha256 = digest(&entry.sha256).with_context(|| {
                format!(
                    "invalid object digest for resource {} in {}",
                    entry.name,
                    manifest.display()
                )
            })?;
            let object = root.join("objects").join(&sha256);
            if files
                .insert(
                    name,
                    Entry {
                        object,
                        bytes: entry.bytes,
                        sha256,
                    },
                )
                .is_some()
            {
                bail!(
                    "duplicate resource name {:?} in {}",
                    entry.name,
                    manifest.display()
                );
            }
        }
        Ok(Self { manifest, files })
    }

    pub(crate) fn manifest(&self) -> &Path {
        &self.manifest
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        game_path(name).is_ok_and(|key| self.files.contains_key(&key))
    }

    pub(crate) fn path(&self, name: &str) -> Option<&Path> {
        self.files
            .get(&game_path(name).ok()?)
            .map(|entry| entry.object.as_path())
    }

    pub(crate) fn resolve(&self, name: &str) -> Result<ResolvedFile> {
        let key = game_path(name).with_context(|| format!("invalid resource path {name:?}"))?;
        let entry = self
            .files
            .get(&key)
            .with_context(|| format!("resource {name} not in {}", self.manifest.display()))?;
        Ok(ResolvedFile::object(
            name,
            &entry.object,
            entry.bytes,
            &entry.sha256,
        ))
    }

    pub(crate) fn list(&self) -> Vec<ChainEntry> {
        self.files
            .iter()
            .map(|(name, entry)| ChainEntry {
                name: name.replace('/', "\\"),
                size: entry.bytes,
            })
            .collect()
    }

    pub(crate) fn enumerate(&self, prefix: &str) -> Vec<String> {
        // The MPQ enumerator compares separators literally. Emit its native backslash spelling.
        let prefix = prefix.to_ascii_lowercase();
        self.files
            .keys()
            .map(|name| name.replace('/', "\\"))
            .filter(|name| name.starts_with(&prefix) && !name.ends_with(".md5"))
            .collect()
    }
}

fn digest(text: &str) -> Result<String> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("expected 64 hexadecimal SHA-256 characters");
    }
    Ok(text.to_ascii_lowercase())
}

fn game_path(text: &str) -> Result<String> {
    let path = text.replace('\\', "/");
    if path.is_empty()
        || path.bytes().any(|b| matches!(b, b'\0' | b':'))
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        bail!("expected a relative game path without empty, dot or parent components");
    }
    Ok(path.to_ascii_lowercase())
}
