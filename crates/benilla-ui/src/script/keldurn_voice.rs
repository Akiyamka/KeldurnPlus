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
//! - `KeldurnPauseVoice(handle [, fadeMs])` and `KeldurnResumeVoice(handle [, fadeMs])`: hold the
//!   line where it is and go on from there; a paused line keeps its handle, its position and its
//!   place on the device. An unknown or finished handle is a no-op.
//! - `KeldurnVoiceState(handle)`: `1, positionSec, durationSec, paused` while the line plays or
//!   is paused (the duration nil when the file does not say, `paused` 1 or nil), a lone nil once
//!   it is finished, stopped or unknown. A line queued this frame reads `1, 0, nil` until the app
//!   opens it.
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
    /// `KeldurnPauseVoice(handle, fadeMs)`.
    Pause { handle: u32, fade_ms: u32 },
    /// `KeldurnResumeVoice(handle, fadeMs)`.
    Resume { handle: u32, fade_ms: u32 },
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
    /// Held by `KeldurnPauseVoice`, its position standing still.
    pub paused: bool,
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

/// What the VM's own queue, not yet drained, says of `handle`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pending {
    /// A stop is queued after everything else: the line is gone.
    Stopped,
    /// Its play is still queued: it reads as just started, held if a pause follows the play.
    Queued { paused: bool },
    /// Only a pause or a resume is queued: the host's state with that held bit.
    Held(bool),
}

/// The latest queued call on `handle`, read back to its play: `None` when the queue holds none.
fn pending(model: &Model, handle: u32) -> Option<Pending> {
    let mut held = None;
    for r in model.voice_queue.iter().rev() {
        match *r {
            VoiceRequest::Stop { handle: h, .. } if h == handle => return Some(Pending::Stopped),
            VoiceRequest::Play { handle: h, .. } if h == handle => {
                return Some(Pending::Queued {
                    paused: held.unwrap_or(false),
                })
            }
            VoiceRequest::Pause { handle: h, .. } if h == handle => {
                held.get_or_insert(true);
            }
            VoiceRequest::Resume { handle: h, .. } if h == handle => {
                held.get_or_insert(false);
            }
            _ => {}
        }
    }
    held.map(Pending::Held)
}

/// A fade argument in milliseconds, clamped to `0..=MAX_FADE_MS`; anything else is 0.
fn fade_arg(lua: &Lua, fade: Value) -> u32 {
    super::binding_abi::is_number(lua, fade)
        .filter(|ms| ms.is_finite())
        .map_or(0, |ms| ms.clamp(0.0, f64::from(MAX_FADE_MS)) as u32)
}

