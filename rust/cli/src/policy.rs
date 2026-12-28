//! Which folders machines may use here (docs/cli-machines.md, "Folders"): the home folder and the folders added with
//! `bridgey allow`, never the blocked places. Package P.

use crate::config::Config;
use crate::errors::CliError;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// A path a machine may use: `rel` beneath `root`, an allowed folder with its links resolved. `rel` has no `..`, no
/// leading slash, and names no blocked place. It may not exist yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub root: PathBuf,
    pub rel: PathBuf,
}

impl Allowed {
    pub fn path(&self) -> PathBuf {
        self.root.join(&self.rel)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Policy {}

impl Policy {
    pub fn load(_config: &Config) -> Result<Policy, String> {
        Ok(Policy {})
    }

    /// `~/x`, `/abs/x`, or `x` (beneath the home folder), as the other machine wrote it. Errors: `path_blocked`,
    /// `path_not_allowed`, `usage`.
    pub fn resolve(&self, _text: &str, _access: Access) -> Result<Allowed, CliError> {
        Err(CliError::new("path_not_allowed", "not built yet"))
    }
}
