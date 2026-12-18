//! ```no_run
//! # use std::sync::Arc;
//! # use ink_agent::{acp::*, partner::*, viewer_mcp::*};
//! # async fn run(project: std::path::PathBuf, viewer: Arc<dyn ViewerController>) -> anyhow::Result<()> {
//! let (client, mut events) = AcpClient::launch(&AgentProvider::claude_code(), PermissionPolicy::project(&project)).await?;
//! let server = ViewerMcpServer::start(viewer).await?;
//! let mut partner = Partner::new(&project, session_mcp_servers(&server, &project, find_ink_cli().as_deref(), &[]));
//! partner.send(&client, "make this 2 mm thicker", None).await?;
//! while let Some(event) = events.recv().await {
//!     partner.apply(&event);
//! }
//! # Ok(()) }
//! ```

pub mod acp;
pub mod checks;
pub mod mass;
pub mod partner;
pub mod solve;
pub mod viewer_mcp;
