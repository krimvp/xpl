//! The functions of `node:path` the CLI uses, on `&str`, with Node's results (PORTING.md, "The command
//! interface"): paths are printed and stored, so they keep the form xpl has always given them.
//!
//! `std::path` does not do: `Path::join` keeps `..` and `.`, there is no `relative`, and `resolve` in Node
//! is pure text (it never asks the file system). Paths in the CLI are `String`: they are printed, compared
//! and cut as text.
//!
//! They are the functions of `xpl_indexer::scip::node::path`: the POSIX flavour (`path.posix`), which on Windows
//! also reads `\` and drives (`C:/`) and writes `/`.

pub use xpl_indexer::scip::node::path::{
    basename, dirname, is_absolute, join, normalize, relative, SEP,
};

/// `path.resolve(base, path)`: `path` when it is absolute, else `path` under `base`; `.` and `..` are
/// resolved as text. `base` is absolute in every call the CLI makes (the working directory of the `Io`, the
/// root); a relative `base` goes under the working directory of the process, as in Node.
pub fn resolve(base: &str, path: &str) -> String {
    xpl_indexer::scip::node::path::resolve(&[base, path])
}
