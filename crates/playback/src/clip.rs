//! A single clip line on the session timeline.
//!
//! [`ClipLine`] places a [`WavSource`] at a document position and length,
//! scaled by the track gain, as an `interfaces::PlaybackSource`. Frames
//! outside the clip render silent. When the clip was built against looping
//! sections it folds its content across the wrap: while a section is active
//! the engine hands *folded* positions inside the section's range, and the
//! clip renders the section's slice of its content, folding content that
//! crosses the section's end back to the section's head.

use interfaces::{PlaybackSource, CHANNELS};

use crate::loop_region::LoopSection;
use crate::wav::WavSource;

/// A clip: [`WavSource`] from `source_offset` plays at session position
/// `start` for `length` frames, scaled by the track gain. Frames outside the
/// clip render silent.
pub struct ClipLine {
    pub(crate) source: WavSource,
    /// Session-timeline frame where the clip starts.
    pub(crate) start: u64,
    /// Frames actually rendered (the document length clamped at the source
    /// end).
    pub(crate) length: u64,
    /// First source frame played (`content.offset`).
    pub(crate) source_offset: u64,
    /// Combined track × bus stereo gains (including mute and pan).
    pub(crate) gain_l: f32,
    pub(crate) gain_r: f32,
    /// Linear fade-in length from the start of the clip, in frames (0 = none).
    pub(crate) fade_in_frames: u64,
    /// Looping sections this clip was built for. While a section is active the
    /// engine hands the clip *folded* positions inside the section's range;
    /// the clip renders the section's slice of its content, folding content
    /// that crosses the section's end back to the section's head. Empty in a
    /// take (never pushed to the playback plan) or in a document without
    /// enabled loops: the clip always renders at its absolute position.
    pub(crate) sections: Vec<LoopSection>,
    /// Absolute session-frame intervals a newer clip on the same track sits on
    /// top of (take fold): frames inside these ranges render silent, older
    /// content stays in the document but is muted underneath. Computed by the
    /// plan builder from the later clips in the track's clip array; empty for
    /// a clip nothing newer covers.
    pub(crate) muted: Vec<(u64, u64)>,
}

impl PlaybackSource for ClipLine {
    fn render(&mut self, position: u64, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / CHANNELS;
        if frames == 0 {
            return;
        }
        if self.sections.is_empty() {
            self.render_span(position, out);
            return;
        }
        // The caller hands a folded position while a section is active: it lies
        // inside exactly one section's range (sections do not overlap), and the
        // clip renders that section's slice of its content. Outside every
        // section the walk is linear and the position is the absolute one.
        // Copy the section out so the renders below can borrow the clip
        // mutably (a `LoopSection` is tiny and Copy).
        let Some(sec) = self
            .sections
            .iter()
            .copied()
            .find(|s| position >= s.start && position < s.end)
        else {
            self.render_span(position, out);
            return;
        };
        // A clip starting at or after the section's end never sounds while the
        // section loops; its content resumes with the later linear walk.
        if self.start >= sec.end {
            return;
        }
        // Slice pass: the clip's own content at the sweep position.
        self.render_span(position, out);
        // Fold pass: content past the section's end maps back to the section's
        // head (the re-based source start is `start - len`, content at walk
        // `d = position + len`). The fold zone is the window's overlap with
        // `[start - len, start + length - len)`, the section positions whose
        // walk `position + len` is still inside the clip; it covers clips that
        // start before the section too, and it **overwrites** the slice (the
        // two are alternatives for the same section positions, never summed) so
        // the wrap is continuous regardless of where the clip starts.
        let len = sec.end - sec.start;
        let clip_end = self.start.saturating_add(self.length);
        // When a clip extends at least a full section past `sec.end`, folding
        // its overhang would overwrite 100% of `[sec.start, sec.end)` with
        // the *next* section (e.g., playing bars 3-4 when looping bars 1-2).
        // Skip overhang folding in that case so the looped section plays its
        // own slice.
        if clip_end >= sec.end.saturating_add(len) {
            return;
        }
        // Also within the section and inside the clip's overhang: the span
        // needs `position + len >= start` (implied by the lower bound below)
        // and `position + len < start + length` (the upper bound, via
        // `start + length - len`).
        let low = position.max(sec.start).max(self.start.saturating_sub(len));
        let high = position
            .saturating_add(frames as u64)
            .min(sec.end)
            .min(clip_end.saturating_sub(len));
        if low >= high {
            return;
        }
        let out_first = (low - position) as usize * CHANNELS;
        let n = (high - low) as usize;
        let clip_offset = (low + len) - self.start;
        let src_first = self.source_offset + clip_offset;
        let span = &mut out[out_first..out_first + n * CHANNELS];
        if self.source.read_frames(src_first, n, span).is_err() {
            span.fill(0.0);
            return;
        }
        self.apply_gain_and_fade(clip_offset, span);
    }
}

