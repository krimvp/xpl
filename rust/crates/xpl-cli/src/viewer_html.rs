//! Port of `packages/cli/src/viewer-html.ts`.
//!
//! Where the viewer app (one self-contained HTML file) comes from:
//!
//!   1. `$XPL_VIEWER_HTML`, when set (an override for viewer development and tests);
//!   2. the page inside the binary (`embedded::viewer_html`, put there by the build).
//!
//! TypeScript looks for the page in three places next to its own files (`viewerHtmlCandidates`,
//! `findViewerHtml`). The binary carries the page, so those two functions have no port.

use std::borrow::Cow;

use crate::context::Env;
use crate::embedded;
use crate::errors::{CliError, CliResult};
use crate::fsutil::read_utf8;

/// The viewer HTML, or a `CliError` telling how to get one.
pub fn read_viewer_html(env: &Env) -> CliResult<Cow<'static, str>> {
    if let Some(path) = env.get("XPL_VIEWER_HTML").filter(|path| !path.is_empty()) {
        if std::fs::metadata(path).is_err() {
            return Err(CliError::new(format!(
                "XPL_VIEWER_HTML points to {path}, which does not exist"
            )));
        }
        return Ok(Cow::Owned(read_utf8(path)?));
    }
    match embedded::viewer_html() {
        Some(html) => Ok(Cow::Borrowed(html)),
        None => Err(CliError::new(
            "the viewer is unavailable: this xpl was built without the viewer page. Set XPL_VIEWER_HTML=<file>, or run `npm run build` in the xpl repository and build xpl again",
        )),
    }
}
