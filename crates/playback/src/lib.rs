//! Disk-backed WAV playback lines and the document→lines builder.
//!
//! The crate is split into thin modules:
//!
//! - [`automation`](automation) — beat-keyed gain/pan curves bound to the
//!   grid ([`Curve`]), the per-channel static-or-curve mix ([`ChannelMix`])
//!   and the per-frame wrapper ([`AutomationLine`]).
//! - [`wav`](wav) — [`WavSource`], the disk-backed 48 kHz WAV source.
//! - [`loop_region`](loop_region) — looping sections: [`LoopSection`],
//!   [`resolve_loops`], and the walk→section mapping used by both the
//!   renderer and the position report.
//! - [`clip`](clip) — [`ClipLine`], one clip placed on the session timeline.
//! - [`builder`](builder) — [`build_lines`], the document→lines builder.
//! - [`take`](take) — take-mode wrappers ([`FoldedLine`], [`TakeClipLine`])
//!   that fold the rendered bed, and the click, against the loop sections.
//!
//! Sessions never resample: a non-48 kHz source fails at plan time and the
//! error names `carma import` (media conversion lives in the `import` crate).

#![forbid(unsafe_code)]

mod automation;
mod builder;
mod clip;
mod loop_region;
mod take;
mod wav;

#[cfg(test)]
mod test_util;

pub use automation::{AutomationLine, ChannelMix, Curve};
pub use builder::{build_lines, BuiltLines};
pub use clip::ClipLine;
pub use loop_region::{active_section, fold_window, folded_position, resolve_loops, LoopSection};
pub use take::{FoldedLine, TakeClickLine, TakeClipLine};
pub use wav::WavSource;
