//! Starting and stopping the daemon's one active session (record take or
//! playback), the status snapshot, and the supervisor sampling that surfaces
//! async failures and streams position events.

use std::sync::Arc;

use engine::CarmaEngine;
use interfaces::Engine;
use protocol::Message;
use serde_json::{json, Value};

use crate::events::broadcast;
use crate::state::{ActiveSession, ServerState, StopResult, TakeKind};

/// Starts a take: re-opens the project file and plans it exactly like
/// `carma record` (the requested input port or the first `ports.inputs`,
/// default `media/take_<timestamp>.wav`, count-off pre-roll, metronome line
/// and clip lines as configured), swaps in the injectable recorder factory
/// when one was provided, then starts the engine and keeps it as the daemon's
/// current take. A `track` instead selects a target track the take records
/// into: the daemon dispatches on the document's track kind — a midi track
/// starts the notes-only take (no capture port, no WAV; the pushed `note`
/// episode merges into it at stop), an audio track starts today's audio take
/// whose stop additionally appends the take's clip to that track (`--track`
/// on an audio take accepts an `--input-port` like any audio take; a port
/// alongside a midi target is refused — a notes-only take has no capture
/// port). An unknown track id fails before start. Sync planning failures
/// (bad project, unknown or absent input port, unresolved route) surface
/// before anything starts. A second `record` while any session runs is
/// refused: `"already playing"` while a playback session is active,
/// `"already recording"` while a take is capturing. A `record` re-issued
/// while a take still sits inside its count-off pre-roll instead restarts the
/// take: the pending take is stopped without finalizing (no WAV file), then a
/// fresh take is planned and started below from frame 0, so the count-off
/// begins again.
pub fn session_record(
    shared: &ServerState,
    port: Option<String>,
    track: Option<String>,
) -> Result<Value, String> {
    // The target track's kind decides the take shape; it must name a real
    // track before anything starts. Classified from the document so an audio
    // target can carry an `--input-port` like any audio take while a midi
    // target keeps the notes-only portlessness.
    let track_kind = match track.as_deref() {
        Some(track_id) => {
            let config = config::FileConfig::open(&shared.config_path)
                .map_err(|e| format!("read project: {e}"))?;
            let found = config
                .tracks()
                .into_iter()
                .find(|t| t.id.as_deref() == Some(track_id))
                .ok_or_else(|| format!("no track with id {track_id}"))?;
            Some(found.kind)
        }
        None => None,
    };
    if track_kind == Some(config::TrackKind::Midi) && port.is_some() {
        return Err("record --input-port and --track are mutually exclusive; a notes-only take has no capture port".into());
    }
    let mut slot = shared.take.lock().unwrap();
    match &mut *slot {
        Some(ActiveSession {
            kind: TakeKind::Playing,
            ..
        }) => return Err("already playing".into()),
        Some(ActiveSession {
            engine,
            kind: TakeKind::Recording { .. } | TakeKind::NotesOnly { .. },
            ..
        }) if engine.capture_started() => return Err("already recording".into()),
        Some(ActiveSession {
            engine,
            kind: TakeKind::Recording { .. } | TakeKind::NotesOnly { .. },
            ..
        }) => {
            // Still inside the count-off pre-roll: stop the pending take
            // without finalizing (removes its partial file). Empty the slot so
            // a plan failure below leaves the daemon idle rather than holding
            // a stale (aborted) take; the fresh take planned below restarts
            // from frame 0.
            engine.abort_take().map_err(|e| e.to_string())?;
            *slot = None;
        }
        None => {}
    }
    match track_kind {
        Some(config::TrackKind::Midi) => {
            // Notes-only take: no capture port, no WAV — the target's own
            // clips are muted in its bed and pushed notes merge at stop.
            let track_id = track.expect("kind only exists with a track");
            // Any prior pass left the host sessions mid-air (a played
            // instrument's voices and clock are still in the plugin): a
            // fresh take monitor must start from a reloaded instrument, or
            // the take would carry the previous pass's state (the "restart
            // the daemon" band-aid). One-shot: the take's first window
            // re-sends the session start.
            if let Some(link) = &shared.midi_link {
                link.restart_sessions();
            }
            let plan = CarmaEngine::plan_midi_take(
                &shared.config_path,
                &track_id,
                shared.fake_mode,
                shared.midi_link.clone(),
            )
            .map_err(|e| e.to_string())?;
            let echo = plan.track_id.clone();
            let mut engine = plan.engine;
            if let Err(e) = engine.start_midi_take() {
                return Err(e.to_string());
            }
            let capture_announced = engine.recording_offset() == 0;
            *slot = Some(ActiveSession {
                engine,
                kind: TakeKind::NotesOnly {
                    track_id: plan.track_id,
                },
                capture_announced,
                arm: false,
            });
            Ok(json!({ "track": echo }))
        }
        Some(config::TrackKind::Audio) => {
            // Record into an audio track: today's audio take; the stop
            // appends the take's clip to the named track, whose own clips are
            // muted in the take bed. An `--input-port` applies like any audio
            // take (default: the first input port).
            let track_id = track.expect("kind only exists with a track");
            let plan = CarmaEngine::plan_record_into_track(
                &shared.config_path,
                port.as_deref(),
                &track_id,
                shared.fake_mode,
            )
            .map_err(|e| e.to_string())?;
            let out_path = plan.out_path.clone();
            let mut engine = plan.engine;
            // Every audio take writes its WAV; the injectable recorder factory
            // (tests, fake surfaces) is wired before the engine starts.
            if let Some(factory) = &shared.recorder_factory {
                let factory = Arc::clone(factory);
                engine.set_recorder_factory(Box::new(move |p| factory(p)));
            }
            if let Err(e) = engine.start(&out_path) {
                return Err(e.to_string());
            }
            let capture_announced = engine.recording_offset() == 0;
            *slot = Some(ActiveSession {
                engine,
                kind: TakeKind::Recording {
                    out: out_path.clone(),
                    audio_track: Some(track_id),
                },
                capture_announced,
                arm: false,
            });
            Ok(json!({ "out": out_path }))
        }
        None => {
            let plan = CarmaEngine::plan_record(
                &shared.config_path,
                port.as_deref(),
                None,
                shared.fake_mode,
            )
            .map_err(|e| e.to_string())?;
            let out_path = plan.out_path.clone();
            let mut engine = plan.engine;
            // Every audio take writes its WAV; the injectable recorder factory
            // (tests, fake surfaces) is wired before the engine starts.
            if let Some(factory) = &shared.recorder_factory {
                let factory = Arc::clone(factory);
                engine.set_recorder_factory(Box::new(move |p| factory(p)));
            }
            if let Err(e) = engine.start(&out_path) {
                return Err(e.to_string());
            }
            let capture_announced = engine.recording_offset() == 0;
            *slot = Some(ActiveSession {
                engine,
                kind: TakeKind::Recording {
                    out: out_path.clone(),
                    audio_track: None,
                },
                capture_announced,
                arm: false,
            });
            Ok(json!({ "out": out_path }))
        }
    }
}

