//! Keldurn deviation: a voice channel for an addon's spoken lines (`KeldurnNarrator`), beside
//! 1.12's sound verbs, which it leaves as they are. 1.12 gives Lua `PlaySoundFile` alone for a
//! file: it answers no handle, cannot stop or seek its sound, and reports no position, so an addon
//! can neither cut a line short nor time subtitles to it. Four globals, none of them 1.12's:
//!
//! - `KeldurnPlayVoice(path)`: starts `path` as a 2D decode-stream, looked up as `PlaySoundFile`
//!   looks a file up (the AddOns folder, then the patch chain), and answers its handle, a number,
//!   or nil when the path names no file. Raises a usage error for a non-string path.
//! - `KeldurnStopVoice(handle [, fadeMs])`: stops the line, fading over `fadeMs` (default a
//!   de-click). An unknown or finished handle, or a nil one, is a no-op.
//! - `KeldurnVoiceState(handle)`: `1, positionSec, durationSec` while the line plays (the
//!   duration nil when the file does not say), a lone nil once it is finished, stopped or unknown.
//!   A line queued this frame reads `1, 0, nil` until the app opens it.
//! - `KeldurnSetVoiceVolume(v)`: the channel's gain, 0 to 1, applied to the lines playing now as
//!   well; the master volume and the sound toggle multiply in, no category slider does.
//!
//! Each call queues a [`VoiceRequest`] for the app to drain, as the sound verbs do, and the state
//! is read through the lent host ([`VoiceStateQuery`]). Handles come from one counter for the
//! whole process, never from the VM, so a `/reload`'s fresh VM never answers a handle a line from
//! before it still holds: such a line plays on, and an addon that kept its handle (a saved
//! variable) still reads and stops it.

use std::sync::atomic::{AtomicU32, Ordering};

use mlua::{IntoLuaMulti, Lua, MultiValue, Value};

use super::live::{ask, LiveQuery};
use super::Model;

/// One queued voice-channel call, for the app's voice player.
#[derive(Clone, Debug, PartialEq)]
pub enum VoiceRequest {
    /// `KeldurnPlayVoice(path)` that answered `handle`.
    Play { handle: u32, path: String },
    /// `KeldurnStopVoice(handle, fadeMs)`.
    Stop { handle: u32, fade_ms: u32 },
    /// `KeldurnSetVoiceVolume(v)`, clamped to `0..=1`.
    Volume(f32),
}

/// Whether `KeldurnPlayVoice`'s path names a file: in the AddOns folder or the patch chain, as
/// `PlaySoundFile` resolves it. Asked at the call, so a missing file answers nil there.
pub struct VoiceFileQuery(pub String);

impl LiveQuery for VoiceFileQuery {
    type Answer = bool;
}

/// A started line's state as of the call; the host answers `None` once it is finished, stopped
/// or unknown.
pub struct VoiceStateQuery(pub u32);

/// A line that is playing (or opening): where its playback is and how long it runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceState {
    /// Seconds played, advancing with the device's playback.
    pub position: f64,
    /// The file's length in seconds, `None` until known.
    pub duration: Option<f64>,
}

impl LiveQuery for VoiceStateQuery {
    type Answer = VoiceState;
}

/// The longest fade `KeldurnStopVoice` takes; a longer one is clamped.
pub const MAX_FADE_MS: u32 = 10_000;

/// The process's next voice handle. Never reset, so no two VMs of one session share a handle.
static NEXT_HANDLE: AtomicU32 = AtomicU32::new(1);

impl super::UiScript {
    /// Drain the queued voice calls in call order: a play and a stop of one line in one frame are
    /// silence.
    pub fn take_voice_requests(&mut self) -> Vec<VoiceRequest> {
        std::mem::take(&mut self.model_mut().voice_queue)
    }
}

