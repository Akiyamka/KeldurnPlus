//! Explicit, read-only inventory and integrity checking of installed Keldurn data.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use anyhow::{bail, Context, Result};
use benilla_formats::Chain;
use sha2::{Digest, Sha256};

pub struct DataReport {
    pub files: usize,
    pub objects: usize,
    pub logical_bytes: u64,
    pub verified_objects: usize,
}

pub fn check_data(path: &Path, verify_hashes: bool) -> Result<DataReport> {
    let chain = Chain::open(path)?;
    let Some(manifest) = chain.manifest_path() else {
        return check_archives(&chain, verify_hashes);
    };
    if verify_hashes {
        let expected = manifest
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("manifest-"))
            .context("invalid manifest filename")?;
        let actual = digest(std::fs::File::open(manifest).context("opening resource manifest")?)?;
        if actual != expected {
            bail!("resource manifest SHA-256 mismatch: {}", manifest.display());
        }
    }
    let entries = chain.list()?;
    let mut objects = HashSet::new();
    let mut errors = Vec::new();
    let mut report = DataReport {
        files: entries.len(),
        objects: 0,
        logical_bytes: 0,
        verified_objects: 0,
    };
    for entry in entries {
        report.logical_bytes = report
            .logical_bytes
            .checked_add(entry.size)
            .context("resource inventory size overflow")?;
        let result = (|| -> Result<()> {
            let file = chain.file_for(&entry.name)?;
            let stream = file.open()?;
            let expected = file.sha256().context("manifest resource has no digest")?;
            if objects.insert(expected.to_owned()) && verify_hashes {
                if digest(stream)? != expected {
                    bail!("resource {} has a SHA-256 mismatch", entry.name);
                }
                report.verified_objects += 1;
            }
            Ok(())
        })();
        if let Err(error) = result {
            errors.push(format!("{}: {error:#}", entry.name));
        }
    }
    report.objects = objects.len();
    if !errors.is_empty() {
        bail!(
            "{} resource errors:\n{}{}",
            errors.len(),
            errors
                .iter()
                .take(20)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
            if errors.len() > 20 {
                "\n(additional errors omitted)"
            } else {
                ""
            }
        );
    }
    Ok(report)
}

/// An MPQ patch chain (the official vd-native client's Turtle WoW `Data`, since 2026-11-27): the
/// archives opened, their listed files counted and a few start-up files read. There is no manifest,
/// so no SHA-256 to verify against.
fn check_archives(chain: &Chain, verify_hashes: bool) -> Result<DataReport> {
    if verify_hashes {
        bail!("--verify-hashes needs a Keldurn resource manifest; MPQ archives have none");
    }
    let entries = chain.list()?;
    let mut report = DataReport {
        files: entries.len(),
        objects: 0,
        logical_bytes: 0,
        verified_objects: 0,
    };
    for entry in &entries {
        report.logical_bytes = report
            .logical_bytes
            .checked_add(entry.size)
            .context("resource inventory size overflow")?;
    }
    for name in [
        "DBFilesClient\\Map.dbc",
        "DBFilesClient\\WorldMapArea.dbc",
        "Interface\\GlueXML\\GlueXML.toc",
        "Interface\\FrameXML\\FrameXML.toc",
    ] {
        chain
            .read(name)
            .with_context(|| format!("reading {name} from the game archives"))?;
    }
    Ok(report)
}

fn digest(mut reader: impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    let mut bytes = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut bytes)
            .context("reading resource for SHA-256 verification")?;
        if n == 0 {
            break;
        }
        hash.update(&bytes[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "keldurn-check-{}-{}",
                std::process::id(),
                rand::random::<u64>()
            ));
            std::fs::create_dir_all(root.join("objects")).unwrap();
            let hash = digest(&b"fixture"[..]).unwrap();
            std::fs::write(root.join("objects").join(&hash), b"fixture").unwrap();
            let manifest = serde_json::to_vec(&serde_json::json!({"schema":1,"files":[{"name":"a.dat","bytes":7,"sha256":hash},{"name":"b.dat","bytes":7,"sha256":hash}]})).unwrap();
            let manifest_hash = digest(manifest.as_slice()).unwrap();
            std::fs::write(
                root.join(format!("manifest-{manifest_hash}.json")),
                manifest,
            )
            .unwrap();
            std::fs::write(root.join("keldurn-resources.active"), manifest_hash).unwrap();
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn verifies_unique_objects_once_and_detects_same_length_corruption() {
        let fixture = Fixture::new();
        let result = check_data(&fixture.0, true).unwrap();
        assert_eq!(
            (
                result.files,
                result.objects,
                result.verified_objects,
                result.logical_bytes
            ),
            (2, 1, 1, 14)
        );
        let object = std::fs::read_dir(fixture.0.join("objects"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::write(object, b"changed").unwrap();
        assert!(check_data(&fixture.0, false).is_ok());
        assert!(check_data(&fixture.0, true).is_err());
    }

    #[test]
    fn reports_missing_object_for_each_logical_resource() {
        let fixture = Fixture::new();
        let object = std::fs::read_dir(fixture.0.join("objects"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::remove_file(object).unwrap();
        let error = check_data(&fixture.0, false).err().unwrap().to_string();
        assert!(error.contains("2 resource errors"));
        assert!(error.contains("a.dat") && error.contains("b.dat"));
    }
}
