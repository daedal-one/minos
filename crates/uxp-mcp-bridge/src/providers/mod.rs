//! Pluggable MCP tool providers backed by UXP seams.

pub mod cosmic;
pub mod craft;
pub mod fabric;
pub mod pim_comms;
pub mod sys;

use crate::policy::{ConsentTier, ToolDomain};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub domain: ToolDomain,
    pub consent_tier: ConsentTier,
    pub input_schema: Value,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("unknown tool '{0}'")]
    UnknownTool(String),
    #[error("invalid arguments: {0}")]
    InvalidArgs(String),
    #[error("uxp i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("backend unavailable: {0}")]
    Unavailable(String),
}

pub trait ToolProvider: Send + Sync {
    fn tools(&self) -> Vec<ToolSpec>;
    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError>;
}

pub struct ProviderRegistry {
    specs: Vec<ToolSpec>,
    by_tool: HashMap<String, (ToolSpec, Arc<dyn ToolProvider>)>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self {
            specs: Vec::new(),
            by_tool: HashMap::new(),
        }
    }

    pub fn register(&mut self, provider: Arc<dyn ToolProvider>) {
        for spec in provider.tools() {
            self.by_tool
                .insert(spec.name.clone(), (spec.clone(), Arc::clone(&provider)));
            self.specs.push(spec);
        }
    }

    pub fn list_tools(&self) -> &[ToolSpec] {
        &self.specs
    }

    pub fn lookup(&self, tool_name: &str) -> Option<(&ToolSpec, &Arc<dyn ToolProvider>)> {
        self.by_tool.get(tool_name).map(|(s, p)| (s, p))
    }
}
