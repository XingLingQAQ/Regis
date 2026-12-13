use crate::{AppError, AppResult};
use regis_mcp::{HttpShutdown, McpServer, StreamableHttpServer};
use std::{
    sync::Arc,
    thread::{self, JoinHandle},
};

pub struct HttpService {
    shutdown: HttpShutdown,
    worker: Option<JoinHandle<regis_mcp::McpResult<()>>>,
    pub address: std::net::SocketAddr,
    pub endpoint: String,
    pub token: String,
}

impl HttpService {
    pub fn start(server: Arc<McpServer>) -> AppResult<Self> {
        let transport =
            StreamableHttpServer::bind(server, std::net::SocketAddr::from(([127, 0, 0, 1], 0)))?;
        let address = transport.local_addr()?;
        let endpoint = transport.endpoint();
        let token = transport.bearer_token().into();
        let shutdown = transport.shutdown_handle();
        let worker = thread::Builder::new()
            .name("regis-mcp-http".into())
            .spawn(move || transport.run())?;
        Ok(Self {
            shutdown,
            worker: Some(worker),
            address,
            endpoint,
            token,
        })
    }
    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn stop(&mut self) -> AppResult<()> {
        if let Some(worker) = self.worker.take() {
            self.shutdown.stop()?;
            worker
                .join()
                .map_err(|_| AppError::Operation("MCP HTTP worker panicked".into()))??;
        }
        Ok(())
    }
}
impl Drop for HttpService {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("MCP shutdown: {error}");
        }
    }
}
