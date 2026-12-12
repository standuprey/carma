//! Looping sections on a playback session's timeline.
//!
//! An enabled `playback.loops` region resolves to a [`LoopSection`]: a
//! section the session cycles within (`start..=end`, `passes` laps, `None` =
//! `"forever"`) before continuing the linear walk. [`resolve_loops`] validates
//! the document's enabled regions fail-fast; [`active_section`] and
//! [`folded_position`] map a session walk position onto the section it is
//! (or is not) looping in.

use config::FileConfig;

/// One validated, enabled `playback.loops` region resolved to frames: a
/// looping section on a playback session's timeline. While the session walk
/// is inside the section it cycles within `[start, end)`, `passes` times
/// total (`None` = `"forever"`, the session never leaves); afterwards the
/// walk continues linearly past `end`. Resolved from the document by
/// [`resolve_loops`]; sections never overlap and always satisfy
/// `end > start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopSection {
    /// First frame of the section on the document timeline.
    pub start: u64,
    /// First frame past the section (exclusive end).
    pub end: u64,
    /// Total passes of `[start, end)`; `None` loops forever.
    pub passes: Option<u64>,
}

/// The section whose looping window contains walk position `p`, if any. A
/// section is active from its `start` through `passes` laps (`None` never
/// ends); a position before the first section, between sections or past a
/// finished count is linear (`None`). Sections are disjoint, so at most one
/// matches.
pub fn active_section(sections: &[LoopSection], p: u64) -> Option<&LoopSection> {
    sections.iter().find(|s| match s.passes {
        Some(n) => {
            let len = s.end - s.start;
            p >= s.start && p < s.start.saturating_add(n * len)
        }
        None => p >= s.start,
    })
}

/// Returns the position a line renders at (`None` = linear walk position):
/// inside an active section the cyclic position `start..end`, otherwise the
/// walk itself. Determined by the same [`active_section`] the renderer uses,
/// so the reported position and the rendered audio can never disagree.
pub fn folded_position(sections: &[LoopSection], position: u64) -> Option<u64> {
    active_section(sections, position).map(|s| s.start + (position - s.start) % (s.end - s.start))
}

/// The next render chunk of a window starting at walk position `p` (within
/// `end`, the window's exclusive end): a mode change ends the chunk — a
/// section's entry, its seam, the end of a finite count, or the window end.
/// `folded` is `Some` when the chunk renders inside an active section (the
/// position lines must render at) and `None` for the linear walk. Sections
/// come from [`resolve_loops`], which guarantees disjoint ranges with
/// `end > start`.
pub fn fold_window(sections: &[LoopSection], p: u64, end: u64) -> (Option<u64>, u64) {
    if let Some(sec) = active_section(sections, p) {
        let len = sec.end - sec.start;
        let rel = p - sec.start;
        let fold = folded_position(sections, p).expect("p is inside an active section");
        let lap_end = sec.start.saturating_add((rel / len + 1) * len);
        let exit = match sec.passes {
            Some(n) => sec.start.saturating_add(n * len),
            None => u64::MAX,
        };
        (Some(fold), end.min(lap_end).min(exit))
    } else {
        let next = sections
            .iter()
            .map(|s| s.start)
            .filter(|&s| s > p)
            .min()
            .unwrap_or(u64::MAX);
        (None, end.min(next))
    }
}

