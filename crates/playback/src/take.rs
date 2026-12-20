//! Take-mode wrappers that loop the rendered bed against the session's loop
//! sections.
//!
//! A record take mixes the metronome click and every clip into one output
//! sink. The click renders its count-off beats starting at session frame 0,
//! and capture begins only after that pre-roll. Unlike a playback session, a
//! take's clips used to play once at their absolute positions; now the bed is
//! folded against the document's enabled `playback.loops` regions exactly like
//! a playback session, so the loop stays audible under a long take.
//!
//! [`FoldedLine`] folds any line (the click) at the session position; the
//! click rides the same loop grid as the bed so it stays time-tight with the
//! loop's first beat. [`TakeClipLine`] additionally delays a clip by the
//! count-off pre-roll so its first frame lands where the take starts, then
//! folds — a clip must never sound under the count-off clicks.

use interfaces::{PlaybackSource, CHANNELS};

use crate::loop_region::{fold_window, LoopSection};

/// Renders `inner` at the session position folded against the loop sections,
/// like a [`crates::loop_region::folded_position`] walk: inside an active
/// section the position cycles `start..end`, linear walk otherwise. A render
/// window crossing a section's seam is split at the seam so the tail then the
/// head reach `inner` as contiguous sub-windows. Empty sections fold to
/// linear (identity).
pub struct FoldedLine {
    inner: Box<dyn PlaybackSource + Send>,
    sections: Vec<LoopSection>,
}

impl FoldedLine {
    /// Wraps `inner` so it folds against `sections` at the session position.
    pub fn new(inner: Box<dyn PlaybackSource + Send>, sections: Vec<LoopSection>) -> Self {
        Self { inner, sections }
    }
}

impl PlaybackSource for FoldedLine {
    fn remaining_tail(&self) -> u64 {
        self.inner.remaining_tail()
    }

    fn render(&mut self, position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        let window_end = position.saturating_add(frames as u64);
        let mut w = position;
        while w < window_end {
            let (fold, chunk_end) = fold_window(&self.sections, w, window_end);
            let c = (chunk_end - w) as usize;
            let out_first = (w - position) as usize * CHANNELS;
            let chunk = &mut out[out_first..out_first + c * CHANNELS];
            self.inner.render(fold.unwrap_or(w), chunk);
            w = chunk_end;
        }
    }
}

/// A take click line: renders `inner` linearly across the count-off pre-roll
/// (`position < delay`) so loop regions never fold the count-off itself, then
/// folds the musical position (`position - delay`) against `sections` and
/// renders `inner` at `delay + folded` so the click stays phase-locked to
/// [`TakeClipLine`].
pub struct TakeClickLine {
    inner: Box<dyn PlaybackSource + Send>,
    sections: Vec<LoopSection>,
    delay: u64,
}

impl TakeClickLine {
    pub fn new(
        inner: Box<dyn PlaybackSource + Send>,
        sections: Vec<LoopSection>,
        delay: u64,
    ) -> Self {
        Self {
            inner,
            sections,
            delay,
        }
    }
}

impl PlaybackSource for TakeClickLine {
    fn remaining_tail(&self) -> u64 {
        self.inner.remaining_tail()
    }

    fn render(&mut self, position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        let window_end = position.saturating_add(frames as u64);
        let mut w = position;
        while w < window_end {
            if w < self.delay {
                let b = window_end.min(self.delay);
                let out_first = (w - position) as usize * CHANNELS;
                let c = (b - w) as usize;
                self.inner
                    .render(w, &mut out[out_first..out_first + c * CHANNELS]);
                w = b;
                continue;
            }
            let musical = w - self.delay;
            let musical_end = window_end - self.delay;
            let (fold, chunk_musical_end) = fold_window(&self.sections, musical, musical_end);
            let c = (chunk_musical_end - musical) as usize;
            let out_first = (w - position) as usize * CHANNELS;
            let chunk = &mut out[out_first..out_first + c * CHANNELS];
            self.inner
                .render(self.delay.saturating_add(fold.unwrap_or(musical)), chunk);
            w = self.delay + chunk_musical_end;
        }
    }
}

/// A take clip: [`FoldedLine`] over a delay. Renders silence through the
/// count-off pre-roll (`position < delay`), then folds the musical position
/// (`position - delay`) against the loop sections so the first frame lands
/// exactly where the take starts and the bed wraps with the loop. A render
/// window straddling the delay boundary is silent up to it; empty sections
/// fold to linear (the pre-range delay plus the absolute walk).
pub struct TakeClipLine {
    inner: Box<dyn PlaybackSource + Send>,
    sections: Vec<LoopSection>,
    delay: u64,
}

impl TakeClipLine {
    /// Wraps a take clip: `delay` is the count-off pre-roll length (`recording_offset`),
    /// `sections` the loop regions to fold the bed against.
    pub fn new(
        inner: Box<dyn PlaybackSource + Send>,
        sections: Vec<LoopSection>,
        delay: u64,
    ) -> Self {
        Self {
            inner,
            sections,
            delay,
        }
    }
}

impl PlaybackSource for TakeClipLine {
    fn remaining_tail(&self) -> u64 {
        self.inner.remaining_tail()
    }

