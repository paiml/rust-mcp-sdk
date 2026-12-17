//! The one rule deciding whether a caller may run a tool.
//!
//! Direct calls, task-augmented calls and workflow steps all ask here, so a tool
//! cannot be reached by a route that forgot to check.

// Why: this is a `pub(crate) mod`, so `pub(crate)` on its items is correct but
// clippy's nursery `redundant_pub_crate` flags it. Same resolution as
// `streamable_http_server/ingress_auth.rs`.
#![allow(clippy::redundant_pub_crate)]

use super::traits::{AuthContext, AuthProvider, ToolAuthorizer};
use crate::error::Result;
use std::sync::{Arc, OnceLock};

/// A server's tool-access rule: its auth provider and its tool authorizer.
#[derive(Clone, Default)]
pub(crate) struct ToolGate {
    provider: Option<Arc<dyn AuthProvider>>,
    authorizer: Option<Arc<dyn ToolAuthorizer>>,
}

impl std::fmt::Debug for ToolGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolGate")
            .field("provider", &self.provider.is_some())
            .field("authorizer", &self.authorizer.is_some())
            .finish()
    }
}

impl ToolGate {
    pub(crate) fn new(
        provider: Option<Arc<dyn AuthProvider>>,
        authorizer: Option<Arc<dyn ToolAuthorizer>>,
    ) -> Self {
        Self {
            provider,
            authorizer,
        }
    }

    /// May `caller` run `tool_name`?
    ///
    /// Without an identity the answer is no whenever something is configured
    /// that needs one: an authorizer, or a provider that requires auth.
    pub(crate) async fn allows(
        &self,
        caller: Option<&AuthContext>,
        tool_name: &str,
    ) -> Result<bool> {
        let allowed = match (caller, &self.authorizer) {
            (Some(caller), Some(authorizer)) => authorizer.can_access_tool(caller, tool_name).await,
            (Some(_), None) => Ok(true),
            (None, Some(_)) => Ok(false),
            (None, None) => Ok(!self.provider.as_ref().is_some_and(|p| p.is_required())),
        };
        // The name is the caller's text, so it is logged escaped (`?`).
        if matches!(allowed, Ok(true)) {
            tracing::debug!(target: "mcp.auth", check = "tool", decision = "granted", tool = ?tool_name);
        } else {
            tracing::info!(target: "mcp.auth", check = "tool", decision = "refused", tool = ?tool_name);
        }
        allowed
    }
}

/// A [`ToolGate`] handed out before the builder knows its final contents.
///
/// A workflow is registered on the builder, possibly BEFORE the provider or the
/// authorizer is, so it holds this cell and `build()` fills it.
#[derive(Clone, Debug, Default)]
pub(crate) struct PendingToolGate(Arc<OnceLock<ToolGate>>);

impl PendingToolGate {
    /// Fix the rule. Later calls are ignored: a server is built once.
    pub(crate) fn resolve(&self, gate: ToolGate) {
        let _ = self.0.set(gate);
    }

    /// [`ToolGate::allows`]; `false` while the rule is still unresolved.
    pub(crate) async fn allows(
        &self,
        caller: Option<&AuthContext>,
        tool_name: &str,
    ) -> Result<bool> {
        match self.0.get() {
            Some(gate) => gate.allows(caller, tool_name).await,
            None => Ok(false),
        }
    }
}
