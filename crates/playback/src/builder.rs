//! Building clip lines from a document.
//!
//! [`build_lines`] walks `tracks[].clips[]`, resolving each clip's
//! `content.source` against `sources[]` and the output route
//! track→`channel.output.bus`→`buses[].channel.output.port`. Every line must
//! resolve to the same output port (one sink per project); any miss fails
//! before anything starts.

use std::path::Path;

use config::FileConfig;
use interfaces::PlaybackSource;
use metronome::{ClickLine, ClickLineConfig, ClickTone};

use crate::automation::{AutomationLine, ChannelMix};
use crate::clip::ClipLine;
use crate::loop_region::LoopSection;
use crate::wav::WavSource;

/// The result of [`build_lines`]: the rendered lines plus the single output
/// port they all route to (`None` when there are no lines, so a clipless
/// project is a legal silent session).
pub struct BuiltLines {
    pub lines: Vec<Box<dyn PlaybackSource + Send>>,
    pub output_port: Option<String>,
}

/// One take clip: the raw content line plus the routing/config recipe needed
/// to (re)build its channel mix from the document `automation` and any
/// live-captured episode points. [`build_take_recipes`] returns these so the
/// engine's take path can wrap each content line in a swappable `LiveMixLine`
/// instead of a fixed `AutomationLine`, letting a running take adopt captured
/// automation without re-opening content.
pub struct TakeClipRecipe {
    /// The raw clip content, unmixed (`ClipLine` at unity gain).
    pub inner: Box<dyn PlaybackSource + Send>,
    pub track: config::TrackConfig,
    pub bus: config::BusConfig,
    pub track_auto: Option<config::ChannelAutomation>,
    pub bus_auto: Option<config::ChannelAutomation>,
}

/// Whether a channel has any curve on either parameter, so the grid is only
/// bound when a curve actually exists.
fn has_any_curve(a: &config::ChannelAutomation) -> bool {
    !a.gain.is_empty() || !a.pan.is_empty()
}

/// One built take clip before the mix wrapper is chosen: the raw line plus
/// the recipe that rebuilds its mix.
struct BuiltClip {
    line: ClipLine,
    track: config::TrackConfig,
    bus: config::BusConfig,
    track_auto: Option<config::ChannelAutomation>,
    bus_auto: Option<config::ChannelAutomation>,
}

