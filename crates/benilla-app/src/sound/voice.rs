//! Keldurn deviation: the voice channel's app half ([`benilla_ui::script::keldurn_voice`]), an
//! addon's spoken lines played as 2D decode-streams, beside 1.12's sound verbs. `PlaySoundFile`
//! (`0x458780`) keeps its own path, a whole-file decode on the SFX bus under the bus caps; a voice
//! line takes none of that:
//!
//! - **Lookup.** `PlaySoundFile`'s: the AddOns folder, then the patch chain, by the loose flag
//!   ([`LooseOpen::Index`]), so `Interface\AddOns\<pack>\Sounds\…` reads the addon's own file.
//! - **Streaming.** The file opens on the IO pool, its header read there, and decodes on kira's
//!   decode thread as it plays, read off the disk a block at a time: the frame that starts a line
//!   reads and decodes nothing, and nothing is cached, so a finished line leaves no memory behind.
//! - **Bus.** The main track, as the music streams: under the master volume and the sound toggle
//!   (`MasterSoundEffects`, both on the main chain's master gain, `apply_master_volume`), and
//!   under no category slider, so neither the SFX nor the music slider moves a voice; the
//!   channel's own gain is `KeldurnSetVoiceVolume`'s, kept for the session and applied to the
//!   lines playing as well. A line counts against the software-channel budget as a music stream
//!   does, but no kit cap or bus cap refuses it.
//! - **Loading screens.** Not held by [`super::SoundConfig::world_hold`]: a line starts under the
//!   loading cover and plays on through it. Leaving the world stops every line.
//! - **Pause.** `KeldurnPauseVoice` holds a line on the device where it is, its handle and its
//!   position kept, and `KeldurnResumeVoice` goes on from there; a pause that comes while the line
//!   still opens holds it from its first frame.
//! - **`/reload`.** The channel is the app's, not the VM's, so a line plays on through a reload,
//!   and its handle, which the process-wide counter never hands out again, still reads and stops
//!   it from the new VM.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::Context;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::futures_lite::future;
use bevy::tasks::{block_on, IoTaskPool, Task};
use kira::sound::streaming::StreamingSoundData;
use kira::sound::{FromFileError, PlaybackState};

use benilla_assets::{LockRecover, LooseFile, LooseFiles, LooseOpen, WorldAssets};
use benilla_formats::Chain;
use benilla_ui::script::keldurn_voice::{
    VoiceFileQuery, VoiceRequest, VoiceState, VoiceStateQuery,
};

use super::mixer::{self, StreamingSoundHandle};
use super::SoundOutput;

/// A stream as the IO pool opens it.
type Opened = anyhow::Result<StreamingSoundData<FromFileError>>;

/// The voice lines by handle, the channel's gain and where a line's file is looked up.
/// Non-Send: it holds kira's handles, as the zone's streams are held.
pub(crate) struct VoiceChannel {
    /// `KeldurnSetVoiceVolume`'s gain, linear `[0,1]`, for the session.
    volume: f32,
    lines: HashMap<u32, Line>,
    /// The AddOns folder and the install's loose files, and the chain, copied from the assets as
    /// they stand each frame; `None` with no assets.
    source: Option<VoiceSource>,
}

impl Default for VoiceChannel {
    fn default() -> Self {
        Self {
            volume: 1.0,
            lines: HashMap::new(),
            source: None,
        }
    }
}

/// Where a voice file is looked up: `PlaySoundFile`'s loose files, then the chain.
#[derive(Clone)]
struct VoiceSource {
    loose: LooseFiles,
    /// The patch chain; `None` in a test with no install.
    chain: Option<Arc<Mutex<Chain>>>,
}

impl VoiceSource {
    /// Whether `path` names a file here, the loose files answering first; no read.
    fn has(&self, path: &str) -> bool {
        self.loose.find(path, LooseOpen::Index).is_some()
            || self
                .chain
                .as_ref()
                .is_some_and(|chain| chain.lock_recover().contains(path))
    }