    fn render(&mut self, position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        let window_end = position.saturating_add(frames as u64);
        let mut w = position;
        while w < window_end {
            if w < self.delay {
                // Pre-delay silence.
                let b = window_end.min(self.delay);
                let out_first = (w - position) as usize * CHANNELS;
                let c = (b - w) as usize;
                out[out_first..out_first + c * CHANNELS].fill(0.0);
                w = b;
                continue;
            }
            // Musical position from the take start; fold against the sections.
            let musical = w - self.delay;
            let musical_end = window_end - self.delay;
            let (fold, chunk_musical_end) = fold_window(&self.sections, musical, musical_end);
            let c = (chunk_musical_end - musical) as usize;
            let out_first = (w - position) as usize * CHANNELS;
            let chunk = &mut out[out_first..out_first + c * CHANNELS];
            self.inner.render(fold.unwrap_or(musical), chunk);
            w = self.delay + chunk_musical_end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line that emits a constant DC value at any position.
    struct DcLine(f32);

    impl PlaybackSource for DcLine {
        fn render(&mut self, _position: u64, out: &mut [f32]) {
            out.fill(self.0);
        }
    }

    fn render_folded(position: u64, frames: usize, sections: Vec<LoopSection>) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * CHANNELS];
        FoldedLine::new(Box::new(DcLine(1.0)), sections).render(position, &mut out);
        out
    }

    fn render_take(
        position: u64,
        frames: usize,
        sections: Vec<LoopSection>,
        delay: u64,
    ) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * CHANNELS];
        TakeClipLine::new(Box::new(DcLine(1.0)), sections, delay).render(position, &mut out);
        out
    }

    fn sec(start: u64, end: u64) -> LoopSection {
        LoopSection {
            start,
            end,
            passes: None,
        }
    }

    #[test]
    fn take_clip_is_silent_through_the_delay_then_audible() {
        // Delay 10 frames, no sections: silent before 10, content after.
        let early = render_take(0, 8, vec![], 10);
        assert!(early.iter().all(|&s| s == 0.0));
        let at = render_take(10, 4, vec![], 10);
        assert!(at.iter().all(|&s| s == 1.0));
    }

    #[test]
    fn window_straddling_the_delay_boundary_is_silent_then_content() {
        // [8, 13) with delay 10: frames 8,9 silence; 10..12 content.
        let out = render_take(8, 5, vec![], 10);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[CHANNELS], 0.0);
        assert_eq!(out[CHANNELS * 2], 1.0);
    }

    #[test]
    fn take_clip_folds_the_delayed_position_inside_a_loop_section() {
        // Loop [0, 10) forever. Delay 4. At position 4 the musical pos is 0
        // (belongs the take start), and it cycles every 10 musical frames.
        let sections = vec![sec(0, 10)];
        // position 12 -> musical 8 (inside section) -> audible.
        let out = render_take(12, 2, sections.clone(), 4);
        assert!(out.iter().all(|&s| s == 1.0));
        // position 24 -> musical 20 -> folds to 10? wait 20 % 10 = 0 -> audible.
        let out2 = render_take(24, 2, sections.clone(), 4);
        assert!(out2.iter().all(|&s| s == 1.0));
    }

    #[test]
    fn take_clip_stays_linear_outside_sections() {
        // Sections none -> linear delayed walk; content from the delay on.
        let out = render_take(10, 3, vec![], 3);
        assert!(out.iter().all(|&s| s == 1.0));
    }

    #[test]
    fn folded_line_cycles_inside_a_section_and_stays_linear_outside() {
        // [0, 8) forever: position 9 folds to 1, still audible; a window
        // crossing the seam stays one contiguous folded block.
        let sections = vec![sec(0, 8)];
        // Window [6, 12): fold_window splits inside [0,8) and the wrapped
        // head [0,4) — both audible DC, so no silence anywhere.
        let out = render_folded(6, 6, sections);
        assert!(out.iter().all(|&s| s == 1.0));
    }

    #[test]
    fn take_click_line_stays_linear_during_count_off_then_folds_with_clips() {
        /// Emits the rendered position as its sample value so we can assert exact mapping.
        struct PosLine;
        impl PlaybackSource for PosLine {
            fn render(&mut self, position: u64, out: &mut [f32]) {
                for f in 0..(out.len() / CHANNELS) {
                    let v = (position + f as u64) as f32;
                    out[f * CHANNELS] = v;
                    out[f * CHANNELS + 1] = v;
                }
            }
        }
        // Delay (count-off) = 10, loop section [0, 6) forever (not a divisor of 10).
        let mut line = TakeClickLine::new(Box::new(PosLine), vec![sec(0, 6)], 10);
        // Window [4, 20) straddles count-off [4, 10) and musical [0, 10) -> folded [0..6, 0..4).
        let mut out = vec![0.0f32; 16 * CHANNELS];
        line.render(4, &mut out);
        let got: Vec<u64> = (0..16).map(|f| out[f * CHANNELS] as u64).collect();
        assert_eq!(
            got,
            vec![
                4, 5, 6, 7, 8, 9, // linear count-off, never folded
                10, 11, 12, 13, 14, 15, // musical lap 1 [0..6) -> delay + [0..6)
                10, 11, 12, 13, // musical lap 2 [0..4) -> delay + [0..4)
            ]
        );
    }
}
