//! Files between machines: `machine.request` and `machine.response`, and the batches of files they set up
//! (docs/cli-machines.md, "On the wire"). Package E.

use crate::daemon::Daemon;
use crate::errors::CliError;
use crate::ops::Out;
use crate::session::Handle;
use serde_json::Value;
use std::sync::Arc;
use tokio::io::BufReader;
use tokio::net::unix::OwnedReadHalf;

impl Daemon {
    pub fn on_machine_request(self: &Arc<Self>, _local_id: u64, _peer: &str, _handle: Handle, _payload: Option<Value>) {}

    pub fn on_machine_response(self: &Arc<Self>, _local_id: u64, _peer: &str, _payload: Option<Value>) {}

    pub async fn op_machine_send(self: &Arc<Self>, _args: &Value, _reader: &mut BufReader<OwnedReadHalf>, _out: &mut Out) -> Result<Value, CliError> {
        Err(CliError::new("unsupported", "not built yet"))
    }

    pub async fn op_machine_get(self: &Arc<Self>, _args: &Value, _reader: &mut BufReader<OwnedReadHalf>, _out: &mut Out) -> Result<Value, CliError> {
        Err(CliError::new("unsupported", "not built yet"))
    }

    pub async fn op_machine_ls(self: &Arc<Self>, _args: &Value) -> Result<Value, CliError> {
        Err(CliError::new("unsupported", "not built yet"))
    }
}