    /// Open `path` as a decode-stream, read as it plays. A loose file that answers and then will
    /// not open is a miss, with no turn to the chain, as [`benilla_assets::read_loose_or_chain`].
    fn open(&self, path: &str) -> Opened {
        match self.loose.find(path, LooseOpen::Index) {
            Some(LooseFile::Plain(file_path)) => {
                let file = std::fs::File::open(&file_path)
                    .with_context(|| format!("opening {}", file_path.display()))?;
                let len = file.metadata()?.len();
                mixer::stream_from_source(file, len)
            }
            // A member of a loose `.MPQ`: read whole, as the archive inflates it.
            Some(member) => mixer::stream_from_bytes(
                member
                    .read()
                    .with_context(|| format!("reading {}", member.path().display()))?,
            ),
            None => {
                let chain = self.chain.as_ref().context("no patch chain")?;
                let source = chain.lock_recover().file_for(path)?;
                let file = source
                    .open()
                    .with_context(|| format!("opening {path} in {}", source.path().display()))?;
                let len = file.size();
                mixer::stream_from_source(file, len)
            }
        }
    }
}

/// One line, from its open to its end.
enum Line {
    /// Opening on the IO pool; dropping the task abandons the open. `paused`: held from the
    /// start, a pause having come before the open landed.
    Opening {
        path: String,
        task: Task<Opened>,
        paused: bool,
    },
    /// Started on the device; the handle boxed, as it is most of the line's size.
    Playing {
        path: String,
        handle: Box<StreamingSoundHandle<FromFileError>>,
        duration: Option<f64>,
    },
}

impl VoiceChannel {
    /// `KeldurnVoiceState`'s answer: an opening line has played nothing yet, a playing one reads
    /// its handle; a finished, stopped or unknown one is `None`.
    fn state(&self, id: u32) -> Option<VoiceState> {
        match self.lines.get(&id)? {
            Line::Opening { paused, .. } => Some(VoiceState {
                position: 0.0,
                duration: None,
                paused: *paused,
            }),
            Line::Playing {
                handle, duration, ..
            } => (handle.state() != PlaybackState::Stopped).then(|| VoiceState {
                position: handle.position(),
                duration: *duration,
                paused: matches!(
                    handle.state(),
                    PlaybackState::Pausing | PlaybackState::Paused
                ),
            }),
        }
    }

    /// Open line `id` with `open` on the IO pool; it starts the frame it lands ([`Self::land`]).
    fn begin(&mut self, id: u32, path: String, open: impl FnOnce() -> Opened + Send + 'static) {
        let task = IoTaskPool::get().spawn(async move { open() });
        let opening = Line::Opening {
            path,
            task,
            paused: false,
        };
        if let Some(old) = self.lines.insert(id, opening) {
            // A handle is never handed out twice; should one be, the older line goes.
            stop_line(old, 0);
        }
    }

    /// `KeldurnStopVoice`: the line goes now and fades out on the device over `fade_ms`, a
    /// de-click at 0; an open in flight is abandoned. An unknown handle is a no-op.
    fn stop(&mut self, id: u32, fade_ms: u32) {
        if let Some(line) = self.lines.remove(&id) {
            stop_line(line, fade_ms);
        }
    }

    /// `KeldurnPauseVoice` (`paused`) and `KeldurnResumeVoice`: hold the line where it is, or go
    /// on from there, over `fade_ms` (a de-click at 0); a line still opening starts held or not.
    /// An unknown handle is a no-op.
    fn set_paused(&mut self, id: u32, paused: bool, fade_ms: u32) {
        match self.lines.get_mut(&id) {
            Some(Line::Opening { paused: held, .. }) => *held = paused,
            Some(Line::Playing { handle, .. }) => {
                if paused {
                    handle.pause(tween(fade_ms));
                } else {
                    handle.resume(tween(fade_ms));
                }
            }
            None => {}
        }
    }

