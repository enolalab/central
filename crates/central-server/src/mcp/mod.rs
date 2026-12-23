pub mod guard;
pub mod handler;
pub mod leases;
pub mod protocol;
pub mod tools;

use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use central_application::contracts::AppError;
use central_application::ports::{McpBridgeHost, McpLeaseHandle, McpLeaseRole};
use central_domain::{AttemptId, PlanHash, RunId};

use leases::LeaseBook;

pub struct CentralMcpHost {
    expected_host: RwLock<Option<String>>,
    leases: Arc<LeaseBook>,
}

impl Default for CentralMcpHost {
    fn default() -> Self {
        Self::new_unbound()
    }
}

impl CentralMcpHost {
    pub fn new(addr: SocketAddr) -> Self {
        Self {
            expected_host: RwLock::new(Some(addr.to_string())),
            leases: Arc::new(LeaseBook::new()),
        }
    }

    pub fn new_unbound() -> Self {
        Self {
            expected_host: RwLock::new(None),
            leases: Arc::new(LeaseBook::new()),
        }
    }

    pub fn set_listen_addr(&self, addr: SocketAddr) {
        *self.expected_host.write().expect("host lock") = Some(addr.to_string());
    }

    pub fn expected_host(&self) -> Option<String> {
        self.expected_host.read().expect("host lock").clone()
    }

    pub fn endpoint_url(&self) -> Result<String, AppError> {
        let host = self.expected_host().ok_or_else(|| {
            AppError::Capability("internal MCP host is not bound to a listener".to_string())
        })?;
        Ok(format!("http://{host}/mcp/central"))
    }

    pub fn leases(&self) -> &LeaseBook {
        &self.leases
    }

    pub fn revoke_all(&self) {
        self.leases.revoke_all();
    }
}

impl McpBridgeHost for CentralMcpHost {
    fn mint_lease(&self, role: McpLeaseRole) -> Result<McpLeaseHandle, AppError> {
        let url = self.endpoint_url()?;
        Ok(self.leases.mint(role, url))
    }

    fn attach_turn(&self, lease_id: &str, turn_id: &str) {
        self.leases.attach_turn(lease_id, turn_id);
    }

    fn detach_turn(&self, lease_id: &str, turn_id: &str) {
        self.leases.detach_turn(lease_id, turn_id);
    }

    fn revoke_lease(&self, lease_id: &str) {
        self.leases.revoke_lease(lease_id);
    }

    fn revoke_run(&self, run_id: RunId) {
        self.leases.revoke_run(run_id);
    }

    fn bind_attempt(&self, lease_id: &str, attempt_id: AttemptId) {
        self.leases.bind_attempt(lease_id, attempt_id);
    }

    fn revoke_attempt(&self, attempt_id: AttemptId) {
        self.leases.revoke_attempt(attempt_id);
    }

    fn proposal_committed(&self, lease_id: &str) -> Option<PlanHash> {
        self.leases.proposal_committed(lease_id)
    }

    fn proposal_committed_for_attempt(&self, attempt_id: AttemptId) -> Option<PlanHash> {
        self.leases.proposal_committed_for_attempt(attempt_id)
    }
}