/// Feeds one live automation point via `send autom`. The target must be a
/// `tracks|<buses>.<id>.<gain|pan>` path whose id names a real track or bus in
/// the document, and a numeric value is required. A request during a playback
/// session applies the value live at the next quantum; the daemon decides at
/// stop whether an armed session merges the episode. A `send autom` while a
/// recording take runs is refused — takes never capture automation, the armed
/// playback pass is the one capture path. Idle and a malformed or unknown
/// target answer a sync `err`. Returns the point the engine landed on,
/// echoing `{ target, beat, value }`.
pub(crate) fn session_autom(
    shared: &ServerState,
    target: Option<String>,
    value: Option<f64>,
) -> Result<Value, String> {
    let target = target.ok_or_else(|| "autom requires a target".to_string())?;
    let value = value.ok_or_else(|| "autom requires a value".to_string())?;
    let slot = shared.take.lock().unwrap();
    match slot.as_ref() {
        // Refuse on session kind *before* validating the target: a recording
        // take refuses every move no matter what it targets (the target check
        // is a playback-path concern), so a hand-typed `send autom` mid-take
        // always surfaces the take-time refusal instead of an unrelated
        // "no track or bus" error. Idle likewise doesn't care what it targets.
        None => Err("no recording take".into()),
        Some(ActiveSession {
            kind: TakeKind::Recording { .. } | TakeKind::NotesOnly { .. },
            ..
        }) => Err(
            "take-time automation capture is not supported; use send play --arm-automation".into(),
        ),
        Some(ActiveSession {
            engine,
            kind: TakeKind::Playing,
            ..
        }) => {
            let target = ensure_known_autom_target(&shared.config_path, &target)?;
            let beat = engine.push_playback_automation(&target, value)?;
            Ok(json!({ "target": target, "beat": beat, "value": value }))
        }
    }
}