/// Resolves every clip into a raw [`ClipLine`] plus its mix recipe, validating
/// the single-output-port route and every content/reference miss exactly like
/// [`build_lines`]. Shared by [`build_lines`] (which wraps each in an
/// [`AutomationLine`]) and [`build_take_recipes`] (which hands the raw clip
/// out for live mixing).
fn resolve_clips(
    config: &FileConfig,
    base: &Path,
    sections: Option<&[LoopSection]>,
    skip_track: Option<&str>,
) -> Result<(Vec<BuiltClip>, Option<String>), String> {
    let sources = config.sources();
    let buses = config.buses();
    let automation = config.automation();
    let mut out: Vec<BuiltClip> = Vec::new();
    let mut output_port: Option<String> = None;
    for track in config.tracks() {
        if track.clips.is_empty() {
            continue;
        }
        // A recording take's target track is muted in its own take bed: its
        // clips are the recorded-over content, so they never join the bed's
        // single output port or its lines.
        if track.id.as_deref() == skip_track {
            continue;
        }
        let track_label = track
            .id
            .as_deref()
            .unwrap_or_else(|| track.name.as_deref().unwrap_or("<unnamed>"));
        let bus_id = track
            .output_bus
            .as_deref()
            .ok_or_else(|| format!("track {track_label} has clips but no output bus"))?;
        let bus = buses
            .iter()
            .find(|b| b.id.as_deref() == Some(bus_id))
            .ok_or_else(|| format!("track {track_label} routes to unknown bus {bus_id}"))?;
        let port = bus
            .output_port
            .as_deref()
            .ok_or_else(|| format!("bus {bus_id} has no output port"))?;
        match &output_port {
            Some(existing) if existing != port => {
                return Err(format!(
                    "clips route to multiple output ports: {existing} and {port}"
                ));
            }
            _ => output_port = Some(port.to_string()),
        }
        let track_auto = automation
            .tracks
            .iter()
            .find(|(id, _)| track.id.as_deref() == Some(id.as_str()))
            .map(|(_, a)| a);
        let bus_auto = automation
            .buses
            .iter()
            .find(|(id, _)| bus.id.as_deref() == Some(id.as_str()))
            .map(|(_, a)| a);
        for (ci, clip) in track.clips.iter().enumerate() {
            let label = clip.id.as_deref().unwrap_or("<unnamed>");
            let length_ticks = clip
                .length_ticks
                .ok_or_else(|| format!("clip {label} has no length"))?;
            let src = sources
                .iter()
                .find(|s| s.id.as_deref() == Some(clip.source.as_str()))
                .ok_or_else(|| format!("clip {label} references unknown source {}", clip.source))?;
            let start = config
                .tick_to_frame(clip.position_ticks)
                .map_err(|e| format!("clip {label}: {e}"))?;
            let length = config
                .tick_to_frame(length_ticks)
                .map_err(|e| format!("clip {label}: {e}"))?;
            // Take fold, audio twin of the midi newest-wins rule: later clips
            // in the track's array sit on top, so every absolute frame a newer
            // clip covers is muted for this one (never removed from the
            // document).
            let muted = track.clips[ci + 1..]
                .iter()
                .map(|nc| {
                    let ns = config.tick_to_frame(nc.position_ticks).map_err(|e| {
                        format!("clip {}: {e}", nc.id.as_deref().unwrap_or("<unnamed>"))
                    })?;
                    let nl = config
                        .tick_to_frame(nc.length_ticks.ok_or_else(|| {
                            format!(
                                "clip {} has no length",
                                nc.id.as_deref().unwrap_or("<unnamed>")
                            )
                        })?)
                        .map_err(|e| {
                            format!("clip {}: {e}", nc.id.as_deref().unwrap_or("<unnamed>"))
                        })?;
                    Ok((ns, ns.saturating_add(nl)))
                })
                .collect::<Result<Vec<(u64, u64)>, String>>()?;
            let source_offset = match clip.offset_ticks {
                Some(t) => config
                    .tick_to_frame(t)
                    .map_err(|e| format!("clip {label}: {e}"))?,
                None => 0,
            };
            let fade_in_frames = match clip.fade_in_ticks {
                Some(t) => config
                    .tick_to_frame(t)
                    .map_err(|e| format!("clip {label} fade_in: {e}"))?,
                None => 0,
            };
            let path = config.resolve_source_path(&src, base)?;
            let wav = WavSource::open(&path)?;
            let avail = wav.frames().saturating_sub(source_offset);
            let line = ClipLine {
                source: wav,
                start,
                length: length.min(avail),
                source_offset,
                gain_l: 1.0,
                gain_r: 1.0,
                fade_in_frames,
                sections: sections.unwrap_or(&[]).to_vec(),
                muted,
            };
            out.push(BuiltClip {
                line,
                track: track.clone(),
                bus: bus.clone(),
                track_auto: track_auto.cloned(),
                bus_auto: bus_auto.cloned(),
            });
        }
    }
    Ok((out, output_port))
}

/// Builds the raw take clips and their mix recipes for a plan. See
/// [`TakeClipRecipe`]. `sections` is `None` for a take (clips stay linear); a
/// playback session uses [`build_lines`] which wraps the mixes statically.
pub fn build_take_recipes(
    config: &FileConfig,
    base: &Path,
) -> Result<(Vec<TakeClipRecipe>, Option<String>), String> {
    let (clips, output_port) = resolve_clips(config, base, None, None)?;
    let recipes = clips
        .into_iter()
        .map(|bc| TakeClipRecipe {
            inner: Box::new(bc.line) as Box<dyn PlaybackSource + Send>,
            track: bc.track,
            bus: bc.bus,
            track_auto: bc.track_auto,
            bus_auto: bc.bus_auto,
        })
        .collect();
    Ok((recipes, output_port))
}