    /// Stop every line, as the world goes.
    fn stop_all(&mut self, fade_ms: u32) {
        for (_, line) in self.lines.drain() {
            stop_line(line, fade_ms);
        }
    }

    /// `KeldurnSetVoiceVolume`: the gain for the lines to come and those playing.
    fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        for line in self.lines.values_mut() {
            if let Line::Playing { handle, .. } = line {
                handle.set_volume(mixer::amp_to_db(self.volume), mixer::glide());
            }
        }
    }

    /// Start each line whose open has landed at the channel's gain, `play` starting it on the
    /// device; a line that failed to open or to start goes, with its reason in the log.
    fn land(
        &mut self,
        mut play: impl FnMut(
            StreamingSoundData<FromFileError>,
        ) -> anyhow::Result<StreamingSoundHandle<FromFileError>>,
    ) {
        let opening: Vec<u32> = self
            .lines
            .iter()
            .filter(|(_, line)| matches!(line, Line::Opening { .. }))
            .map(|(&id, _)| id)
            .collect();
        for id in opening {
            let Some(Line::Opening {
                path,
                mut task,
                paused,
            }) = self.lines.remove(&id)
            else {
                continue;
            };
            let Some(opened) = block_on(future::poll_once(&mut task)) else {
                self.lines.insert(id, Line::Opening { path, task, paused });
                continue;
            };
            let started = opened.and_then(|data| {
                let secs = data.duration().as_secs_f64();
                let mut handle = play(data.volume(mixer::amp_to_db(self.volume)))?;
                if paused {
                    // Held before it was heard: no fade, so not a sample of it plays.
                    handle.pause(mixer::fade(0));
                }
                Ok((handle, (secs > 0.0).then_some(secs)))
            });
            match started {
                Ok((handle, duration)) => {
                    info!("voice: {path} ({:.1} s)", duration.unwrap_or(0.0));
                    self.lines.insert(
                        id,
                        Line::Playing {
                            path,
                            handle: Box::new(handle),
                            duration,
                        },
                    );
                }
                Err(e) => warn!("voice: {path} — {e:#}"),
            }
        }
    }

    /// Drop the lines that played out; a decode error that ended one early is logged.
    fn reap(&mut self) {
        self.lines.retain(|_, line| match line {
            Line::Playing { path, handle, .. } if handle.state() == PlaybackState::Stopped => {
                // The vendored decoder ends a stream at its last packet with an error
                // (`third_party/kira/BENILLA.md`, patch 2), so an error here is not a fault.
                if let Some(e) = handle.pop_error() {
                    debug!("voice: {path} ended — {e}");
                }
                false
            }
            _ => true,
        });
    }

    /// The lines the device mixes now, for the software-channel budget.
    fn live(&self) -> usize {
        self.lines
            .values()
            .filter(|line| {
                matches!(line, Line::Playing { handle, .. } if handle.state() != PlaybackState::Stopped)
            })
            .count()
    }
}

/// A fade over `fade_ms`, a de-click at 0.
fn tween(fade_ms: u32) -> kira::Tween {
    if fade_ms == 0 {
        mixer::declick()
    } else {
        mixer::fade(u64::from(fade_ms))
    }
}

/// Release `line` to stop on the device, fading over `fade_ms` (a de-click at 0).
fn stop_line(line: Line, fade_ms: u32) {
    if let Line::Playing { mut handle, .. } = line {
        handle.stop(tween(fade_ms));
    }
}

