//! The person's own machines: which ones there are, how they come to be trusted, and the tailnet listener
//! (docs/cli-machines.md, "Trust"). Package T.

use crate::daemon::Daemon;
use crate::errors::CliError;
use crate::ops::Out;
use crate::store::Peer;
use serde_json::Value;
use std::sync::Arc;
use tokio::io::BufReader;
use tokio::net::unix::OwnedReadHalf;

impl Daemon {
    /// Starts what machines need when the daemon starts: the tailnet listener, only with `machines.enabled` and
    /// `machines.tailscale` on.
    pub fn start_machines(self: &Arc<Self>) {}

    /// A trusted machine by name, tailnet name (short or full) or ID. Errors: `not_set_up` (no bridgey setup here),
    /// `unknown_device`, `not_trusted`, `not_a_machine` (a phone or an app).
    pub fn machine(&self, _query: &str) -> Result<Peer, CliError> {
        Err(CliError::new("not_set_up", "not built yet"))
    }

    pub async fn op_machines(self: &Arc<Self>, _args: &Value) -> Result<Value, CliError> {
        Err(CliError::new("unsupported", "not built yet"))
    }

    pub async fn op_trust(self: &Arc<Self>, _args: &Value, _reader: &mut BufReader<OwnedReadHalf>, _out: &mut Out) -> Result<Value, CliError> {
        Err(CliError::new("unsupported", "not built yet"))
    }
}
