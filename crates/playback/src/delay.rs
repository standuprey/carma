//! A [`PlaybackSource`] wrapper that shifts its content later on the session
//! timeline.
//!
//! A record take mixes the metronome click and every clip into one output
//! sink. The click line renders its count-off beats starting at session frame
//! 0, and capture begins only after that pre-roll. [`DelayedLine`] delays a
//! clip by the count-off length so its first frame lands exactly where the
//! take starts, instead of sounding under the count-off clicks.

use interfaces::{PlaybackSource, CHANNELS};

/// Plays `inner` starting `delay` frames into the session. Frames before
/// `delay` render silent; a render window crossing the delay boundary stays
/// silent up to it and then plays `inner` content from position
/// `position - delay`. Reads from `inner` never go negative: a window fully
/// inside the delay renders blank.
pub struct DelayedLine {
    inner: Box<dyn PlaybackSource + Send>,
    delay: u64,
}

impl DelayedLine {
    /// Wraps `inner` so its content starts `delay` frames into the session.
    pub fn new(inner: Box<dyn PlaybackSource + Send>, delay: u64) -> Self {
        Self { inner, delay }
    }
}

impl PlaybackSource for DelayedLine {
    fn render(&mut self, position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        let window_start = position;
        let window_end = position + frames as u64;
        // Entirely inside the pre-delay silence.
        if window_end <= self.delay {
            out.fill(0.0);
            return;
        }
        // Entirely after the delay begins: straight through.
        if window_start >= self.delay {
            self.inner.render(window_start - self.delay, out);
            return;
        }
        // Window straddles the delay boundary: silence up to it, then content
        // from the wrapped source's first frame.
        let inner_frames = (self.delay - window_start) as usize;
        out[..inner_frames * CHANNELS].fill(0.0);
        self.inner.render(0, &mut out[inner_frames * CHANNELS..]);
    }
}

#[cfg(test)]
mod test_util_local {
    use super::*;

    /// A line that emits a constant `1.0` on both channels at any position,
    /// for asserting where a delayed line's content begins and ends.
    struct ConstLine;

    impl PlaybackSource for ConstLine {
        fn render(&mut self, _position: u64, out: &mut [f32]) {
            out.fill(1.0);
        }
    }

    fn render_at(delay: u64, position: u64, frames: usize) -> Vec<f32> {
        let mut line = DelayedLine::new(Box::new(ConstLine), delay);
        let mut out = vec![0.0f32; frames * CHANNELS];
        line.render(position, &mut out);
        out
    }

    #[test]
    fn renders_silence_entirely_inside_the_delay() {
        let out = render_at(10, 0, 5);
        assert!(out.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn renders_content_entirely_after_the_delay() {
        // The wrapped source is asked for the window minus the delay, so its
        // first frame lands at the delay boundary, not at position 0.
        let out = render_at(10, 12, 3);
        assert_eq!(out[0], 1.0);
        assert_eq!(out.len() / CHANNELS, 3);
    }

    #[test]
    fn window_straddling_the_delay_boundary_is_silent_then_content() {
        // Window [8, 13): frames 8,9 silence; frames 10,11,12 = content 0,1,2.
        let out = render_at(10, 8, 5);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[CHANNELS], 0.0);
        assert_eq!(out[CHANNELS * 2], 1.0);
        assert_eq!(out[CHANNELS * 3], 1.0);
        assert_eq!(out[CHANNELS * 4], 1.0);
    }
}