/// Validates an `autom` target against the document: the shape must be
/// `tracks|<buses>.<id>.<gain|pan>` with a non-empty id and a known parameter,
/// and the id must name an actual track or bus. Anything else is an error, so a
/// hand-typed `send autom` never records a curve to nowhere. Returns the
/// target unchanged on success.
fn ensure_known_autom_target(
    config_path: &std::path::Path,
    target: &str,
) -> Result<String, String> {
    let parts: Vec<&str> = target.split('.').collect();
    if parts.len() != 3 {
        return Err(format!(
            "expected tracks|buses.<id>.<gain|pan>, got {target}"
        ));
    }
    if !matches!(parts[2], "gain" | "pan") {
        return Err(format!(
            "unknown automation parameter {} (want gain or pan)",
            parts[2]
        ));
    }
    if parts[1].is_empty() {
        return Err(format!("automation target needs a non-empty id: {target}"));
    }
    let config = config::FileConfig::open(config_path).map_err(|e| format!("read project: {e}"))?;
    let known = match parts[0] {
        "tracks" => config
            .tracks()
            .iter()
            .any(|t| t.id.as_deref() == Some(parts[1])),
        "buses" => config
            .buses()
            .iter()
            .any(|b| b.id.as_deref() == Some(parts[1])),
        _ => {
            return Err(format!(
                "unknown automation category {} (want tracks or buses)",
                parts[0]
            ));
        }
    };
    if known {
        Ok(target.to_string())
    } else {
        Err(format!("no track or bus with id {}", parts[1]))
    }
}

/// Feeds one live note via `send note`. A `note` request is accepted only
/// while a notes-only take runs: its `on`/`pitch` (0–127) and optional
/// `velocity` (0–127) are validated, the daemon stamps the session frame on
/// arrival and hands it to the engine — a note-on is remembered as pending,
/// its note-off closes it into the episode with gate = off − on in session
/// frames (0 when no pending on exists, e.g. a stray off or an on dropped
/// inside the count-off pre-roll). Refused with a sync `err` while idle,
/// while `send play` runs, and while an audio take records (the `autom`
/// refusal precedent: takes never capture, the notes-only take is the capture
/// path). Returns the ok result, the gate to broadcast on the `note` event
/// (present on note-off, `None` on note-on), and the effective velocity to
/// announce — the request's, or the 0-127 default a missing velocity on a
/// note-on captures (so the event matches the episode; absent on a note-off).
pub(crate) fn session_note(
    shared: &ServerState,
    on: Option<bool>,
    pitch: Option<u64>,
    velocity: Option<u64>,
) -> Result<(Value, Option<u64>, Option<u64>), String> {
    let Some(on) = on else {
        return Err("note requires on (true for note-on, false for note-off)".into());
    };
    let Some(pitch) = pitch else {
        return Err("note requires a pitch".into());
    };
    if pitch > 127 {
        return Err(format!("pitch must be 0-127, got {pitch}"));
    }
    if let Some(v) = velocity {
        if v > 127 {
            return Err(format!("velocity must be 0-127, got {v}"));
        }
    }
    let slot = shared.take.lock().unwrap();
    match slot.as_ref() {
        None => Err("no midi take recording".into()),
        Some(ActiveSession {
            kind: TakeKind::Playing,
            ..
        }) => Err("no midi take recording".into()),
        Some(ActiveSession {
            kind: TakeKind::Recording { .. },
            ..
        }) => Err("an audio take is recording, not a notes take".into()),
        Some(ActiveSession {
            engine,
            kind: TakeKind::NotesOnly { .. },
            ..
        }) => {
            let frame = engine.session_frames();
            if on {
                let vel = velocity.unwrap_or(100) as u8;
                engine.midi_take_note_on(frame, pitch as u8, vel);
                Ok((json!({ "pitch": pitch }), None, Some(vel as u64)))
            } else {
                let gate = engine.midi_take_note_off(frame, pitch as u8);
                Ok((
                    json!({ "pitch": pitch, "gate": gate.unwrap_or(0) }),
                    Some(gate.unwrap_or(0)),
                    None,
                ))
            }
        }
    }
}

