//! Port of `packages/indexer/src/languages/go.ts`. Not ported yet.

pub mod build;
pub mod classify;
pub mod extract;
pub mod implements;
pub mod modules;
pub mod shapes;
pub mod signature;

/// Placeholder until this pack is ported: replace it with the pack (`pub static GO_PACK: ... = ...;`).
/// `languages/mod.rs` lists this name already.
pub static GO_PACK: super::NotPorted = super::NotPorted("go");