/// Resolves and validates the document's enabled `playback.loops` regions
/// into [`LoopSection`]s, in document order. Strict, fail-fast rules (a
/// playback session honors them before anything starts; a take never reads
/// loops): an enabled region's `repeat_count` must be `"forever"` or an
/// integer `>= 1` (absent, zero or junk counts error), `end` must strictly
/// exceed `start`, and enabled regions must not overlap. Disabled regions
/// (`enabled: false`) are ignored entirely — not even validated. An absent
/// `enabled` counts as enabled.
pub fn resolve_loops(config: &FileConfig) -> Result<Vec<LoopSection>, String> {
    let loops = config.playback_config().loops;
    let mut sections: Vec<LoopSection> = Vec::new();
    for l in &loops {
        if l.enabled == Some(false) {
            continue;
        }
        let label = l.id.as_deref().unwrap_or("<unnamed>");
        let passes = match l.repeat_count.as_deref() {
            Some("forever") => None,
            Some(count) => match count.parse::<u64>() {
                Ok(n) if n >= 1 => Some(n),
                _ => {
                    return Err(format!(
                        "loop {label}: repeat_count must be \"forever\" or an integer >= 1, got \"{count}\""
                    ));
                }
            },
            None => {
                return Err(format!(
                    "loop {label}: repeat_count must be \"forever\" or an integer >= 1"
                ));
            }
        };
        let start = config
            .tick_to_frame(l.start_ticks)
            .map_err(|e| format!("loop {label}: {e}"))?;
        let end = config
            .tick_to_frame(l.end_ticks)
            .map_err(|e| format!("loop {label}: {e}"))?;
        if end <= start {
            return Err(format!(
                "loop {label}: end must be after start (end {end}, start {start})"
            ));
        }
        if sections.iter().any(|s| start < s.end && s.start < end) {
            return Err(format!(
                "loop {label}: enabled loop regions must not overlap"
            ));
        }
        sections.push(LoopSection { start, end, passes });
    }
    Ok(sections)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::open_loops;

    #[test]
    fn resolve_loops_keeps_enabled_sections_in_document_order() {
        // Two enabled loops (a forever region and an integer-count region in
        // its numeric spelling), a disabled region with a junk count and a
        // disabled degenerate region: both disabled ones are ignored entirely
        // and the two enabled ones resolve in document order. 141120000 ticks
        // @ 282240000 tps = 0.5 s = 24000 frames.
        let cfg = open_loops(
            r#"[
          { "id": "a", "start": {"audio": 0}, "end": {"audio": 141120000}, "repeat_count": "forever", "enabled": true },
          { "id": "b", "start": {"audio": 141120000}, "end": {"audio": 282240000}, "repeat_count": 3, "enabled": true },
          { "id": "bad", "start": {"audio": 0}, "end": {"audio": 282240000}, "repeat_count": "bogus", "enabled": false },
          { "id": "deg", "start": {"audio": 0}, "end": {"audio": 0}, "repeat_count": "forever", "enabled": false }
        ]"#,
        );
        let loops = resolve_loops(&cfg).unwrap();
        assert_eq!(loops.len(), 2, "disabled regions must be ignored");
        assert_eq!(
            loops[0],
            LoopSection {
                start: 0,
                end: 24000,
                passes: None
            }
        );
        assert_eq!(
            loops[1],
            LoopSection {
                start: 24000,
                end: 48000,
                passes: Some(3)
            }
        );
    }

    #[test]
    fn resolve_loops_fails_fast_on_bad_counts_and_ranges() {
        // 5880 ticks = 1 frame; enabled entries must carry a usable
        // repeat_count, a strictly increasing range and no overlaps.
        for (label, loops_json, needle) in [
            (
                "absent count",
                r#"[ { "start": {"audio":0}, "end": {"audio":5880}, "enabled": true } ]"#,
                "repeat_count",
            ),
            (
                "zero count",
                r#"[ { "start": {"audio":0}, "end": {"audio":5880}, "repeat_count": "0", "enabled": true } ]"#,
                "repeat_count",
            ),
            (
                "junk count",
                r#"[ { "start": {"audio":0}, "end": {"audio":5880}, "repeat_count": "x", "enabled": true } ]"#,
                "repeat_count",
            ),
            (
                "zero-length section",
                r#"[ { "start": {"audio":0}, "end": {"audio":0}, "repeat_count": "forever", "enabled": true } ]"#,
                "end",
            ),
            (
                "backwards section",
                r#"[ { "start": {"audio":5880}, "end": {"audio":0}, "repeat_count": "forever", "enabled": true } ]"#,
                "end",
            ),
            (
                "overlapping sections",
                r#"[ { "start": {"audio":0}, "end": {"audio":11760}, "repeat_count": "forever", "enabled": true },
                    { "start": {"audio":5880}, "end": {"audio":17640}, "repeat_count": "forever", "enabled": true } ]"#,
                "must not overlap",
            ),
        ] {
            let cfg = open_loops(loops_json);
            let err = match resolve_loops(&cfg) {
                Ok(_) => panic!("{label} must fail"),
                Err(e) => e,
            };
            assert!(
                err.contains(needle),
                "{label}: error must mention {needle:?}: {err}"
            );
        }
    }

    #[test]
    fn folded_position_cycles_inside_a_section_and_stays_linear_outside() {
        // [0, 4800) for 3 passes, then [4800, 9600) forever.
        let sections = vec![
            LoopSection {
                start: 0,
                end: 4800,
                passes: Some(3),
            },
            LoopSection {
                start: 4800,
                end: 9600,
                passes: None,
            },
        ];
        // First section, lap 2.
        assert_eq!(folded_position(&sections, 4799), Some(4799));
        assert_eq!(folded_position(&sections, 4800), Some(0));
        assert_eq!(folded_position(&sections, 9599), Some(4799));
        // The first section still runs its third lap at 9600..14400.
        assert_eq!(folded_position(&sections, 9600), Some(0));
        assert_eq!(folded_position(&sections, 14_399), Some(4799));
        assert_eq!(folded_position(&sections, 14_400), Some(4800));
        // Before any section the walk is linear.
        assert_eq!(folded_position(&sections, 0), Some(0));
        // A finished count is linear past the section end.
        let finished = vec![LoopSection {
            start: 0,
            end: 4800,
            passes: Some(1),
        }];
        assert_eq!(folded_position(&finished, 4799), Some(4799));
        assert_eq!(folded_position(&finished, 4800), None);
        assert_eq!(folded_position(&finished, 10_000), None);
    }
}
