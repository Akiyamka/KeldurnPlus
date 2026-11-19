//! Decode installed audio through both Kira paths, without opening an audio device.
//! Run with WOW_DATA pointing to Keldurn Data; optional arguments select virtual audio files.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use anyhow::{anyhow, ensure, Context, Result};
use benilla_formats::{Chain, ResourceFile};
use kira::backend::mock::{MockBackend, MockBackendSettings};
use kira::sound::{
    static_sound::StaticSoundData,
    streaming::{StreamingSoundData, StreamingSoundHandle},
    FromFileError,
};
use kira::{AudioManager, AudioManagerSettings};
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
    let mut names: Vec<String> = std::env::args().skip(1).collect();
    if names.is_empty() {
        names.push("Sound\\Ambience\\ZoneAmbience\\ForestNormalDay.wav".into());
    }
    for name in names {
        probe(&chain, &name).with_context(|| format!("probing audio {name}"))?;
    }
    Ok(())
}

fn pump(
    manager: &mut AudioManager<MockBackend>,
    handle: &mut StreamingSoundHandle<FromFileError>,
    until: f64,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while handle.position() < until {
        manager.backend_mut().on_start_processing();
        manager.backend_mut().process();
        if let Some(error) = handle.pop_error() {
            return Err(error).context("background streaming decoder");
        }
        ensure!(
            Instant::now() < deadline,
            "background streaming made no progress"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

fn probe(chain: &Chain, name: &str) -> Result<()> {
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
    let duration = streamed.duration().as_secs_f64();
    let mut manager = AudioManager::<MockBackend>::new(AudioManagerSettings {
        backend_settings: MockBackendSettings {
            sample_rate: decoded.sample_rate,
        },
        internal_buffer_size: 512,
        ..Default::default()
    })
    .map_err(|()| anyhow!("initializing the device-free mock renderer"))?;
    let mut handle = manager
        .play(streamed)
        .context("starting the streaming decoder")?;
    pump(&mut manager, &mut handle, (duration / 4.0).min(1.0))?;
    if duration > 2.0 {
        let middle = duration / 2.0;
        handle.seek_to(middle);
        pump(&mut manager, &mut handle, middle + 0.25)?;
    }
    println!(
        "AUDIO: {name}: {} source bytes, {} decoded frames, streaming advanced to {:.3}s",
        resolved.size(),
        decoded.num_frames(),
        handle.position()
    );
    Ok(())
}