/// Starts a playback session: plans the project's clip lines exactly like
/// `carma send play` (output route resolved from the document, fake surface
/// under `CARMA_CAPTURE=fake`) and runs them on the engine's playback
/// worker, kept as the daemon's single active slot. `arm` marks the session
/// as a capture pass: `send autom` during it gathers the episode that its
/// stop merges into the document; an unarmed session discards the moves.
/// `record` while playing and a second `play` are refused (`"already
/// playing"` / `"already recording"`). Zero lines is a legal silent session.
/// Sync planning failures (bad project, missing source, non-48k source, clip
/// without length, unresolved route) surface before anything starts.
pub fn session_play(shared: &ServerState, arm: Option<bool>) -> Result<Value, String> {
    let mut slot = shared.take.lock().unwrap();
    if slot.is_some() {
        let playing = matches!(
            slot.as_ref(),
            Some(ActiveSession {
                kind: TakeKind::Playing,
                ..
            })
        );
        if !playing {
            return Err("already recording".into());
        }
        // A paused session is resumed from the frozen position; a session
        // that is actively playing still refuses a second `play`.
        if let Some(ActiveSession { engine, .. }) = slot.as_ref() {
            if engine.is_paused() {
                engine.resume_playback();
                let lines = engine.playback_line_count();
                return Ok(json!({ "lines": lines }));
            }
        }
        return Err("already playing".into());
    }
    // A one-shot playhead set by an idle `move` overrides `playback.start`
    // for this fresh session and is consumed here, so a later play starts at
    // `playback.start` again. A paused-session resume (handled above) is
    // unaffected: it continues from the frozen position and leaves the
    // transient playhead untouched.
    let one_shot = shared.playhead.lock().unwrap().take();
    // A fresh playback is a fresh pass: the host session must reload the
    // instrument, or voices and the frame clock left by an earlier take or
    // play leak into this one (all notes ring from the session's old
    // position). Same one-shot semantics as the take start above.
    if let Some(link) = &shared.midi_link {
        link.restart_sessions();
    }
    let plan = CarmaEngine::plan_playback(
        &shared.config_path,
        shared.fake_mode,
        shared.midi_link.clone(),
    )
    .map_err(|e| e.to_string())?;
    let line_count = plan.lines.len();
    let mut engine = plan.engine;
    if let Some(start) = one_shot {
        engine.set_playback_start(start);
    }
    engine.run_playback(plan.lines).map_err(|e| e.to_string())?;
    *slot = Some(ActiveSession {
        engine,
        kind: TakeKind::Playing,
        capture_announced: false,
        arm: arm.unwrap_or(false),
    });
    Ok(json!({ "lines": line_count }))
}

/// Pauses a running playback session. A `pause` while idle or while a take
/// records is refused; a `pause` while already paused is a no-op that still
/// answers ok. There is no separate resume command: a later [`session_play`]
/// on a paused session resumes it from the frozen position instead of starting
/// fresh.
pub fn session_pause(shared: &ServerState) -> Result<Value, String> {
    let mut slot = shared.take.lock().unwrap();
    match slot.as_mut() {
        None => Err("not playing".into()),
        Some(ActiveSession {
            kind: TakeKind::Recording { .. } | TakeKind::NotesOnly { .. },
            ..
        }) => Err("already recording".into()),
        Some(ActiveSession {
            engine,
            kind: TakeKind::Playing,
            ..
        }) => {
            engine.pause_playback();
            Ok(json!({ "state": "paused" }))
        }
    }
}

