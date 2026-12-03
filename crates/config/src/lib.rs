//! The project-file layer: `project.json` load/save, dot+index JSON-path
//! get/set with path validation, and `carma create` scaffolding. Path rules
//! follow the project's routing truth (`tempo[0].bpm`, `meter[0].numerator`,
//! `metronome.output.port`, ...): object keys separated by `.`, array elements
//! addressed with `[index]`.
//!
//! Broken down into three modules: `file` (the `FileConfig` document and the
//! one-shot `get_value`/`set_value` commands behind `carma config get|set`),
//! `path` (strict path parsing, navigation and bounded mutation) and
//! `project` (`carma create` scaffolding: slug, base defaults, populated
//! ports).

#![forbid(unsafe_code)]

mod file;
mod metronome;
mod path;
mod project;

pub use file::{get_value, set_value, FileConfig};
pub use metronome::{MetronomeConfig, ToneConfig};
pub use project::{create_project, slugify, CreateError, PortDirection, PortSpec};