/// The voice calls the VM queued this frame, in call order, then the landings, the ends and the
/// channel count. Unconditional and never held by the loading cover: the lines are the addon's,
/// not the world soundscape's.
fn voice_channel(
    mut vm: crate::script_calls::VmWith<(
        NonSendMut<'static, VoiceChannel>,
        Option<Res<'static, WorldAssets>>,
    )>,
    mut out: NonSendMut<SoundOutput>,
) {
    vm.turn(|script, (mut voices, assets)| {
        // The lookup follows the assets: the AddOns folder can be installed after they open.
        match assets.as_deref() {
            Some(assets)
                if voices
                    .source
                    .as_ref()
                    .is_none_or(|s| s.loose.addons != assets.loose().addons) =>
            {
                voices.source = Some(VoiceSource {
                    loose: assets.loose().clone(),
                    chain: Some(assets.chain.clone()),
                });
            }
            Some(_) => {}
            None => voices.source = None,
        }
        let requests = script.map(|s| s.take_voice_requests()).unwrap_or_default();
        for request in requests {
            match request {
                VoiceRequest::Play { handle, path } => {
                    let Some(source) = voices.source.clone().filter(|_| out.mixer.is_some()) else {
                        debug!("voice: {path} dropped — no audio device or no assets");
                        continue;
                    };
                    let open_path = path.clone();
                    voices.begin(handle, path, move || source.open(&open_path));
                }
                VoiceRequest::Stop { handle, fade_ms } => voices.stop(handle, fade_ms),
                VoiceRequest::Pause { handle, fade_ms } => voices.set_paused(handle, true, fade_ms),
                VoiceRequest::Resume { handle, fade_ms } => {
                    voices.set_paused(handle, false, fade_ms)
                }
                VoiceRequest::Volume(volume) => voices.set_volume(volume),
            }
        }
        voices.land(|data| {
            out.mixer
                .as_mut()
                .context("the audio device closed")?
                .play_stream(data)
        });
        voices.reap();
        out.voice_streams = voices.live();
    })
}

/// `OnExit(InWorld)`: the lines go with the world, on the world teardown's 250 ms declick.
fn leave_world(mut voices: NonSendMut<VoiceChannel>) {
    voices.stop_all(250);
}

/// What `KeldurnPlayVoice` and `KeldurnVoiceState` read as they run.
#[derive(SystemParam)]
pub(crate) struct VoiceLive<'w> {
    channel: Option<NonSend<'w, VoiceChannel>>,
}

impl crate::script_calls::live::LiveFamily for VoiceLive<'_> {
    fn answer(&mut self, ask: &mut benilla_ui::script::live::LiveAsk<'_>) -> bool {
        let channel = self.channel.as_deref();
        ask.answer(|q: &VoiceFileQuery| {
            let found = channel
                .and_then(|c| c.source.as_ref())
                .is_some_and(|s| s.has(&q.0));
            if !found {
                info!(
                    "voice: {} — not in the AddOns folder or the patch chain",
                    q.0
                );
            }
            Some(found)
        }) || ask.answer(|q: &VoiceStateQuery| channel?.state(q.0))
    }
}

