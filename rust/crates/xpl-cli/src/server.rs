//! Port of `packages/cli/src/server.ts`. Not ported yet.

/// The running server of `xpl view` (`ViewServer` in server.ts: `url`, `host`, `port`, `explainerPath`,
/// `close()`). It is declared here, empty, so that `Io::on_server` has its type; whoever ports the server
/// gives it its fields.
#[derive(Debug)]
pub struct ViewServer {}
