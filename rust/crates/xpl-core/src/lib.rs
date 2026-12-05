//! The core: the schema, anchors, graphs, validation, lint and patches, with no filesystem, process, clock or
//! network access. It is a port of `@xpl/core` (`packages/core`, which the viewer still uses), one module per
//! TypeScript source file.
//!
//! Like `index.ts`, the crate root re-exports what the modules export: `xpl_core::hash_text`,
//! `xpl_core::IndexModel`. `util` is the exception, as in TypeScript: name it (`xpl_core::util::cmp`).

use std::fmt;

pub mod analysis;
pub mod anchors;
pub mod apply;
pub mod attention;
pub mod bundle;
pub mod change;
pub mod collate;
pub mod constants;
pub mod feedback;
pub mod flow;
pub mod focus;
pub mod glob;
pub mod graph;
pub mod health;
pub mod ids;
pub mod implementations;
pub mod index_model;
pub mod index_pack;
pub mod jobs;
pub mod languages;
pub mod levels;
pub mod lint;
pub mod live;
pub mod model;
pub mod patch;
pub mod prune;
pub mod query;
pub mod readiness;
pub mod related_files;
pub mod review;
pub mod schema;
pub mod sequence;
pub mod source_files;
pub mod stubs;
pub mod text;
pub mod user_edits;
pub mod util;
pub mod validate;

// The order of `index.ts`. A module that is not ported yet exports nothing, which is what the `allow` is for;
// its name is here already so that the people porting it do not all have to edit this file.
#[allow(unused_imports)]
pub use {
    analysis::*, anchors::*, apply::*, attention::*, bundle::*, change::*, constants::*,
    feedback::*, flow::*, focus::*, glob::*, graph::*, health::*, ids::*, implementations::*,
    index_model::*, index_pack::*, jobs::*, languages::*, levels::*, lint::*, live::*, model::*,
    patch::*, prune::*, query::*, readiness::*, related_files::*, review::*, schema::*,
    sequence::*, source_files::*, stubs::*, text::*, user_edits::*, validate::*,
};

/// The error of `xpl-core`: what TypeScript throws as `new Error(message)` (PORTING.md, Decisions 6).
///
/// It carries the message and nothing else, because the message is what the user sees and what the two
/// implementations must agree on. `Display` prints the message alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub message: String,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Error {
        Error {
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