/// Sets the transport position from an absolute frame or a musical
/// `bar.beat[.subdiv]` position. While idle it stores a one-shot playhead in
/// daemon memory that the next [`session_play`] starts from (the document's
/// `playback.start` is unchanged and applies again after that one play).
/// While playing it resolves the frame and jumps the running playback session
/// to that absolute timeline frame, which continues rendering there. Refused
/// while a take records (including inside its count-off pre-roll) and while
/// an armed playback session captures automation — a backward jump would
/// gather descending episode beats that the stop merge cannot order, so the
/// pass finishes where it is instead; an absent or unparsable position
/// answers an error naming the failure. On a looped session the target is
/// the absolute timeline and the running loop folding applies from the new
/// frame.
pub fn session_move(shared: &ServerState, raw: Option<String>) -> Result<Value, String> {
    let raw = raw.ok_or_else(|| "move requires a position".to_string())?;
    let parsed = CarmaEngine::parse_move_position(&raw)?;
    let slot = shared.take.lock().unwrap();
    if matches!(
        slot.as_ref(),
        Some(ActiveSession {
            kind: TakeKind::Recording { .. } | TakeKind::NotesOnly { .. },
            ..
        })
    ) {
        return Err("cannot move while recording".into());
    }
    if matches!(
        slot.as_ref(),
        Some(ActiveSession {
            kind: TakeKind::Playing,
            arm: true,
            ..
        })
    ) {
        return Err("cannot move while an armed pass captures automation".into());
    }
    let frame = CarmaEngine::resolve_move(&parsed, &shared.config_path)?;
    match slot.as_ref() {
        None => {
            *shared.playhead.lock().unwrap() = Some(frame);
        }
        // A recording take was refused above, so the only active session here
        // is a playback session: jump it to the moved frame and continue.
        Some(ActiveSession { engine, .. }) => {
            engine.jump_playback(frame).map_err(|e| e.to_string())?;
        }
    }
    Ok(json!({ "position": frame }))
}

/// Ends the active session and reports its position: a take finalizes and
/// reports the written frames, a playback session stops its wall-clock worker
/// and reports where the session clock stopped. Idle daemons
/// refuse with `NotActive`; an engine that stopped on a mid-take write
/// error surfaces it here as `Failed` after finalizing the partial WAV. A
/// take stopped inside its count-off pre-roll has captured nothing and is
/// aborted instead of finalized, so no take file is left; the abort is
/// reported distinctly as `{"aborted": "count-off"}`.
pub fn session_stop(shared: &ServerState) -> StopResult {
    let mut slot = shared.take.lock().unwrap();
    let Some(active) = slot.take() else {
        return StopResult::NotActive;
    };
    let mut engine = active.engine;
    let armed = active.arm;
    match active.kind {
        TakeKind::Recording { out, audio_track } => {
            // A take still inside its count-off pre-roll: nothing was
            // captured, and finalizing would leave an empty placeholder WAV.
            // Abort instead (drop the recorder, remove the partial file) and
            // report the abort distinctly from a normal take end.
            if !engine.capture_started() {
                return match engine.abort_take() {
                    Ok(()) => StopResult::Ok(json!({ "aborted": "count-off" })),
                    Err(e) => StopResult::Failed {
                        error: e.to_string(),
                        write_failure: false,
                    },
                };
            }
            // A take always writes its WAV; the recorder is finalized. A take
            // captures no automation, so there is nothing to merge on stop.
            let out_path = out;
            // `write_error` is only ever set by the record worker when it died
            // on an async write failure, and only cleared by `stop`; check it
            // before finalizing so a failure surfaced here is told apart from a
            // clean stop when the take end is announced to subscribers.
            let write_failure = engine.write_error().is_some();
            match engine.stop() {
                Ok(()) => {
                    let frames = engine.status().written_frames;
                    if frames > 0 {
                        // The WAV registers as a source as today; a take that
                        // records into a track also places its clip on that
                        // track at the take-start position. A record-into-
                        // track take's source and clip land together in one
                        // project-lock critical section (a clip only exists
                        // when its source was registered); a plain take only
                        // registers the source.
                        match audio_track {
                            Some(track_id) => {
                                register_take_into_track(shared, &out_path, &track_id, frames)
                            }
                            None => register_take_source(shared, &out_path, frames),
                        }
                    }
                    StopResult::Ok(json!({ "written_frames": frames }))
                }
                Err(e) => StopResult::Failed {
                    error: e.to_string(),
                    write_failure,
                },
            }
        }
        TakeKind::NotesOnly { .. } => {
            // A notes-only take writes no WAV: a stop inside its count-off
            // pre-roll has captured nothing and merges nothing — abort and
            // leave the document untouched, reporting the abort distinctly.
            if !engine.capture_started() {
                return match engine.abort_take() {
                    Ok(()) => StopResult::Ok(json!({ "aborted": "count-off" })),
                    Err(e) => StopResult::Failed {
                        error: e.to_string(),
                        write_failure: false,
                    },
                };
            }
            // Capture is over: join the worker (there is no recorder to
            // finalize) and merge the episode into the target track — the
            // notes twin of the armed automation merge; a merge failure never
            // fails the stop.
            match engine.stop() {
                Ok(()) => {
                    let notes = engine.midi_pushed_note_count();
                    merge_session_notes(shared, &engine);
                    StopResult::Ok(json!({ "notes": notes }))
                }
                Err(e) => StopResult::Failed {
                    error: e.to_string(),
                    write_failure: false,
                },
            }
        }
        TakeKind::Playing => {
            // Playback ends without a recorder: stop the wall-clock worker and
            // report the final session position. An armed pass then merges its
            // gathered episode (the one sanctioned merge; a failure never fails
            // the stop).
            engine.stop_playback();
            let position = engine.session_frames();
            if armed {
                merge_session_automation(shared, &engine);
            }
            StopResult::Ok(json!({ "position": position }))
        }
    }
}