impl ClipLine {
    /// Applies stereo channel gains (track × bus, pan, mute) and any linear
    /// clip fade-in over `span` starting at `clip_offset` frames into the clip.
    fn apply_gain_and_fade(&self, clip_offset: u64, span: &mut [f32]) {
        let frames = span.len() / CHANNELS;
        if self.fade_in_frames == 0 && self.gain_l == 1.0 && self.gain_r == 1.0 {
            return;
        }
        for f in 0..frames {
            let pos_in_clip = clip_offset.saturating_add(f as u64);
            let fade = if self.fade_in_frames > 0 && pos_in_clip < self.fade_in_frames {
                pos_in_clip as f32 / self.fade_in_frames as f32
            } else {
                1.0
            };
            span[f * CHANNELS] *= self.gain_l * fade;
            span[f * CHANNELS + 1] *= self.gain_r * fade;
        }
    }

    /// Renders the clip's content at its absolute position for window
    /// `[position, position + out.len() / CHANNELS)`, scaled by the gain.
    /// The window's overlap with the clip is walked in sub-spans so the muted
    /// (newer-clip-covered) ranges stay silent while everything else reads the
    /// source: a covered band never cuts an uncovered one.
    fn render_span(&mut self, position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        // Overlap of the window [position, position+frames) with the clip
        // [start, start+length); nothing outside renders.
        let a = position.max(self.start);
        let b = position
            .saturating_add(frames as u64)
            .min(self.start.saturating_add(self.length));
        if a >= b {
            return;
        }
        let mut w = a;
        while w < b {
            // A window band inside a muted interval is the newer take's ground:
            // skip it (the caller already filled `out` with silence).
            let mut mute_end = None;
            for &(ms, me) in &self.muted {
                if w >= ms && w < me {
                    mute_end = Some(me.min(b));
                    break;
                }
            }
            if let Some(end) = mute_end {
                w = end;
                continue;
            }
            // Draw the run of unmuted frames up to the next muted interval
            // (or the window end).
            let mut seg_end = b;
            for &(ms, _) in &self.muted {
                if ms > w && ms < seg_end {
                    seg_end = ms;
                }
            }
            let out_first = (w - position) as usize * CHANNELS;
            let n = (seg_end - w) as usize;
            let clip_offset = w - self.start;
            let src_first = self.source_offset.saturating_add(clip_offset);
            let span = &mut out[out_first..out_first + n * CHANNELS];
            if self.source.read_frames(src_first, n, span).is_err() {
                // A source read failure mid-session (e.g. the file vanished)
                // leaves the band silent instead of aborting the session.
                span.fill(0.0);
            } else {
                self.apply_gain_and_fade(clip_offset, span);
            }
            w = seg_end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{constant24, ramp_wav, temp_dir};

    #[test]
    fn clip_line_renders_gain_scaled_content_at_its_position_only() {
        let dir = temp_dir("line");
        let path = constant24(&dir, "tone.wav", 48000, 0.25);
        let mut line = ClipLine {
            source: WavSource::open(&path).unwrap(),
            start: 100,
            length: 50,
            source_offset: 0,
            gain_l: 0.5,
            gain_r: 0.5,
            fade_in_frames: 0,
            sections: vec![],
            muted: vec![],
        };
        // Window [50, 250): clip covers timeline [100, 150), which lands on
        // out frames [50, 100).
        let mut out = vec![0.0f32; 200 * 2];
        line.render(50, &mut out);
        for f in 0..200 {
            let expected = if (50..100).contains(&f) { 0.125 } else { 0.0 };
            assert!(
                (out[f * 2] - expected).abs() < 1e-5 && (out[f * 2 + 1] - expected).abs() < 1e-5,
                "frame {f}: got {}, want {expected}",
                out[f * 2]
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_line_source_offset_shifts_the_played_content() {
        let dir = temp_dir("offset");
        // Constant 0.25 source; offset 1000 starts the clip mid-source.
        let path = constant24(&dir, "tone.wav", 48000, 0.25);
        let mut line = ClipLine {
            source: WavSource::open(&path).unwrap(),
            start: 0,
            length: 500,
            source_offset: 1000,
            gain_l: 1.0,
            gain_r: 1.0,
            fade_in_frames: 0,
            sections: vec![],
            muted: vec![],
        };
        let mut out = vec![0.0f32; 500 * 2];
        line.render(0, &mut out);
        assert!(
            out.iter().all(|s| (s - 0.25).abs() < 1e-5),
            "content must come from the offset span"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_line_mutes_the_covered_band_and_keeps_the_rest() {
        let dir = temp_dir("muted");
        let path = constant24(&dir, "tone.wav", 12000, 0.25);
        let mut line = ClipLine {
            source: WavSource::open(&path).unwrap(),
            start: 0,
            length: 12000,
            source_offset: 0,
            gain_l: 1.0,
            gain_r: 1.0,
            fade_in_frames: 0,
            sections: vec![],
            muted: vec![(0, 6000)],
        };
        let mut out = vec![0.0f32; 12000 * 2];
        line.render(0, &mut out);
        for f in 0..6000 {
            assert_eq!(out[f * 2], 0.0, "covered band must be silent");
        }
        for f in 6000..12000 {
            assert!(
                (out[f * 2] - 0.25).abs() < 1e-6,
                "the unmuted tail must keep the content, got {} at {f}",
                out[f * 2]
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_line_folds_a_crossing_clip_continuous_across_the_seam() {
        let dir = temp_dir("foldline");
        // 12000-frame ramp; clip at 23000 for 12000 frames crosses the
        // section end 24000: slice [23000, 24000) = source 0..1000, tail
        // [0, 11000) = source 1000..12000, gap [11000, 23000) silent.
        let path = dir.join("ramp.wav");
        ramp_wav(&path, 12000, 12000, 1.0);
        let mut line = ClipLine {
            source: WavSource::open(&path).unwrap(),
            start: 23000,
            length: 12000,
            source_offset: 0,
            gain_l: 1.0,
            gain_r: 1.0,
            fade_in_frames: 0,
            sections: vec![LoopSection {
                start: 0,
                end: 24000,
                passes: None,
            }],
            muted: vec![],
        };

        // Slice content at fast positions: window 23500..24000 is source
        // 500..1000.
        let mut out = vec![0.0f32; 500 * 2];
        line.render(23500, &mut out);
        for f in 0..500 {
            let want = (f + 500) as f32 / 12000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4 && (out[f * 2 + 1] - want).abs() < 1e-4,
                "slice frame {f}: {} vs {want}",
                out[f * 2]
            );
        }

        // Folded tail content at early folded positions: window 50..550 is
        // source 1050..1550 (the clip's tail past the section end, folded
        // back by one section length).
        out.fill(0.0);
        line.render(50, &mut out);
        for f in 0..500 {
            let want = (f + 1050) as f32 / 12000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "tail frame {f}: {} vs {want}",
                out[f * 2]
            );
        }

        // The gap between the tail and the slice renders silent.
        out.fill(0.0);
        line.render(12000, &mut out);
        assert!(
            out.iter().all(|s| s.abs() < 1e-6),
            "the gap must stay silent"
        );

        // Across the seam itself the source continues: slice 23950..24000
        // (source 950..1000) followed by folded 0..50 (source 1000..1050).
        let mut a = vec![0.0f32; 50 * 2];
        let mut b = vec![0.0f32; 50 * 2];
        line.render(23950, &mut a);
        line.render(0, &mut b);
        let mut joined = vec![0.0f32; 100 * 2];
        joined[..50 * 2].copy_from_slice(&a);
        joined[50 * 2..].copy_from_slice(&b);
        for f in 0..100 {
            let want = (f + 950) as f32 / 12000.0;
            assert!(
                (joined[f * 2] - want).abs() < 1e-4,
                "seam frame {f}: {} vs {want}",
                joined[f * 2]
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_line_starting_at_or_after_the_section_end_never_sounds_in_the_loop() {
        let dir = temp_dir("foldbeyond");
        ramp_wav(&dir.join("ramp.wav"), 12000, 12000, 0.5);
        let mut line = ClipLine {
            source: WavSource::open(&dir.join("ramp.wav")).unwrap(),
            start: 30000,
            length: 12000,
            source_offset: 0,
            gain_l: 1.0,
            gain_r: 1.0,
            fade_in_frames: 0,
            sections: vec![LoopSection {
                start: 0,
                end: 24000,
                passes: None,
            }],
            muted: vec![],
        };
        // No folded position inside [0, 24000) may sound: the clip starts at
        // or after the section end and its content only ever plays linearly
        // after the section finishes.
        for position in [0u64, 20000, 23000, 23990] {
            let mut out = vec![0.0f32; 100 * 2];
            line.render(position, &mut out);
            assert!(
                out.iter().all(|s| s.abs() < 1e-6),
                "position {position} must stay silent"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_starting_before_the_section_folds_its_overhang_across_the_wrap() {
        let dir = temp_dir("foldbefore");
        // Section [1000, 6000) forever. Clip starts at 0 (before the section
        // start) for 8000 frames, crossing the section end 6000: the wrap must
        // stay continuous — overhang content 6000..8000 folds back onto the
        // section head [1000, 3000) and the clip's earlier slice plays linearly
        // afterwards, never double-rendered.
        ramp_wav(&dir.join("ramp.wav"), 8000, 8000, 1.0);
        let mut line = ClipLine {
            source: WavSource::open(&dir.join("ramp.wav")).unwrap(),
            start: 0,
            length: 8000,
            source_offset: 0,
            gain_l: 1.0,
            gain_r: 1.0,
            fade_in_frames: 0,
            sections: vec![LoopSection {
                start: 1000,
                end: 6000,
                passes: None,
            }],
            muted: vec![],
        };

        // Right after the wrap (folded position 1000, following section end
        // 5999) the content must be the overhang tail: source 6000, contiguous
        // with source 5999 at section end.
        let mut out = vec![0.0f32; 100 * 2];
        line.render(1000, &mut out);
        for f in 0..100 {
            let want = (f + 6000) as f32 / 8000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "tail frame {f}: {} vs {want}",
                out[f * 2]
            );
        }

        // The overhang ends at folded position 3000 (content 8000); afterwards
        // the clip's linear content resumes at source 3000.
        out.fill(0.0);
        line.render(3000, &mut out);
        for f in 0..100 {
            let want = (f + 3000) as f32 / 8000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "slice frame {f}: {} vs {want}",
                out[f * 2]
            );
        }
        line.render(1500, &mut out);
        for f in 0..100 {
            let want = (f + 6500) as f32 / 8000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "overhang frame {f}: {} vs {want}",
                out[f * 2]
            );
        }

        // Across the seam the source continues: slice 5999..6000 then folded
        // 0..N (source 6000..).
        let mut a = vec![0.0f32; 2];
        let mut b = vec![0.0f32; 10 * 2];
        line.render(5999, &mut a);
        line.render(1000, &mut b);
        assert!(
            (a[0] - 5999.0 / 8000.0).abs() < 1e-4,
            "slice 5999: {}",
            a[0]
        );
        for f in 0..10 {
            let want = (f + 6000) as f32 / 8000.0;
            assert!(
                (b[f * 2] - want).abs() < 1e-4,
                "fold 1000+f: {} vs {want}",
                b[f * 2]
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_spanning_two_sections_plays_the_looped_section_not_the_following_section() {
        let dir = temp_dir("longclip");
        // 4-bar clip [0, 8000) under a 2-bar loop [0, 4000): must play frames
        // 0..4000 (bars 1-2), not overwrite them with frames 4000..8000 (bars 3-4).
        ramp_wav(&dir.join("ramp.wav"), 8000, 8000, 1.0);
        let mut line = ClipLine {
            source: WavSource::open(&dir.join("ramp.wav")).unwrap(),
            start: 0,
            length: 8000,
            source_offset: 0,
            gain_l: 1.0,
            gain_r: 1.0,
            fade_in_frames: 0,
            sections: vec![LoopSection {
                start: 0,
                end: 4000,
                passes: None,
            }],
            muted: vec![],
        };
        let mut out = vec![0.0f32; 100 * 2];
        line.render(0, &mut out);
        for f in 0..100 {
            let want = f as f32 / 8000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "frame {f}: got {}, want {want}",
                out[f * 2]
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_line_applies_stereo_pan_and_linear_fade_in() {
        let dir = temp_dir("panfade");
        let path = constant24(&dir, "tone.wav", 400, 1.0);
        let mut line = ClipLine {
            source: WavSource::open(&path).unwrap(),
            start: 0,
            length: 400,
            source_offset: 0,
            gain_l: 0.8,
            gain_r: 0.4,
            fade_in_frames: 100,
            sections: vec![],
            muted: vec![],
        };
        let mut out = vec![0.0f32; 200 * 2];
        line.render(0, &mut out);
        assert!(
            out[0].abs() < 1e-5 && out[1].abs() < 1e-5,
            "frame 0 starts at 0"
        );
        assert!((out[50 * 2] - 0.4).abs() < 1e-3, "mid-fade L");
        assert!((out[50 * 2 + 1] - 0.2).abs() < 1e-3, "mid-fade R");
        assert!((out[150 * 2] - 0.8).abs() < 1e-3, "post-fade L");
        assert!((out[150 * 2 + 1] - 0.4).abs() < 1e-3, "post-fade R");
        std::fs::remove_dir_all(&dir).ok();
    }
}