/// The playback build result plus the per-clip mix recipes, so a running
/// playback session can hold swappable live mix handles (document curves +
/// captured points) that apply live and gather an armed pass's episode.
pub struct BuiltPlayback {
    pub recipes: Vec<TakeClipRecipe>,
    pub output_port: Option<String>,
}

/// Builds raw playback lines plus their mix recipes, folding the loop
/// `sections` inside each line exactly like [`build_lines`]. The caller wraps
/// each raw line in the live-mix wrapper of its choice: a static
/// [`AutomationLine`] (offline rendering, take replans) or a swappable
/// [`LiveMixLine`] (a running playback session).
pub fn build_playback_recipes(
    config: &FileConfig,
    base: &Path,
    sections: Option<&[LoopSection]>,
) -> Result<BuiltPlayback, String> {
    let (clips, output_port) = resolve_clips(config, base, sections, None)?;
    let recipes = clips
        .into_iter()
        .map(|bc| TakeClipRecipe {
            inner: Box::new(bc.line) as Box<dyn PlaybackSource + Send>,
            track: bc.track,
            bus: bc.bus,
            track_auto: bc.track_auto,
            bus_auto: bc.bus_auto,
        })
        .collect();
    Ok(BuiltPlayback {
        recipes,
        output_port,
    })
}

/// Computes a document-automation-only [`ChannelMix`] for one track→bus pair,
/// sharing the grid-binding rules of [`build_lines`]. `grid` is the bound
/// automation grid (`None` when no curve applies).
fn automation_mix(
    track: &config::TrackConfig,
    bus: &config::BusConfig,
    track_auto: Option<&config::ChannelAutomation>,
    bus_auto: Option<&config::ChannelAutomation>,
    grid: Option<&metronome::ClickLine>,
) -> Result<ChannelMix, String> {
    ChannelMix::from_automation(track, bus, track_auto, bus_auto, grid)
}

/// Walks `tracks[].clips[]` and builds one [`ClipLine`] per clip, resolving
/// each `content.source` against `sources[]` and the output route
/// track→`channel.output.bus`→`buses[].channel.output.port`. All lines must
/// resolve to the same port (one sink per project). Any miss — unknown source
/// id, missing file, non-48k source, clip without a `length`, track without a
/// bus, unknown bus, bus without an output port, clips on multiple ports —
/// is an error before anything starts. Audio-tick positions resolve strictly;
/// a count that does not land on an exact frame is an error, never floored.
///
/// `sections` carries the document's enabled loop sections for a playback
/// session (each line folds its content against them while one is active);
/// a take passes `None` and every line stays linear at its absolute position.
pub fn build_lines(
    config: &FileConfig,
    base: &Path,
    sections: Option<&[LoopSection]>,
) -> Result<BuiltLines, String> {
    build_lines_skipping(config, base, sections, None)
}

/// [`build_lines`] with one track's clips excluded from the result — the take
/// bed of a `send record --track <audio-id>` take, whose target track's own
/// clips are muted (they are the recorded-over content). The skipped track's
/// route is likewise left out of the port union; everything else (validation,
/// mixes, the single-output-port rule over the remaining lines) resolves
/// exactly like [`build_lines`].
pub fn build_lines_skipping(
    config: &FileConfig,
    base: &Path,
    sections: Option<&[LoopSection]>,
    skip_track: Option<&str>,
) -> Result<BuiltLines, String> {
    let (clips, output_port) = resolve_clips(config, base, sections, skip_track)?;
    let mut grid: Option<ClickLine> = None;
    let mut lines: Vec<Box<dyn PlaybackSource + Send>> = Vec::new();
    for bc in clips {
        // The channel mix (static or automated) applies the document's
        // curves; a curve replaces the static value instead of stacking on
        // top of it. The grid is bound once, on first use, from the same
        // tempo/meter map for every automated line (never per line).
        let has_curve = bc.track_auto.as_ref().is_some_and(has_any_curve)
            || bc.bus_auto.as_ref().is_some_and(has_any_curve);
        if has_curve && grid.is_none() {
            grid = Some(automation_grid(config)?);
        }
        let mix = automation_mix(
            &bc.track,
            &bc.bus,
            bc.track_auto.as_ref(),
            bc.bus_auto.as_ref(),
            grid.as_ref(),
        )?;
        lines
            .push(Box::new(AutomationLine::new(Box::new(bc.line), mix))
                as Box<dyn PlaybackSource + Send>);
    }
    Ok(BuiltLines { lines, output_port })
}