/// Registers a finalized take's WAV as one `sources[]` entry: the file must
/// live inside the project's `media/` folder (an `-o` override pointing
/// elsewhere registers nothing — the recording still finalizes, it is just not
/// added to the project). The write goes through the shared project lock so a
/// concurrent `config set`/`import` write is never lost; a failure to append is
/// announced as an `error` event stating the file was saved but not added, and
/// never fails the stop that already finalized the take.
pub(crate) fn register_take_source(shared: &ServerState, out_path: &std::path::Path, frames: u64) {
    use interfaces::{CHANNELS, SAMPLE_RATE};

    let Some(project_dir) = shared.config_path.parent() else {
        return;
    };
    // Only outward to `media/`: a take written outside it (via `-o`) is skipped.
    let media_dir = project_dir.join("media");
    let Ok(rel) = out_path.strip_prefix(&media_dir) else {
        // Outside `media/`: silent skip.
        return;
    };
    let Some(stem) = out_path.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    let source = config::TakeSource {
        path: format!("media/{}", rel.display()),
        sample_rate: SAMPLE_RATE.into(),
        channels: CHANNELS as u64,
        frames,
    };
    match config::append_take_source(&shared.config_path, &config::slugify(stem), &source) {
        Ok((_id, index)) => {
            // Announce the append like any document write the daemon could not
            // apply (sources is not a live key): `Staged`, never an engine
            // replan.
            broadcast(
                shared,
                &Message::Config {
                    key: format!("sources[{index}]"),
                    effect: protocol::LiveEffect::Staged,
                },
            );
        }
        Err(e) => {
            // Append failure: the take file was saved and finalized, but it
            // did not make it into the project. Report loudly; the stop
            // already succeeded.
            broadcast(
                shared,
                &Message::Error {
                    error: format!(
                        "take saved {} but not added to the project: {e}",
                        out_path.display()
                    ),
                },
            );
        }
    }
}

