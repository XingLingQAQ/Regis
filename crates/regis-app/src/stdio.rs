use crate::AppResult;
use regis_core::shield::Shield;
use regis_mcp::{AuditLog, McpConfig, McpServer, PolicyState, RotationConfig, ToolDispatcher};
use std::{io::Write, sync::Arc};

#[cfg(windows)]
pub mod pipe;

pub fn run(output: impl Write) -> AppResult<()> {
    run_read_only(output, false)
}

pub fn run_read_only(mut output: impl Write, read_only: bool) -> AppResult<()> {
    #[cfg(windows)]
    if !read_only && pipe::forward(&mut output)? {
        return Ok(());
    }
    #[cfg(not(windows))]
    let _ = read_only;
    let backend = crate::platform::system_backend()?;
    let sid = crate::platform::current_sid()?;
    let directory = crate::platform::data_directory(&std::env::current_exe()?)?
        .join(format!("stdio-{}", std::process::id()));
    let mut config = McpConfig {
        policy: regis_mcp::ApprovalPolicy::ReadOnly,
        ..Default::default()
    };
    #[cfg(windows)]
    {
        config.runtime.privilege = regis_backend::try_detect_privilege_level()?;
    }
    let dispatcher = Arc::new(ToolDispatcher::new(
        backend,
        sid,
        Arc::new(PolicyState::new(config)?),
        Shield::new(),
        Arc::new(AuditLog::open(directory, RotationConfig::default())?),
    ));
    let server = McpServer::from_dispatcher(dispatcher);
    regis_mcp::run_stdio(&server, std::io::stdin().lock(), output)?;
    Ok(())
}
