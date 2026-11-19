//! Decode an installed ambience bed through both Kira paths, without opening an audio device.
//! Run explicitly with WOW_DATA pointing to the installed Keldurn Data directory.

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use anyhow::{ensure, Context, Result};
use benilla_formats::{Chain, ResourceFile};
use kira::sound::{static_sound::StaticSoundData, streaming::StreamingSoundData};
use symphonia::core::io::MediaSource;

struct Source(ResourceFile);

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for Source {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.0.size())
    }
}

fn main() -> Result<()> {
    let data =
        benilla_formats::wow_data().context("set WOW_DATA to installed Keldurn resources")?;
    let chain = Chain::open(&data)?;
    ensure!(
        chain.manifest_path().is_some(),
        "this probe requires the Keldurn backend"
    );
    let name = "Sound\\Ambience\\ZoneAmbience\\ForestNormalDay.wav";
    let resolved = chain.file_for(name)?;
    let mut file = resolved.open()?;
    let end = file.seek(SeekFrom::End(0))?;
    ensure!(end == resolved.size(), "seekable stream length mismatch");
    file.rewind()?;
    let streamed =
        StreamingSoundData::from_media_source(Source(file)).context("Kira streaming decoder")?;
    let decoded = StaticSoundData::from_cursor(Cursor::new(resolved.read()?))
        .context("Kira full audio decode")?;
    ensure!(decoded.num_frames() > 0, "decoded audio is empty");
    ensure!(
        streamed.num_frames() == decoded.num_frames(),
        "streaming/full frame counts differ"
    );
    println!(
        "AUDIO: {name}: {} source bytes, {} decoded frames, streaming frames agree",
        resolved.size(),
        decoded.num_frames()
    );
    Ok(())
}