/// Registers a record-into-track take's finalized WAV as a `sources[]` entry
/// AND places its clip on the target audio track in one project-lock critical
/// section — the stop half of `send record --track <audio-id>`, the audio twin
/// of [`merge_session_notes`]. The clip is anchored at `position.audio` 0 —
/// the WAV already begins at capture, so like a midi take the count-off never
/// becomes arrangement space — with `length` the recorded frame span in
/// ticks, referencing the source registered in the same critical section. A
/// failure is announced as an `error` event and never fails the stop that
/// already finalized the take; outside `media/` the take is skipped like any
/// plain take.
pub(crate) fn register_take_into_track(
    shared: &ServerState,
    out_path: &std::path::Path,
    track_id: &str,
    frames: u64,
) {
    use interfaces::{CHANNELS, SAMPLE_RATE};

    let Some(project_dir) = shared.config_path.parent() else {
        return;
    };
    // Only outward to `media/`: a take written outside it (via `-o`) is skipped.
    let media_dir = project_dir.join("media");
    let Ok(rel) = out_path.strip_prefix(&media_dir) else {
        return;
    };
    let Some(stem) = out_path.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    let position_length = (|| -> Result<(u64, u64), String> {
        let config = config::FileConfig::open(&shared.config_path)
            .map_err(|e| format!("read project: {e}"))?;
        // The take is anchored at the project start: the WAV already begins
        // at capture (the count-off end when one pre-rolled), so its clip
        // sits at position 0 and the recorded material starts the arrangement
        // wherever it was actually played — the count-off is a performer cue,
        // never arrangement space.
        let position = 0;
        let length = config.frame_to_tick(frames).map_err(|e| e.to_string())?;
        Ok((position, length))
    })();
    let (position, length) = match position_length {
        Ok(v) => v,
        Err(e) => {
            broadcast(
                shared,
                &Message::Error {
                    error: format!("audio take clip was not saved: {e}"),
                },
            );
            return;
        }
    };
    let source = config::TakeSource {
        path: format!("media/{}", rel.display()),
        sample_rate: SAMPLE_RATE.into(),
        channels: CHANNELS as u64,
        frames,
    };
    match config::append_take_source_and_audio_clip(
        &shared.config_path,
        &config::slugify(stem),
        &source,
        track_id,
        position,
        length,
    ) {
        Ok((_source_id, source_index, clip_key)) => {
            // Both appends landed in the same critical section; announce each
            // like any document write the daemon could not apply live
            // (`sources` and a take's clip are not live keys): `Staged`,
            // never an engine replan.
            broadcast(
                shared,
                &Message::Config {
                    key: format!("sources[{source_index}]"),
                    effect: protocol::LiveEffect::Staged,
                },
            );
            broadcast(
                shared,
                &Message::Config {
                    key: clip_key,
                    effect: protocol::LiveEffect::Staged,
                },
            );
        }
        Err(e) => {
            // Append failure: neither side made it into the project. Report
            // loudly; the stop already succeeded.
            broadcast(
                shared,
                &Message::Error {
                    error: format!(
                        "take saved {} but its source and clip were not added to the project: {e}",
                        out_path.display()
                    ),
                },
            );
        }
    }
}

/// Merges a playback session's captured automation episode into the document,
/// the write-back twin of [`register_take_source`] for curves, fired only by
/// an armed-playback stop (takes capture nothing): under the shared project
/// lock the episode replaces
/// each captured target's points inside its performed span (see
/// [`config::merge_automation_episode`]), and a staged `config` event
/// announces every changed curve. A merge failure never fails the stop that
/// already finalized the session: the take file stays intact and an `error`
/// event states the curves were not saved. A session with no captured points
/// merges nothing.
pub(crate) fn merge_session_automation(shared: &ServerState, engine: &CarmaEngine) {
    let episode: Vec<config::EpisodeCurve> = engine
        .automation_episode()
        .into_iter()
        .map(|(target, points)| config::EpisodeCurve { target, points })
        .collect();
    if episode.is_empty() {
        return;
    }
    match config::merge_automation_episode(&shared.config_path, &episode) {
        Ok(keys) => {
            for key in keys {
                broadcast(
                    shared,
                    &Message::Config {
                        key,
                        effect: protocol::LiveEffect::Staged,
                    },
                );
            }
        }
        Err(e) => {
            // The take already finalized; report the missed write loudly.
            broadcast(
                shared,
                &Message::Error {
                    error: format!("automation curves were not saved: {e}"),
                },
            );
        }
    }
}

/// Merges a notes-only take's captured episode into the document, the
/// write-back twin of [`merge_session_automation`] for notes, fired only by
/// a notes-only take's stop (audio takes never capture notes): the engine
/// converts the episode to beats and hands it to
/// [`config::merge_midi_take`], which under the shared project lock appends
/// one anchored clip (position 0); each changed surface announces a staged
/// `config` event. A merge
/// failure never fails the stop: an `error` event states the notes were not
/// saved. Takes append and never remove: the newest take wins at playback
/// over overlapping older content, which stays in the document silent
/// underneath (the engine's newest-wins midi planning). A take whose
/// document lost the grid (no usable tempo map) reports the same failure.
pub(crate) fn merge_session_notes(shared: &ServerState, engine: &CarmaEngine) {
    match engine.midi_take_merge() {
        Ok(Some(merge)) => {
            match config::merge_midi_take(
                &shared.config_path,
                &merge.track_id,
                merge.start_beats,
                &merge.notes,
            ) {
                Ok(keys) => {
                    for key in keys {
                        broadcast(
                            shared,
                            &Message::Config {
                                key,
                                effect: protocol::LiveEffect::Staged,
                            },
                        );
                    }
                }
                Err(e) => {
                    broadcast(
                        shared,
                        &Message::Error {
                            error: format!("midi notes were not saved: {e}"),
                        },
                    );
                }
            }
        }
        Ok(None) => {}
        Err(e) => {
            broadcast(
                shared,
                &Message::Error {
                    error: format!("midi notes were not saved: {e}"),
                },
            );
        }
    }
}