/// The document grid automation curves bind to: the same tempo/meter map
/// machinery that drives the click line, built for frame lookup only (the
/// metronome stays disabled and its tones are irrelevant). A malformed
/// tempo/meter map fails the plan like a click line would.
fn automation_grid(config: &FileConfig) -> Result<ClickLine, String> {
    let tempo = config.tempo_map();
    let meter = config.meter_map();
    ClickLine::from_maps(
        ClickLineConfig {
            enabled: false,
            count_off_bars: 0,
            count_off: ClickTone {
                frequency_hz: 220.0,
                gain: 0.8,
            },
            bpm: tempo.first().map(|c| c.bpm).unwrap_or(120.0),
            numerator: meter.first().map(|c| c.numerator).unwrap_or(4),
            first_beat: ClickTone {
                frequency_hz: 880.0,
                gain: 0.8,
            },
            other_beats: ClickTone {
                frequency_hz: 440.0,
                gain: 0.6,
            },
        },
        &tempo,
        &meter,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{constant24, expect_err, open, temp_dir};

    #[test]
    fn builder_resolves_lines_and_reports_the_single_output_port() {
        let dir = temp_dir("build");
        constant24(&dir, "media/tone.wav", 48000, 0.25);
        let config = open(&dir, "media/tone.wav");
        let built = build_lines(&config, &dir, None).unwrap();
        assert_eq!(built.output_port.as_deref(), Some("out-1"));
        assert_eq!(built.lines.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_newer_audio_take_mutes_the_older_underneath_but_keeps_its_tail() {
        let dir = temp_dir("takesfold");
        // Older take: a full 0.25 s of a constant tone at 0.25. Newer take on
        // top: a 0.125 s constant tone at 1.0 covering [0, 6000) frames. The
        // fold rule must play the newer take in the covered head, keep the
        // older take's tail [#6000, 12000) audible, and never delete either
        // clip from the plan.
        constant24(&dir, "media/older.wav", 12000, 0.25);
        constant24(&dir, "media/newer.wav", 6000, 1.0);
        std::fs::write(
            dir.join("project.json"),
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [
    { "id": "src-old", "path": "media/older.wav" },
    { "id": "src-new", "path": "media/newer.wav" }
  ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "pan": { "value": 0.0 },
                    "mute": { "value": false }, "output": { "bus": "bus-master" } },
      "clips": [
        { "id": "clip-old", "position": { "audio": 0 },
          "length": { "audio": 70560000 },
          "content": { "type": "audio", "source": "src-old" } },
        { "id": "clip-new", "position": { "audio": 0 },
          "length": { "audio": 35280000 },
          "content": { "type": "audio", "source": "src-new" } }
      ]
    }
  ],
  "buses": [ { "id": "bus-master", "channel": { "output": { "port": "out-1" } } } ]
}"#,
        )
        .unwrap();
        let config = FileConfig::open(&dir.join("project.json")).unwrap();
        let mut built = build_lines(&config, &dir, None).unwrap();
        assert_eq!(built.lines.len(), 2, "both takes resolve to lines");

        // Each line renders into its own zeroed scratch (the shared-mixer
        // contract) and the scratch is summed.
        let mut mix = vec![0.0f32; 12_000 * 2];
        let mut scratch = vec![0.0f32; 12_000 * 2];
        for line in &mut built.lines {
            line.render(0, &mut scratch);
            for (m, s) in mix.iter_mut().zip(scratch.iter()) {
                *m += s;
            }
            scratch.fill(0.0);
        }
        for f in 0..6_000 {
            assert!(
                (mix[f * 2] - 1.0).abs() < 1e-3,
                "the covered head must sound the newer take, got {} at {f}",
                mix[f * 2]
            );
        }
        for f in 6_000..12_000 {
            assert!(
                (mix[f * 2] - 0.25).abs() < 1e-3,
                "the older take's tail keeps playing, got {} at {f}",
                mix[f * 2]
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn builder_fails_fast_on_every_route_or_content_miss() {
        let dir = temp_dir("misses");
        constant24(&dir, "media/tone.wav", 48000, 0.25);

        // Clip without length.
        let no_len = dir.join("nolength.json");
        std::fs::write(
            &no_len,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[{"id":"trk-1","channel":{"output":{"bus":"bus-master"}},"clips":[
    {"id":"clip-1","position":{"audio":0},"content":{"type":"audio","source":"src-1"}}
  ]}],
  "buses":[{"id":"bus-master","channel":{"output":{"port":"out-1"}}}]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&no_len).unwrap(), &dir, None),
            "clip without length",
        );
        assert!(err.contains("clip clip-1 has no length"), "got: {err}");

        // Unknown source id.
        let bad_src = dir.join("badsrc.json");
        std::fs::write(
            &bad_src,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[{"id":"trk-1","channel":{"output":{"bus":"bus-master"}},"clips":[
    {"id":"clip-1","position":{"audio":0},"length":{"audio":5880},"content":{"type":"audio","source":"src-9"}}
  ]}],
  "buses":[{"id":"bus-master","channel":{"output":{"port":"out-1"}}}]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&bad_src).unwrap(), &dir, None),
            "unknown source",
        );
        assert!(
            err.contains("references unknown source src-9"),
            "got: {err}"
        );

        // Track with clips but no bus.
        let no_bus = dir.join("nobus.json");
        std::fs::write(
            &no_bus,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[{"id":"trk-1","clips":[
    {"id":"clip-1","position":{"audio":0},"length":{"audio":5880},"content":{"type":"audio","source":"src-1"}}
  ]}]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&no_bus).unwrap(), &dir, None),
            "track without bus",
        );
        assert!(err.contains("has clips but no output bus"), "got: {err}");

        // Bus without an output port.
        let no_port = dir.join("noport.json");
        std::fs::write(
            &no_port,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[{"id":"trk-1","channel":{"output":{"bus":"bus-master"}},"clips":[
    {"id":"clip-1","position":{"audio":0},"length":{"audio":5880},"content":{"type":"audio","source":"src-1"}}
  ]}],
  "buses":[{"id":"bus-master","channel":{}}]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&no_port).unwrap(), &dir, None),
            "bus without port",
        );
        assert!(
            err.contains("bus bus-master has no output port"),
            "got: {err}"
        );

        // Two tracks routing to different ports.
        let two_ports = dir.join("twoports.json");
        std::fs::write(
            &two_ports,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[
    {"id":"trk-1","channel":{"output":{"bus":"bus-a"}},"clips":[
      {"id":"clip-1","position":{"audio":0},"length":{"audio":5880},"content":{"type":"audio","source":"src-1"}}
    ]},
    {"id":"trk-2","channel":{"output":{"bus":"bus-b"}},"clips":[
      {"id":"clip-2","position":{"audio":58800},"length":{"audio":5880},"content":{"type":"audio","source":"src-1"}}
    ]}
  ],
  "buses":[
    {"id":"bus-a","channel":{"output":{"port":"out-1"}}},
    {"id":"bus-b","channel":{"output":{"port":"out-2"}}}
  ]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&two_ports).unwrap(), &dir, None),
            "multiple ports",
        );
        assert!(
            err.contains("clips route to multiple output ports: out-1 and out-2"),
            "got: {err}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn build_lines_skipping_drops_the_target_track_and_keeps_the_rest() {
        let dir = temp_dir("skip");
        constant24(&dir, "media/tone.wav", 48000, 1.0);
        let path = dir.join("project.json");
        std::fs::write(
            &path,
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    { "id": "trk-t", "channel": { "output": { "bus": "bus-master" } }, "clips": [
      { "id": "clip-t", "position": { "audio": 282240000 }, "length": { "audio": 282240000 },
        "content": { "type": "audio", "source": "src-1", "offset": 0 } }
    ] },
    { "id": "trk-o", "channel": { "output": { "bus": "bus-master" } }, "clips": [
      { "id": "clip-o", "position": { "audio": 0 }, "length": { "audio": 282240000 },
        "content": { "type": "audio", "source": "src-1", "offset": 0 } }
    ] }
  ],
  "buses": [ { "id": "bus-master", "channel": { "output": { "port": "out-1" } } } ]
}"#,
        )
        .unwrap();
        let config = FileConfig::open(&path).unwrap();

        // Everything resolves when no track is skipped.
        let all = build_lines(&config, &dir, None).unwrap();
        assert_eq!(all.lines.len(), 2);
        assert_eq!(all.output_port.as_deref(), Some("out-1"));

        // Skipping the target track leaves only the other track's clip and
        // drops the target's route from the union (both route to out-1 here).
        let skipped = build_lines_skipping(&config, &dir, None, Some("trk-t")).unwrap();
        assert_eq!(skipped.lines.len(), 1, "the target track's clip is muted");
        assert_eq!(skipped.output_port.as_deref(), Some("out-1"));

        // Skipping an unknown track is a no-op: no match, nothing dropped.
        let nobody = build_lines_skipping(&config, &dir, None, Some("trk-nope")).unwrap();
        assert_eq!(nobody.lines.len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn builder_returns_no_port_for_a_clipless_document() {
        let dir = temp_dir("empty");
        std::fs::write(
            dir.join("project.json"),
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[],"tracks":[],"buses":[]}"#,
        )
        .unwrap();
        let built = build_lines(
            &FileConfig::open(&dir.join("project.json")).unwrap(),
            &dir,
            None,
        )
        .unwrap();
        assert!(built.lines.is_empty());
        assert!(built.output_port.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn builder_applies_bus_gain_pan_mute_and_fade_in() {
        let dir = temp_dir("busmix");
        constant24(&dir, "media/tone.wav", 4800, 1.0);
        let path = dir.join("project.json");
        std::fs::write(
            &path,
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [{ "id": "src-1", "path": "media/tone.wav" }],
  "tracks": [
    {
      "id": "trk-1",
      "channel": {
        "gain": { "value": 0.5 },
        "pan": { "value": -1.0 },
        "mute": { "value": false },
        "output": { "bus": "bus-master" }
      },
      "clips": [{
        "id": "c1",
        "position": { "audio": 0 },
        "length": { "audio": 588000 },
        "content": { "source": "src-1", "offset": 0 },
        "fade_in": { "length": 58800 }
      }]
    },
    {
      "id": "trk-muted",
      "channel": {
        "gain": { "value": 1.0 },
        "mute": { "value": true },
        "output": { "bus": "bus-master" }
      },
      "clips": [{
        "id": "c2",
        "position": { "audio": 0 },
        "length": { "audio": 588000 },
        "content": { "source": "src-1", "offset": 0 }
      }]
    }
  ],
  "buses": [
    { "id": "bus-master", "channel": { "gain": { "value": 0.5 }, "output": { "port": "out-1" } } }
  ]
}"#,
        )
        .unwrap();
        let mut built = build_lines(&FileConfig::open(&path).unwrap(), &dir, None).unwrap();
        assert_eq!(built.lines.len(), 2);

        // Track 1: track 0.5 × bus 0.5 = 0.25 on L, 0.0 on R (hard left), 10-frame fade-in.
        let mut out = vec![0.0f32; 20 * 2];
        built.lines[0].render(0, &mut out);
        assert!(out[0].abs() < 1e-5, "fade starts at 0");
        assert!((out[15 * 2] - 0.25).abs() < 1e-3, "L gets track × bus gain");
        assert!(
            out[15 * 2 + 1].abs() < 1e-5,
            "R is silent when panned hard left"
        );

        // Track 2: muted -> silent.
        let mut muted_out = vec![0.0f32; 20 * 2];
        built.lines[1].render(0, &mut muted_out);
        assert!(muted_out.iter().all(|&s| s == 0.0), "muted track is silent");

        std::fs::remove_dir_all(&dir).ok();
    }
}