pub(super) fn plugin(app: &mut App) {
    app.insert_non_send_resource(VoiceChannel::default())
        .add_systems(
            Update,
            voice_channel
                .in_set(crate::ui_script::UiDrain)
                // After the dev mute chord, as the Lua music slot.
                .after(super::toggle_mute),
        )
        .add_systems(
            OnExit(crate::client_state::ClientState::InWorld),
            leave_world,
        );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::mixer::tests::{mock_manager, plays_out, VORBIS_MONO, VORBIS_STEREO};

    /// A scratch AddOns folder holding `CatQuest_Voices\Sounds\q\2_t_f.ogg`, the stereo tone.
    fn addons() -> (tempfile_dir::Dir, VoiceSource) {
        let dir = tempfile_dir::Dir::new();
        let q = dir.0.join("CatQuest_Voices").join("Sounds").join("q");
        std::fs::create_dir_all(&q).unwrap();
        std::fs::write(q.join("2_t_f.ogg"), VORBIS_STEREO).unwrap();
        let source = VoiceSource {
            loose: LooseFiles {
                addons: Some(dir.0.clone()),
                install: None,
            },
            chain: None,
        };
        (dir, source)
    }

    /// A folder under the build's scratch space, removed when dropped.
    mod tempfile_dir {
        pub(super) struct Dir(pub(super) std::path::PathBuf);
        impl Dir {
            pub(super) fn new() -> Self {
                use std::sync::atomic::{AtomicU32, Ordering};
                static N: AtomicU32 = AtomicU32::new(0);
                let path = std::env::temp_dir().join(format!(
                    "benilla-voice-{}-{}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::Relaxed)
                ));
                std::fs::create_dir_all(&path).unwrap();
                Dir(path)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    const PATH: &str = "Interface\\AddOns\\CatQuest_Voices\\Sounds\\q\\2_t_f.ogg";

    /// Land every open in flight, waiting on the IO pool for at most 5 s.
    fn land_all(
        voices: &mut VoiceChannel,
        manager: &mut kira::AudioManager<kira::backend::mock::MockBackend>,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while voices
            .lines
            .values()
            .any(|l| matches!(l, Line::Opening { .. }))
            && std::time::Instant::now() < deadline
        {
            voices.land(|data| manager.play(data).map_err(|e| anyhow::anyhow!("play: {e}")));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn pump(manager: &mut kira::AudioManager<kira::backend::mock::MockBackend>, blocks: usize) {
        let backend = manager.backend_mut();
        for _ in 0..blocks {
            backend.on_start_processing();
            backend.process();
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    }

    /// The lookup reads an addon's own file case-blind, as `PlaySoundFile` does, and finds no
    /// other.
    #[test]
    fn a_voice_file_is_found_in_the_addons_folder_alone() {
        IoTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let (_dir, source) = addons();
        assert!(source.has(PATH));
        assert!(source.has(&PATH.to_ascii_lowercase()));
        assert!(!source.has("Interface\\AddOns\\CatQuest_Voices\\Sounds\\q\\404.ogg"));
        assert!(!source.has("Interface/AddOns/CatQuest_Voices/Sounds/q/2_t_f.ogg"));
        let data = source.open(PATH).expect("opens");
        assert!((data.duration().as_secs_f64() - 1.0).abs() < 0.05);
        assert!(source.open("Interface\\AddOns\\x.ogg").is_err());
    }

    /// A line reads as just started while it opens, then advances with the device's playback
    /// and knows its length, and once it plays out it reads as nothing and leaves the channel.
    #[test]
    fn a_line_opens_off_thread_plays_and_is_reaped() {
        IoTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let (_dir, source) = addons();
        let mut voices = VoiceChannel::default();
        let mut manager = mock_manager();
        let s = source.clone();
        voices.begin(41, PATH.into(), move || s.open(PATH));
        assert_eq!(
            voices.state(41),
            Some(VoiceState {
                position: 0.0,
                duration: None,
                paused: false
            }),
            "opening"
        );
        land_all(&mut voices, &mut manager);
        let st = voices.state(41).expect("playing");
        assert!(
            st.duration.is_some_and(|d| (d - 1.0).abs() < 0.05),
            "{st:?}"
        );
        // Half a second of 128-frame blocks at 44.1 kHz.
        pump(&mut manager, 172);
        let st = voices.state(41).expect("still playing");
        assert!(st.position > 0.2 && st.position < 1.0, "{st:?}");
        assert_eq!(voices.live(), 1);
        let Some(Line::Playing { handle, .. }) = voices.lines.get(&41) else {
            panic!("not playing");
        };
        assert!(plays_out(&mut manager, handle), "the line ends");
        assert_eq!(voices.state(41), None, "a finished line reads as nothing");
        voices.reap();
        assert!(voices.lines.is_empty(), "reaped");
        assert_eq!(voices.live(), 0);
        assert_eq!(voices.state(99), None, "an unknown handle");
    }

    /// A pause holds a playing line where it is, its position standing still, and a resume goes on
    /// from there; a pause while the line still opens holds it from its first frame.
    #[test]
    fn a_pause_holds_the_position_and_a_resume_goes_on() {
        IoTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let (_dir, source) = addons();
        let mut voices = VoiceChannel::default();
        let mut manager = mock_manager();
        for id in [1, 2] {
            let s = source.clone();
            voices.begin(id, PATH.into(), move || s.open(PATH));
        }
        voices.set_paused(2, true, 0);
        assert!(
            voices.state(2).is_some_and(|s| s.paused),
            "held while opening"
        );
        land_all(&mut voices, &mut manager);
        pump(&mut manager, 60);
        let held = voices.state(2).expect("held, not gone");
        assert!(held.paused && held.position < 0.01, "{held:?}");

        voices.set_paused(1, true, 0);
        pump(&mut manager, 20);
        let a = voices.state(1).expect("held, not gone");
        assert!(a.paused && a.position > 0.05, "{a:?}");
        pump(&mut manager, 80);
        let b = voices.state(1).expect("still held");
        assert!((b.position - a.position).abs() < 1e-6, "{a:?} then {b:?}");
        voices.reap();
        assert_eq!(voices.lines.len(), 2, "a held line is not reaped");

        voices.set_paused(1, false, 0);
        pump(&mut manager, 60);
        let c = voices.state(1).expect("playing again");
        assert!(
            !c.paused && c.position > b.position + 0.05,
            "{b:?} then {c:?}"
        );
        voices.set_paused(77, true, 0);
        voices.stop_all(0);
        assert!(voices.lines.is_empty());
    }

    /// A stop takes the line at once, playing or still opening, and a stop of an unknown handle
    /// is a no-op; a failed open leaves nothing behind.
    #[test]
    fn a_stop_and_a_failed_open_leave_nothing() {
        IoTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let (_dir, source) = addons();
        let mut voices = VoiceChannel::default();
        let mut manager = mock_manager();
        for id in [1, 2] {
            let s = source.clone();
            voices.begin(id, PATH.into(), move || s.open(PATH));
        }
        voices.stop(2, 0);
        assert_eq!(voices.state(2), None, "stopped while opening");
        land_all(&mut voices, &mut manager);
        assert!(voices.state(1).is_some());
        voices.stop(1, 300);
        assert_eq!(voices.state(1), None, "stopped while playing");
        voices.stop(1, 0);
        voices.stop(77, 0);
        assert!(voices.lines.is_empty());

        let s = source.clone();
        voices.begin(3, "Interface\\AddOns\\x.ogg".into(), move || {
            s.open("Interface\\AddOns\\x.ogg")
        });
        voices.begin(4, "corrupt".into(), || {
            mixer::stream_from_bytes(b"OggS not really".to_vec())
        });
        land_all(&mut voices, &mut manager);
        assert!(voices.lines.is_empty(), "failed opens go");
        assert_eq!(voices.state(3), None);
    }

    /// The gain lands on a line that starts after it and on one already playing; several lines
    /// play side by side, mono and stereo.
    #[test]
    fn the_volume_reaches_new_and_playing_lines() {
        IoTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let (dir, source) = addons();
        std::fs::write(
            dir.0
                .join("CatQuest_Voices")
                .join("Sounds")
                .join("mono.ogg"),
            VORBIS_MONO,
        )
        .unwrap();
        let mono = "Interface\\AddOns\\CatQuest_Voices\\Sounds\\mono.ogg";
        let mut voices = VoiceChannel::default();
        voices.set_volume(3.0);
        assert_eq!(voices.volume, 1.0, "clamped");
        voices.set_volume(0.5);
        let mut manager = mock_manager();
        let s = source.clone();
        voices.begin(1, PATH.into(), move || s.open(PATH));
        let s = source.clone();
        voices.begin(2, mono.into(), move || s.open(mono));
        land_all(&mut voices, &mut manager);
        assert!(voices.state(1).is_some() && voices.state(2).is_some());
        voices.set_volume(0.0);
        assert_eq!(voices.volume, 0.0);
        pump(&mut manager, 20);
        assert_eq!(voices.live(), 2);
        voices.stop_all(0);
        assert!(voices.lines.is_empty());
    }
}
