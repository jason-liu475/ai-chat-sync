use serde::{Deserialize, Serialize};
use std::path::Path;
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub text: String,
    pub time: String,
}
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    // Keep the canonical field order used by the v1 JSON fingerprint.
    #[serde(default, skip_serializing)]
    pub session_id: String,
    pub messages: Vec<Message>,
    pub project: String,
    pub source: String,
    pub title: String,
    pub updated: String,
}
pub trait Sink {
    fn unchanged(&mut self, path: &Path, source: &str) -> anyhow::Result<bool>;
    fn unchanged_meta(
        &mut self,
        path: &Path,
        source: &str,
        _st: &std::fs::Metadata,
    ) -> anyhow::Result<bool> {
        self.unchanged(path, source)
    }
    fn unchanged_group(
        &mut self,
        _group: &str,
        _members: &[(&Path, &std::fs::Metadata)],
    ) -> anyhow::Result<bool> {
        Ok(false)
    }
    fn emit(&mut self, doc: Session) -> anyhow::Result<()>;
    fn warn(&mut self, message: &str);
}
pub mod archive;
pub mod config;
#[cfg(feature = "gui")]
pub mod gui;
pub mod i18n;
pub mod imports;
pub mod index;
pub mod local;
pub mod mcp;
pub mod reader;
mod recovery;
pub mod repository;
pub mod startup;
pub mod transport;
pub mod vault;
