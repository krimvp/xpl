//! Port of `packages/indexer/src/languages/python.ts`. Not ported yet.

pub mod annotations;
pub mod ast;
pub mod classify;
pub mod exprs;
pub mod extract;
pub mod modules;
pub mod scope;
pub mod shapes;

/// Placeholder until this pack is ported: replace it with the pack (`pub static PYTHON_PACK: ... = ...;`).
/// `languages/mod.rs` lists this name already.
pub static PYTHON_PACK: super::NotPorted = super::NotPorted("python");
