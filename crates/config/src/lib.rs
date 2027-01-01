//! The project-file layer: `project.json` load/save, dot+index JSON-path
//! get/set with path validation, and `carma create` scaffolding. Path rules
//! follow the project's routing truth (`tempo[0].bpm`, `meter[0].numerator`,
//! `metronome.output.port`, ...): object keys separated by `.`, array elements
//! addressed with `[index]`.
//!
//! Broken down into four modules: `file` (the `FileConfig` document and the
//! one-shot `get_value`/`set_value` commands behind `carma config get|set`),
//! `path` (strict path parsing, navigation and bounded mutation),
//! `project` (`carma create` scaffolding: slug, base defaults, default
//! port aliases), `data` (the `~/.carma` data root with its `projects/` and
//! `instruments/` defaults) and `tracks` (typed readers for the track
//! surface: sources/tracks/buses/playback and audio-tick position
//! resolution).

#![forbid(unsafe_code)]

mod automation;
mod data;
mod file;
mod history;
pub mod library;
mod metronome;
mod midi;
mod path;
pub mod ports;
mod project;
mod source;
mod tracks;

pub use automation::{
    merge_automation_episode, AutomationConfig, ChannelAutomation, CurvePoint, EpisodeCurve,
    Interpolation,
};
pub use data::{
    audios_catalog_path, audios_dir, data_root, default_projects_dir, drafts_catalog_path,
    instruments_store_dir, library_root, plugins_catalog_path, plugins_dir, ports_catalog_path,
    soundbanks_catalog_path, sounds_catalog_path, sounds_dir, utc_date_now,
};
pub use file::{get_value, set_value, FileConfig};
pub use history::{
    check_redo_history, check_restore_history, check_undo_history, list_history, redo_history,
    restore_history, undo_history,
};
pub use metronome::{MetronomeConfig, ToneConfig};
pub use midi::{merge_midi_take, MidiTakeNote};
pub use ports::{
    bind_port, load_catalog, read_catalog, unbind_port, BindingDirection, PortBinding, PortCatalog,
};
pub use project::{create_project, slugify, CreateError};
pub use source::{
    append_audio_source, append_audio_source_and_clip, append_audio_take_clip, append_audio_track,
    append_midi_track, append_take_source, append_take_source_and_audio_clip, commit_bass_takes,
    dedup_id, get_project_source, list_bass_takes, list_project_sources, remove_project_source,
    with_project_lock, BassSlice, BassTake, TakeSource,
};
pub use tracks::{
    clip_extent_beats, BusConfig, ClipConfig, DocTiming, InstrumentConfig, LoopConfig,
    MidiClipConfig, MidiNote, PlaybackConfig, ResolvedSource, SourceConfig, TrackConfig, TrackKind,
};