/// A handle argument: a positive whole number, else `None`, which every verb takes as no line.
fn handle_arg(lua: &Lua, v: Value) -> Option<u32> {
    let n = super::binding_abi::is_number(lua, v)?;
    (n >= 1.0 && n <= f64::from(u32::MAX) && n.fract() == 0.0).then_some(n as u32)
}

/// Whether the VM's own queue still holds `handle`'s play, not yet drained, and no stop after it.
fn queued(model: &Model, handle: u32) -> Option<bool> {
    model.voice_queue.iter().rev().find_map(|r| match r {
        VoiceRequest::Play { handle: h, .. } if *h == handle => Some(true),
        VoiceRequest::Stop { handle: h, .. } if *h == handle => Some(false),
        _ => None,
    })
}

/// Register the voice-channel globals.
pub(super) fn install(lua: &Lua) -> mlua::Result<()> {
    let g = lua.globals();
    g.set(
        "KeldurnPlayVoice",
        lua.create_function(|lua, args: MultiValue| {
            let path = super::binding_abi::string_arg(
                lua,
                args.front().cloned().unwrap_or(Value::Nil),
                "Usage: KeldurnPlayVoice(\"file\")",
            )?;
            // No host to ask (a harness) finds no file either.
            if ask(lua, &VoiceFileQuery(path.clone())) != Some(true) {
                return Ok(Value::Nil);
            }
            let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
            lua.app_data_mut::<Model>()
                .expect("model app_data")
                .voice_queue
                .push(VoiceRequest::Play { handle, path });
            Ok(Value::Number(f64::from(handle)))
        })?,
    )?;
    g.set(
        "KeldurnStopVoice",
        lua.create_function(|lua, (handle, fade): (Value, Value)| {
            let Some(handle) = handle_arg(lua, handle) else {
                return Ok(());
            };
            let fade_ms = super::binding_abi::is_number(lua, fade)
                .filter(|ms| ms.is_finite())
                .map_or(0, |ms| ms.clamp(0.0, f64::from(MAX_FADE_MS)) as u32);
            lua.app_data_mut::<Model>()
                .expect("model app_data")
                .voice_queue
                .push(VoiceRequest::Stop { handle, fade_ms });
            Ok(())
        })?,
    )?;
    g.set(
        "KeldurnVoiceState",
        lua.create_function(|lua, handle: Value| {
            let Some(handle) = handle_arg(lua, handle) else {
                return Value::Nil.into_lua_multi(lua);
            };
            let pending = queued(
                &lua.app_data_ref::<Model>().expect("model app_data"),
                handle,
            );
            let state = match pending {
                Some(true) => Some(VoiceState {
                    position: 0.0,
                    duration: None,
                }),
                Some(false) => None,
                None => ask(lua, &VoiceStateQuery(handle)),
            };
            match state {
                Some(s) => (1, s.position, s.duration).into_lua_multi(lua),
                None => Value::Nil.into_lua_multi(lua),
            }
        })?,
    )?;
    g.set(
        "KeldurnSetVoiceVolume",
        lua.create_function(|lua, v: Value| {
            let v = super::binding_abi::float_arg(lua, v, "Usage: KeldurnSetVoiceVolume(volume)")?;
            if !v.is_finite() {
                return Err(mlua::Error::RuntimeError(
                    "Usage: KeldurnSetVoiceVolume(volume)".into(),
                ));
            }
            lua.app_data_mut::<Model>()
                .expect("model app_data")
                .voice_queue
                .push(VoiceRequest::Volume(v.clamp(0.0, 1.0) as f32));
            Ok(())
        })?,
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{VoiceFileQuery, VoiceRequest, VoiceState, VoiceStateQuery};
    use crate::script::live::LiveAsk;
    use crate::script::{CallHost, CallTail, ScriptCall, UiScript};

    /// Answers the voice questions off a file list and a table of playing lines.
    #[derive(Default)]
    struct Host {
        files: Vec<&'static str>,
        playing: HashMap<u32, VoiceState>,
    }

    impl CallHost for Host {
        fn apply(&mut self, _: &mut UiScript, _: ScriptCall) -> Option<CallTail> {
            None
        }

        fn read_live(&mut self, ask: &mut LiveAsk<'_>) -> bool {
            ask.answer(|q: &VoiceFileQuery| Some(self.files.contains(&q.0.as_str())))
                || ask.answer(|q: &VoiceStateQuery| self.playing.get(&q.0).copied())
        }
    }

    fn host() -> Host {
        Host {
            files: vec!["Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg"],
            ..Host::default()
        }
    }

    /// A file that resolves answers a fresh number per play and queues it; a missing one, or no
    /// host to ask, answers nil and queues nothing; a non-string path raises the usage.
    #[test]
    fn play_answers_a_handle_for_a_file_and_nil_for_none() {
        let mut s = UiScript::new().unwrap();
        let mut host = host();
        let (a, b, miss): (Option<f64>, Option<f64>, Option<f64>) = s.hosted(&mut host, |s| {
            s.eval(
                r#"return KeldurnPlayVoice("Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg"),
                          KeldurnPlayVoice("Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg"),
                          KeldurnPlayVoice("Interface\\AddOns\\V\\Sounds\\q\\404.ogg")"#,
            )
            .unwrap()
        });
        let (a, b) = (a.expect("a handle") as u32, b.expect("a handle") as u32);
        assert!(a >= 1 && b > a, "{a} then {b}");
        assert_eq!(miss, None);
        let path = "Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg".to_string();
        assert_eq!(
            s.take_voice_requests(),
            vec![
                VoiceRequest::Play {
                    handle: a,
                    path: path.clone()
                },
                VoiceRequest::Play { handle: b, path },
            ]
        );
        assert_eq!(
            s.eval::<Option<f64>>(
                r#"return KeldurnPlayVoice("Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg")"#
            )
            .unwrap(),
            None,
            "no host lent"
        );
        for call in [
            "KeldurnPlayVoice()",
            "KeldurnPlayVoice(nil)",
            "KeldurnPlayVoice({})",
        ] {
            let e = s.run(call).expect_err(call).to_string();
            assert!(
                e.contains("Usage: KeldurnPlayVoice(\"file\")"),
                "{call}: {e}"
            );
        }
        assert!(s.take_voice_requests().is_empty());
    }

    /// A handle is never reused by a second VM, as after a `/reload`: the counter is the
    /// process's.
    #[test]
    fn a_fresh_vm_never_repeats_a_handle() {
        let play = |s: &mut UiScript| -> u32 {
            let mut host = host();
            s.hosted(&mut host, |s| {
                s.eval::<f64>(
                    r#"return KeldurnPlayVoice("Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg")"#,
                )
                .unwrap() as u32
            })
        };
        let first = play(&mut UiScript::new().unwrap());
        let second = play(&mut UiScript::new().unwrap());
        assert!(second > first, "{first} then {second}");
    }

    /// The state reads `1, position, duration` off the host while a line plays, `1, 0, nil` for a
    /// play still in the VM's queue, and a lone nil for a stopped, finished or unknown handle.
    #[test]
    fn state_reads_the_host_and_the_queue() {
        let mut s = UiScript::new().unwrap();
        let mut host = host();
        host.playing.insert(
            7,
            VoiceState {
                position: 2.5,
                duration: Some(31.0),
            },
        );
        host.playing.insert(
            8,
            VoiceState {
                position: 1.0,
                duration: None,
            },
        );
        let read = |s: &mut UiScript, host: &mut Host, code: &str| -> String {
            s.hosted(host, |s| s.eval::<String>(code).unwrap())
        };
        let show = r#"local p, pos, dur = KeldurnVoiceState(H)
                      return tostring(p) .. " " .. tostring(pos) .. " " .. tostring(dur)"#;
        let at = |h: &str| show.replace('H', h);
        assert_eq!(read(&mut s, &mut host, &at("7")), "1 2.5 31");
        assert_eq!(read(&mut s, &mut host, &at("8")), "1 1 nil");
        assert_eq!(read(&mut s, &mut host, &at("9")), "nil nil nil");
        assert_eq!(read(&mut s, &mut host, &at("nil")), "nil nil nil");
        assert_eq!(read(&mut s, &mut host, &at("\"x\"")), "nil nil nil");
        // A finished line answers one value, as an unknown one does.
        assert_eq!(
            s.hosted(&mut host, |s| (
                s.arity("KeldurnVoiceState(9)").unwrap(),
                s.arity("KeldurnVoiceState(7)").unwrap()
            )),
            (1, 3)
        );

        // A play the app has not drained reads as just started; a stop after it, as stopped,
        // even for a line the host still plays.
        let h = read(
            &mut s,
            &mut host,
            r#"return tostring(KeldurnPlayVoice("Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg"))"#,
        );
        assert_eq!(read(&mut s, &mut host, &at(&h)), "1 0 nil");
        s.run(&format!("KeldurnStopVoice({h})")).unwrap();
        assert_eq!(read(&mut s, &mut host, &at(&h)), "nil nil nil");
        s.run("KeldurnStopVoice(7, 250)").unwrap();
        assert_eq!(read(&mut s, &mut host, &at("7")), "nil nil nil");
        let h: u32 = h.parse().unwrap();
        assert_eq!(
            s.take_voice_requests()[1..],
            [
                VoiceRequest::Stop {
                    handle: h,
                    fade_ms: 0
                },
                VoiceRequest::Stop {
                    handle: 7,
                    fade_ms: 250
                },
            ]
        );
        // Drained, the host answers again.
        assert_eq!(read(&mut s, &mut host, &at("7")), "1 2.5 31");
    }

    /// A stop takes an optional fade, clamped to the channel's ceiling, and ignores a handle that
    /// is not a positive whole number; the volume is clamped to `0..=1` and raises its usage for
    /// a non-number.
    #[test]
    fn stop_and_volume_queue_in_call_order() {
        let mut s = UiScript::new().unwrap();
        s.run("KeldurnStopVoice(3)").unwrap();
        s.run("KeldurnStopVoice(3, 99999)").unwrap();
        s.run("KeldurnStopVoice(3, -5)").unwrap();
        s.run("KeldurnStopVoice(nil)").unwrap();
        s.run("KeldurnStopVoice(0)").unwrap();
        s.run("KeldurnStopVoice(1.5)").unwrap();
        s.run("KeldurnStopVoice()").unwrap();
        s.run("KeldurnSetVoiceVolume(0.25)").unwrap();
        s.run("KeldurnSetVoiceVolume(2)").unwrap();
        s.run("KeldurnSetVoiceVolume(\"-1\")").unwrap();
        for call in [
            "KeldurnSetVoiceVolume()",
            "KeldurnSetVoiceVolume(nil)",
            "KeldurnSetVoiceVolume(\"loud\")",
        ] {
            let e = s.run(call).expect_err(call).to_string();
            assert!(
                e.contains("Usage: KeldurnSetVoiceVolume(volume)"),
                "{call}: {e}"
            );
        }
        assert_eq!(
            s.take_voice_requests(),
            vec![
                VoiceRequest::Stop {
                    handle: 3,
                    fade_ms: 0
                },
                VoiceRequest::Stop {
                    handle: 3,
                    fade_ms: super::MAX_FADE_MS
                },
                VoiceRequest::Stop {
                    handle: 3,
                    fade_ms: 0
                },
                VoiceRequest::Volume(0.25),
                VoiceRequest::Volume(1.0),
                VoiceRequest::Volume(0.0),
            ]
        );
        // Each answers nothing.
        assert_eq!(s.arity("KeldurnStopVoice(1)").unwrap(), 0);
        assert_eq!(s.arity("KeldurnSetVoiceVolume(1)").unwrap(), 0);
    }
}