/// The daemon-held state snapshot: `state` is `count-off` while a take still
/// sits inside its count-off pre-roll, `recording` once the take reached its
/// capture offset, `playing` while a playback session runs, and `idle`
/// otherwise; `position` is the session clock frame count (count-off pre-roll
/// included, so status shows pre-roll frames like position events do), and
/// `take` carries the destination path of the active take (`null` while idle
/// or playing).
pub fn status_snapshot(shared: &ServerState) -> Value {
    let slot = shared.take.lock().unwrap();
    match &*slot {
        None => json!({ "state": "idle", "position": 0, "take": null }),
        Some(ActiveSession {
            engine,
            kind: TakeKind::Recording { out, .. },
            ..
        }) => json!({
            "state": if engine.capture_started() { "recording" } else { "count-off" },
            "position": engine.session_frames(),
            "take": { "out": out },
        }),
        Some(ActiveSession {
            engine,
            kind: TakeKind::NotesOnly { track_id },
            ..
        }) => json!({
            "state": if engine.capture_started() { "recording" } else { "count-off" },
            "position": engine.session_frames(),
            "take": { "track": track_id, "notes": engine.midi_pushed_note_count() },
        }),
        Some(ActiveSession {
            engine,
            kind: TakeKind::Playing,
            ..
        }) => json!({
            "state": if engine.is_paused() { "paused" } else { "playing" },
            "position": engine.session_frames(),
            "take": null,
        }),
    }
}

/// One supervisor tick, paced at ~20 Hz by the accept loop: while a take is
/// active, broadcasts its session position (count-off pre-roll included) to
/// position subscribers, and on an async write failure (the record worker
/// stopped on its own, e.g. disk full) finalizes the partially written WAV
/// and broadcasts `error` then `state: idle`. A take that reaches its
/// capture offset leaves the count-off pre-roll: the `count-off` →
/// `recording` transition is broadcast once, so subscribers see the state
/// change without the supervisor repeating it.
pub fn sample_take(shared: &ServerState) {
    // The midi transport may fail independently of the active take: a dead,
    // missing or restarted `carma synth` is sampled here so subscribers hear
    // one `error` event per failure episode while the daemon keeps serving.
    if let Some(link) = &shared.midi_link {
        if let Some(error) = link.consume_announce() {
            broadcast(shared, &Message::Error { error });
        }
    }
    let error = {
        let slot = shared.take.lock().unwrap();
        match slot.as_ref() {
            Some(active) => active.engine.write_error(),
            None => return,
        }
    };
    if let Some(message) = error {
        // The take ended on its own: finalize it (the partial WAV must stay
        // valid) and report the failure to subscribers before the idle state.
        let engine = shared.take.lock().unwrap().take().map(|t| t.engine);
        if let Some(mut engine) = engine {
            let _ = engine.stop();
            broadcast(shared, &Message::Error { error: message });
            broadcast(
                shared,
                &Message::State {
                    state: "idle".into(),
                },
            );
        }
        return;
    }
    let (announce, frames) = {
        let mut slot = shared.take.lock().unwrap();
        let active = match slot.as_mut() {
            Some(active) => active,
            None => return,
        };
        let position = active.engine.session_frames();
        // A take leaving the count-off pre-roll announces the recording
        // transition exactly once (the record response already announced
        // `count-off` for a pre-rolled take, or `recording` for one without a
        // pre-roll, which set `capture_announced`). Playback sessions have no
        // capture phase and never flip this.
        let announce = active.kind.is_recording()
            && active.engine.capture_started()
            && !active.capture_announced;
        if announce {
            active.capture_announced = true;
        }
        (announce, position)
    };
    if announce {
        broadcast(
            shared,
            &Message::State {
                state: "recording".into(),
            },
        );
    }
    broadcast(shared, &Message::Position { frames });
}
