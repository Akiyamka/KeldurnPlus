//! A resolved game file, independent of whether its bytes live in an MPQ or a local object.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use benilla_mpq::{Archive, ArchiveFile};

/// A cheap owned resolution. Resolve under the chain's lock, then perform I/O after releasing it.
#[derive(Clone)]
pub struct ResolvedFile {
    name: String,
    size: u64,
    source: Source,
}

#[derive(Clone)]
enum Source {
    Mpq(Archive),
    Object { path: PathBuf, sha256: String },
}

impl ResolvedFile {
    pub(crate) fn mpq(archive: Archive, name: &str) -> Result<Self> {
        let size = archive
            .file_size(name)
            .with_context(|| format!("file not in archive: {name}"))?;
        Ok(Self {
            name: name.into(),
            size: u64::from(size),
            source: Source::Mpq(archive),
        })
    }

    pub(crate) fn object(name: &str, path: &Path, size: u64, sha256: &str) -> Self {
        Self {
            name: name.into(),
            size,
            source: Source::Object {
                path: path.into(),
                sha256: sha256.into(),
            },
        }
    }

    /// The backing archive or object, for diagnostics.
    pub fn path(&self) -> &Path {
        match &self.source {
            Source::Mpq(archive) => archive.path(),
            Source::Object { path, .. } => path,
        }
    }

    /// The expected uncompressed length recorded by the archive or manifest.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The manifest digest, for explicit integrity checks; MPQ files have none here.
    pub fn sha256(&self) -> Option<&str> {
        match &self.source {
            Source::Object { sha256, .. } => Some(sha256),
            Source::Mpq(_) => None,
        }
    }

    /// Open an independent seekable stream without retaining a chain lock.
    pub fn open(&self) -> Result<ResourceFile> {
        let inner = match &self.source {
            Source::Mpq(archive) => {
                Reader::Mpq(archive.open_file(&self.name).with_context(|| {
                    format!("opening {} from {}", self.name, self.path().display())
                })?)
            }
            Source::Object { path, .. } => {
                let file = File::open(path).with_context(|| {
                    format!("opening resource {} from {}", self.name, path.display())
                })?;
                let metadata = file.metadata().with_context(|| {
                    format!(
                        "reading metadata for resource {} from {}",
                        self.name,
                        path.display()
                    )
                })?;
                if !metadata.is_file() || metadata.len() != self.size {
                    bail!(
                        "resource {} at {}: expected a file of {} bytes, found {} bytes{}",
                        self.name,
                        path.display(),
                        self.size,
                        metadata.len(),
                        if metadata.is_file() {
                            ""
                        } else {
                            " (not a regular file)"
                        }
                    );
                }
                Reader::Object(file)
            }
        };
        Ok(ResourceFile {
            inner,
            size: self.size,
        })
    }

    /// Read the whole file. Object size is checked both before and after reading it.
    pub fn read(&self) -> Result<Vec<u8>> {
        if let Source::Mpq(archive) = &self.source {
            return archive.read_file(&self.name).with_context(|| {
                format!("reading {} from {}", self.name, archive.path().display())
            });
        }
        let mut file = self.open()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).with_context(|| {
            format!(
                "reading resource {} from {}",
                self.name,
                self.path().display()
            )
        })?;
        if bytes.len() as u64 != self.size {
            bail!(
                "resource {} at {} changed while reading: expected {} bytes, read {}",
                self.name,
                self.path().display(),
                self.size,
                bytes.len()
            );
        }
        Ok(bytes)
    }
}

/// A game file read in place, suitable for streaming audio as well as format readers.
pub struct ResourceFile {
    inner: Reader,
    size: u64,
}

enum Reader {
    Mpq(ArchiveFile),
    Object(File),
}

impl ResourceFile {
    /// The uncompressed length recorded when this file was resolved.
    pub fn size(&self) -> u64 {
        self.size
    }
}

impl Read for ResourceFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.inner {
            Reader::Mpq(file) => file.read(buf),
            Reader::Object(file) => file.read(buf),
        }
    }
}

impl Seek for ResourceFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match &mut self.inner {
            Reader::Mpq(file) => file.seek(pos),
            Reader::Object(file) => file.seek(pos),
        }
    }
}
