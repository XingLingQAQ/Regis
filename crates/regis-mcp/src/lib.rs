//! MCP protocol, local transports, and host-owned registry proposal approvals.
//!
//! Tools receive only RegReadBackend. The trusted host supplies a WritePipeline
//! to ApprovalHub after validating UI decisions; no MCP method can approve,
//! configure allowlists, clear audit logs, or call a backend write method.
//!
//! Backend read adapters must reject registry links rather than follow them.

#![deny(unsafe_code)]

pub mod approval;
pub mod audit;
pub mod error;
pub mod policy;
pub mod protocol;
mod random;
mod registry;
pub mod tools;
pub mod transport;

pub use approval::{ApprovalHub, ApprovalItem, ApprovalRequest, ItemDecision, ItemStatus};
pub use audit::{AuditLog, AuditStatus, McpAuditEntry, RotationConfig};
pub use error::{McpError, McpResult};
pub use policy::{
    ApprovalPolicy, BoundaryState, ClientConfigs, McpConfig, PolicyState, RuntimeContext,
    ToolConfig, client_configs,
};
pub use protocol::McpServer;
pub use tools::ToolDispatcher;
pub use transport::{HttpShutdown, StreamableHttpServer, run_stdio};