/// A verb that takes `(handle [, fadeMs])` and queues `make(handle, fadeMs)`; a bad handle is a
/// no-op.
fn handle_verb(lua: &Lua, make: fn(u32, u32) -> VoiceRequest) -> mlua::Result<mlua::Function> {
    lua.create_function(move |lua, (handle, fade): (Value, Value)| {
        let Some(handle) = handle_arg(lua, handle) else {
            return Ok(());
        };
        let fade_ms = fade_arg(lua, fade);
        lua.app_data_mut::<Model>()
            .expect("model app_data")
            .voice_queue
            .push(make(handle, fade_ms));
        Ok(())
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
        handle_verb(lua, |handle, fade_ms| VoiceRequest::Stop {
            handle,
            fade_ms,
        })?,
    )?;
    g.set(
        "KeldurnPauseVoice",
        handle_verb(lua, |handle, fade_ms| VoiceRequest::Pause {
            handle,
            fade_ms,
        })?,
    )?;
    g.set(
        "KeldurnResumeVoice",
        handle_verb(lua, |handle, fade_ms| VoiceRequest::Resume {
            handle,
            fade_ms,
        })?,
    )?;
    g.set(
        "KeldurnVoiceState",
        lua.create_function(|lua, handle: Value| {
            let Some(handle) = handle_arg(lua, handle) else {
                return Value::Nil.into_lua_multi(lua);
            };
            let pending = pending(
                &lua.app_data_ref::<Model>().expect("model app_data"),
                handle,
            );
            let state = match pending {
                Some(Pending::Stopped) => None,
                Some(Pending::Queued { paused }) => Some(VoiceState {
                    position: 0.0,
                    duration: None,
                    paused,
                }),
                Some(Pending::Held(paused)) => {
                    ask(lua, &VoiceStateQuery(handle)).map(|s| VoiceState { paused, ..s })
                }
                None => ask(lua, &VoiceStateQuery(handle)),
            };
            match state {
                Some(s) => (1, s.position, s.duration, s.paused.then_some(1)).into_lua_multi(lua),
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
                paused: false,
            },
        );
        host.playing.insert(
            8,
            VoiceState {
                position: 1.0,
                duration: None,
                paused: false,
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
            (1, 4)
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

    /// A pause and a resume queue as a stop does; the state's fourth value is the held bit, the
    /// host's, or the latest pause or resume still in the VM's queue, a play queued with them
    /// included.
    #[test]
    fn pause_and_resume_queue_and_read_back_as_held() {
        let mut s = UiScript::new().unwrap();
        let mut host = host();
        host.playing.insert(
            7,
            VoiceState {
                position: 4.0,
                duration: Some(10.0),
                paused: true,
            },
        );
        let read = |s: &mut UiScript, host: &mut Host, h: &str| -> String {
            s.hosted(host, |s| {
                s.eval::<String>(&format!(
                    "local p, pos, dur, held = KeldurnVoiceState({h})
                     return tostring(p) .. ' ' .. tostring(pos) .. ' ' .. tostring(held)"
                ))
                .unwrap()
            })
        };
        assert_eq!(
            read(&mut s, &mut host, "7"),
            "1 4 1",
            "the host's held line"
        );
        s.run("KeldurnResumeVoice(7)").unwrap();
        assert_eq!(read(&mut s, &mut host, "7"), "1 4 nil", "a queued resume");
        s.run("KeldurnPauseVoice(7, 200)").unwrap();
        assert_eq!(read(&mut s, &mut host, "7"), "1 4 1", "the later call wins");
        let h = s.hosted(&mut host, |s| {
            s.eval::<f64>(
                r#"return KeldurnPlayVoice("Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg")"#,
            )
            .unwrap() as u32
        });
        s.run(&format!("KeldurnPauseVoice({h})")).unwrap();
        assert_eq!(
            read(&mut s, &mut host, &h.to_string()),
            "1 0 1",
            "queued, then held"
        );
        s.run("KeldurnPauseVoice(nil); KeldurnResumeVoice(0); KeldurnPauseVoice(9, 99999)")
            .unwrap();
        assert_eq!(
            s.take_voice_requests(),
            vec![
                VoiceRequest::Resume {
                    handle: 7,
                    fade_ms: 0
                },
                VoiceRequest::Pause {
                    handle: 7,
                    fade_ms: 200
                },
                VoiceRequest::Play {
                    handle: h,
                    path: "Interface\\AddOns\\V\\Sounds\\q\\2_t_f.ogg".into()
                },
                VoiceRequest::Pause {
                    handle: h,
                    fade_ms: 0
                },
                VoiceRequest::Pause {
                    handle: 9,
                    fade_ms: super::MAX_FADE_MS
                },
            ]
        );
        assert_eq!(s.arity("KeldurnPauseVoice(1)").unwrap(), 0);
        assert_eq!(s.arity("KeldurnResumeVoice(1)").unwrap(), 0);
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

/// Keldurn deviation: the KeldurnNarrator addon (`crates/keldurn-plus/addons/KeldurnNarrator`)
/// run on the voice channel, its calls answered by Lua stand-ins: the quest panels queue the pack's
/// files by quest id, the window shows the cue being spoken, the queue moves on as a line ends, and
/// the commands and the quest log's button drive it, with no script error on the way.
#[cfg(test)]
mod narrator_addon_tests {
    use crate::script::{ScriptValue, UiScript};

    const FILES: [&str; 7] = [
        include_str!("../../../keldurn-plus/addons/KeldurnNarrator/Core.lua"),
        include_str!("../../../keldurn-plus/addons/KeldurnNarrator/Player.lua"),
        include_str!("../../../keldurn-plus/addons/KeldurnNarrator/BookMatch.lua"),
        include_str!("../../../keldurn-plus/addons/KeldurnNarrator/Quests.lua"),
        include_str!("../../../keldurn-plus/addons/KeldurnNarrator/Books.lua"),
        include_str!("../../../keldurn-plus/addons/KeldurnNarrator/Head.lua"),
        include_str!("../../../keldurn-plus/addons/KeldurnNarrator/QuestLog.lua"),
    ];

    /// The stock pieces the addon leans on, the channel's stand-ins and a two-quest pack.
    const STAGE: &str = r#"
        SlashCmdList = {}
        said = {}
        DEFAULT_CHAT_FRAME = { AddMessage = function(self, m) table.insert(said, m) end }
        played, stopped, at = {}, {}, {}
        KeldurnPlayVoice = function(p) table.insert(played, p); local h = table.getn(played); at[h] = 0; return h end
        KeldurnStopVoice = function(h) table.insert(stopped, h); at[h] = nil end
        held = {}
        KeldurnPauseVoice = function(h) held[h] = true end
        KeldurnResumeVoice = function(h) held[h] = nil end
        KeldurnVoiceState = function(h) if at[h] then return 1, at[h], 10, held[h] and 1 or nil end end
        KeldurnSetVoiceVolume = function(v) volume = v end
        quest = nil
        GetQuestID = function() return quest end
        UnitSex = function() return 3 end
        QuestLogFrame = CreateFrame("Frame", "QuestLogFrame", UIParent)
        QuestLogFrame:CreateTexture("QuestLogCountLeft")
        GetQuestLogSelection = function() return 1 end
        KeldurnGetQuestLogID = function(i) if i == 1 then return 7 end end
        UnitName = function(u) if u == "player" then return "Fusionfox" end end
        page, pageNo = nil, 1
        ItemTextGetText = function() return page end
        ItemTextGetItem = function() return "Star Tome" end
        ItemTextGetPage = function() return pageNo end
        -- The generated Data/BooksEN.lua's table: an English page's letters' hash -> the pack page.
        KeldurnNarratorData = { BookAliasEN = { ["b9d2450f"] = "0000beef", ["8649f636"] = { "dead0000", "0000cafe" } } }
        CatQuestVoicePack = { books = {
            ["0000beef"] = { d = 5, v = "narrator", c = { x = { { 0, "book" } } } },
            ["0000cafe"] = { d = 6, g = 1, v = "narrator", c = { m = { { 0, "his" } }, f = { { 0, "hers" } } } },
        }, quests = {
            [2] = { d = 10, v = "narrator", c = { x = { { 0, "first" }, { 5, "second" } } },
                    t = { d = 4, g = 1, v = "tauren-female", c = { m = { { 0, "he" } }, f = { { 0, "she" } } } } },
            [7] = { d = 3, v = "human-male", c = { x = { { 0, "seven" } } } },
        } }
    "#;

    const Q: &str = "Interface\\AddOns\\CatQuest_Voices\\Sounds\\q\\";

    fn addon() -> UiScript {
        let mut s = UiScript::new().unwrap();
        let fixture = crate::framexml::parse(
            r#"<Ui>
            <Font name="GameFontNormal" font="Fonts\FRIZQT__.TTF" virtual="true"><FontHeight><AbsValue val="12"/></FontHeight></Font>
            <Font name="GameFontNormalSmall" font="Fonts\FRIZQT__.TTF" virtual="true"><FontHeight><AbsValue val="10"/></FontHeight></Font>
            <Font name="GameFontHighlight" font="Fonts\FRIZQT__.TTF" virtual="true"><FontHeight><AbsValue val="12"/></FontHeight></Font>
            <Font name="GameFontHighlightSmall" font="Fonts\FRIZQT__.TTF" virtual="true"><FontHeight><AbsValue val="10"/></FontHeight></Font>
            <Button name="UIPanelButtonTemplate" virtual="true"><NormalFont inherits="GameFontHighlight"/></Button>
            <Button name="UIPanelCloseButton" virtual="true"/>
        </Ui>"#,
        )
        .unwrap();
        assert!(crate::loader::load(&s, &fixture, &|_| None)
            .errors
            .is_empty());
        s.run(STAGE).unwrap();
        for file in FILES {
            s.run(file).unwrap();
        }
        s.fire_event(
            "ADDON_LOADED",
            vec![ScriptValue::Str("KeldurnNarrator".into())],
        );
        s.fire_event("PLAYER_LOGIN", Vec::new());
        assert_eq!(s.take_errors(), Vec::<String>::new());
        s
    }

    fn played(s: &UiScript) -> Vec<String> {
        s.eval::<Vec<String>>("return played").unwrap()
    }

    fn quest_panel(s: &mut UiScript, event: &str, id: u32) {
        s.run(&format!("quest = {id}")).unwrap();
        s.fire_event(event, Vec::new());
    }

    fn subtitle(s: &UiScript) -> String {
        s.eval::<String>("return KeldurnNarratorHead.subtitle:GetText() or ''")
            .unwrap()
    }

    #[test]
    fn quests_queue_play_in_turn_and_show_their_cues() {
        let mut s = addon();
        quest_panel(&mut s, "QUEST_DETAIL", 2);
        assert_eq!(played(&s), vec![format!("{Q}2.ogg")]);
        assert!(s
            .eval::<bool>("return KeldurnNarratorHead:IsShown()")
            .unwrap());
        s.tick(0.2);
        assert_eq!(subtitle(&s), "first");
        s.run("at[1] = 6").unwrap();
        s.tick(0.2);
        assert_eq!(subtitle(&s), "second");

        // Another quest waits behind it, once however often its panel opens.
        quest_panel(&mut s, "QUEST_DETAIL", 7);
        quest_panel(&mut s, "QUEST_DETAIL", 7);
        assert_eq!(played(&s).len(), 1);
        assert_eq!(
            s.eval::<i64>("return KeldurnNarrator.QueueLength()")
                .unwrap(),
            1
        );
        // Next shows while a line waits; the window opens at its 0.8 default scale.
        s.tick(0.2);
        assert!(s
            .eval::<bool>("return KeldurnNarratorHead.next:IsShown()")
            .unwrap());
        let scale = s
            .eval::<f64>("return KeldurnNarratorHead:GetScale()")
            .unwrap();
        assert!((scale - 0.8).abs() < 1e-6, "{scale}");

        // Pause holds the line: the queue does not move on, the button offers to resume.
        s.run("KeldurnNarratorHead.pause:Click()").unwrap();
        assert!(s.eval::<bool>("return held[1] == true").unwrap());
        s.run("at[1] = nil; at[1] = 6").unwrap();
        s.tick(0.3);
        assert_eq!(played(&s).len(), 1);
        assert_eq!(
            s.eval::<String>("return KeldurnNarratorHead.pause:GetText()")
                .unwrap(),
            ">"
        );
        s.run("KeldurnNarratorHead.pause:Click()").unwrap();
        assert!(s.eval::<bool>("return held[1] == nil").unwrap());
        s.tick(0.2);
        // Four bars in the source draw two: "||" is game text's escape for one "|".
        assert_eq!(
            s.eval::<String>("return KeldurnNarratorHead.pause:GetText()")
                .unwrap(),
            "||||"
        );

        // The line ends: the next starts.
        s.run("at[1] = nil").unwrap();
        s.tick(0.3);
        assert_eq!(played(&s), vec![format!("{Q}2.ogg"), format!("{Q}7.ogg")]);
        s.tick(0.2);
        assert!(!s
            .eval::<bool>("return KeldurnNarratorHead.next:IsShown()")
            .unwrap());

        // A turn-in with sex variants takes the player's (UnitSex 3: female).
        quest_panel(&mut s, "QUEST_COMPLETE", 2);
        s.run("at[2] = nil").unwrap();
        s.tick(0.3);
        assert_eq!(played(&s)[2], format!("{Q}2_t_f.ogg"));
        s.tick(0.2);
        assert_eq!(subtitle(&s), "she");

        // A quest the pack lacks stays silent.
        quest_panel(&mut s, "QUEST_DETAIL", 99);
        assert_eq!(played(&s).len(), 3);
        assert_eq!(s.take_errors(), Vec::<String>::new());
    }

    /// A page is found by its English letters, the player's name dropped, and cuts in: it replaces
    /// the page before it, a quest it interrupts plays again after it, and closing the reader
    /// drops its pages. A page the table lacks stays silent.
    #[test]
    fn book_pages_cut_in_and_the_closed_reader_hands_back_to_the_quest() {
        let mut s = addon();
        quest_panel(&mut s, "QUEST_DETAIL", 2);
        let b = "Interface\\AddOns\\CatQuest_Books\\Sounds\\b\\";
        s.run("page = 'Below you will find, Fusionfox, the secret of the stars.'")
            .unwrap();
        s.fire_event("ITEM_TEXT_READY", Vec::new());
        assert_eq!(played(&s)[1], format!("{b}0000beef.ogg"));
        assert_eq!(s.eval::<Vec<i64>>("return stopped").unwrap(), vec![1]);
        assert_eq!(
            s.eval::<i64>("return KeldurnNarrator.QueueLength()")
                .unwrap(),
            1,
            "the quest waits to play again"
        );
        assert_eq!(
            s.eval::<String>("return KeldurnNarratorHead.title:GetText()")
                .unwrap(),
            "Star Tome"
        );
        s.tick(0.2);
        assert_eq!(subtitle(&s), "book");

        // The next page replaces it (the list's first key is not in the pack: the fallback plays).
        s.run("page = 'Page two of the same book, please.'; pageNo = 2")
            .unwrap();
        s.fire_event("ITEM_TEXT_READY", Vec::new());
        assert_eq!(played(&s)[2], format!("{b}0000cafe_f.ogg"));
        assert_eq!(
            s.eval::<i64>("return KeldurnNarrator.QueueLength()")
                .unwrap(),
            1
        );
        assert_eq!(
            s.eval::<String>("return KeldurnNarratorHead.title:GetText()")
                .unwrap(),
            "Star Tome, page 2"
        );

        // Closing the reader stops the page; the quest plays again.
        s.fire_event("ITEM_TEXT_CLOSED", Vec::new());
        assert_eq!(played(&s)[3], format!("{Q}2.ogg"));
        assert_eq!(
            s.eval::<i64>("return KeldurnNarrator.QueueLength()")
                .unwrap(),
            0
        );

        s.run("page = 'Nothing the pack knows of, at all.'")
            .unwrap();
        s.fire_event("ITEM_TEXT_READY", Vec::new());
        assert_eq!(played(&s).len(), 4);
        s.run("SlashCmdList.KELDURNNARRATOR('books')").unwrap();
        s.run("page = 'Below you will find, Fusionfox, the secret of the stars.'")
            .unwrap();
        s.fire_event("ITEM_TEXT_READY", Vec::new());
        assert_eq!(played(&s).len(), 4, "books off");
        assert_eq!(s.take_errors(), Vec::<String>::new());
    }

    /// CatQuest's text hash (Python `h = (h*31 + byte) % 2**32`) and its whole-word name drop.
    #[test]
    fn the_hash_and_the_name_drop_match_catquests() {
        let s = addon();
        assert_eq!(
            s.eval::<String>("return KeldurnNarrator.TextHash('hellotheretravelerwelcome')")
                .unwrap(),
            "ade63129"
        );
        assert_eq!(
            s.eval::<String>("return KeldurnNarrator.DropName('Ed needed Ed, said Ed.', 'Ed')")
                .unwrap(),
            "  needed  , said  ."
        );
    }

    #[test]
    fn stop_clears_and_hides_and_the_commands_and_log_button_play() {
        let mut s = addon();
        quest_panel(&mut s, "QUEST_DETAIL", 2);
        quest_panel(&mut s, "QUEST_DETAIL", 7);
        s.run("SlashCmdList.KELDURNNARRATOR('stop')").unwrap();
        assert_eq!(s.eval::<Vec<i64>>("return stopped").unwrap(), vec![1]);
        assert_eq!(
            s.eval::<i64>("return KeldurnNarrator.QueueLength()")
                .unwrap(),
            0
        );
        s.tick(0.5);
        s.tick(0.7);
        assert!(!s
            .eval::<bool>("return KeldurnNarratorHead:IsShown()")
            .unwrap());

        s.run("SlashCmdList.KELDURNNARRATOR('q 7')").unwrap();
        assert_eq!(played(&s).last().unwrap(), &format!("{Q}7.ogg"));
        s.run("SlashCmdList.KELDURNNARRATOR('vol 40')").unwrap();
        assert_eq!(s.eval::<f64>("return volume").unwrap(), 0.4);

        // The log's book portrait plays the selected quest; its arrow shows while it has a voice.
        s.tick(0.4);
        assert!(s
            .eval::<bool>("return KeldurnNarratorQuestLogButton.arrow:IsShown()")
            .unwrap());
        s.run("KeldurnNarratorQuestLogButton:Click()").unwrap();
        assert_eq!(played(&s).len(), 3, "the log's selected quest 7 again");
        s.run("KeldurnGetQuestLogID = function() return 99 end")
            .unwrap();
        s.tick(0.4);
        assert!(!s
            .eval::<bool>("return KeldurnNarratorQuestLogButton.arrow:IsShown()")
            .unwrap());
        for cmd in [
            "status",
            "head",
            "head",
            "subs",
            "lock",
            "scale 1.2",
            "reset",
            "",
            "pause",
            "pause",
            "next",
            "replay",
        ] {
            s.run(&format!("SlashCmdList.KELDURNNARRATOR('{cmd}')"))
                .unwrap();
        }
        assert_eq!(s.take_errors(), Vec::<String>::new());
    }
}
