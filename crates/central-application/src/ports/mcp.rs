use std::fmt;
use std::sync::Arc;

use central_domain::{AttemptId, PlanHash, RunId, TaskId};
use serde::{Deserialize, Serialize};

use crate::contracts::{AppError, McpEndpoint};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpLeaseRole {
    LeaderDiscuss {
        run_id: RunId,
        turn_seq: u64,
        allow_consult: bool,
    },
    LeaderPlan {
        run_id: RunId,
        turn_seq: u64,
        revise: bool,
        allow_consult: bool,
    },
    Worker {
        run_id: RunId,
        attempt_id: AttemptId,
    },
    Verifier {
        run_id: RunId,
        task_id: TaskId,
        attempt_id: AttemptId,
        worker_thread: String,
    },
}

impl McpLeaseRole {
    pub fn run_id(&self) -> RunId {
        match self {
            Self::LeaderDiscuss { run_id, .. }
            | Self::LeaderPlan { run_id, .. }
            | Self::Worker { run_id, .. }
            | Self::Verifier { run_id, .. } => *run_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpLeaseHandle {
    pub lease_id: String,
    pub endpoint: McpEndpoint,
    pub role: McpLeaseRole,
}

pub type McpLease = McpLeaseHandle;

pub trait McpBridgeHost: Send + Sync {
    fn mint_lease(&self, role: McpLeaseRole) -> Result<McpLeaseHandle, AppError>;
    fn attach_turn(&self, lease_id: &str, turn_id: &str);
    fn detach_turn(&self, lease_id: &str, turn_id: &str);
    fn revoke_lease(&self, lease_id: &str);
    fn revoke_run(&self, run_id: RunId);

    fn bind_attempt(&self, _lease_id: &str, _attempt_id: AttemptId) {}

    fn revoke_attempt(&self, _attempt_id: AttemptId) {}

    fn proposal_committed(&self, _lease_id: &str) -> Option<PlanHash> {
        None
    }

    fn proposal_committed_for_attempt(&self, _attempt_id: AttemptId) -> Option<PlanHash> {
        None
    }
}

pub struct McpLeaseGuard {
    host: Arc<dyn McpBridgeHost>,
    lease: McpLeaseHandle,
    attached_turn: Option<String>,
    released: bool,
}

impl fmt::Debug for McpLeaseGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpLeaseGuard")
            .field("lease", &self.lease)
            .field("attached_turn", &self.attached_turn)
            .field("released", &self.released)
            .finish()
    }
}

impl McpLeaseGuard {
    pub fn new(host: Arc<dyn McpBridgeHost>, lease: McpLeaseHandle) -> Self {
        Self {
            host,
            lease,
            attached_turn: None,
            released: false,
        }
    }

    pub fn lease(&self) -> &McpLeaseHandle {
        &self.lease
    }

    pub fn lease_id(&self) -> &str {
        &self.lease.lease_id
    }

    pub fn endpoint(&self) -> &McpEndpoint {
        &self.lease.endpoint
    }

    pub fn role(&self) -> &McpLeaseRole {
        &self.lease.role
    }

    pub fn attach(&mut self, turn_id: impl Into<String>) {
        let turn_id = turn_id.into();
        if let Some(prev) = self.attached_turn.take() {
            if prev != turn_id {
                self.host.detach_turn(&self.lease.lease_id, &prev);
            }
        }
        self.host.attach_turn(&self.lease.lease_id, &turn_id);
        self.attached_turn = Some(turn_id);
    }

    pub fn detach(&mut self) {
        if let Some(turn_id) = self.attached_turn.take() {
            self.host.detach_turn(&self.lease.lease_id, &turn_id);
        }
    }

    pub fn proposal_committed(&self) -> Option<PlanHash> {
        self.host.proposal_committed(&self.lease.lease_id)
    }

    pub fn release(mut self) {
        self.detach();
        if !self.released {
            self.host.revoke_lease(&self.lease.lease_id);
            self.released = true;
        }
    }
}

impl Drop for McpLeaseGuard {
    fn drop(&mut self) {
        if let Some(turn_id) = self.attached_turn.take() {
            self.host.detach_turn(&self.lease.lease_id, &turn_id);
        }
        if !self.released {
            self.host.revoke_lease(&self.lease.lease_id);
            self.released = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use central_domain::RunId;

    use super::{McpBridgeHost, McpLeaseGuard, McpLeaseHandle, McpLeaseRole};
    use crate::contracts::{AppError, McpEndpoint};

    #[derive(Default)]
    struct SpyHost {
        events: Mutex<Vec<String>>,
    }

    impl McpBridgeHost for SpyHost {
        fn mint_lease(&self, role: McpLeaseRole) -> Result<McpLeaseHandle, AppError> {
            self.events.lock().unwrap().push("mint".to_string());
            Ok(McpLeaseHandle {
                lease_id: "lease-1".to_string(),
                endpoint: McpEndpoint {
                    url: "http://127.0.0.1:9000/mcp/central".to_string(),
                    bearer_token: "secret-token-value".to_string(),
                    server_name: "central".to_string(),
                },
                role,
            })
        }

        fn attach_turn(&self, lease_id: &str, turn_id: &str) {
            self.events
                .lock()
                .unwrap()
                .push(format!("attach:{lease_id}:{turn_id}"));
        }

        fn detach_turn(&self, lease_id: &str, turn_id: &str) {
            self.events
                .lock()
                .unwrap()
                .push(format!("detach:{lease_id}:{turn_id}"));
        }

        fn revoke_lease(&self, lease_id: &str) {
            self.events
                .lock()
                .unwrap()
                .push(format!("revoke:{lease_id}"));
        }

        fn revoke_run(&self, run_id: RunId) {
            self.events
                .lock()
                .unwrap()
                .push(format!("revoke_run:{run_id}"));
        }
    }

    #[test]
    fn guard_drop_detaches_and_revokes_lease() {
        let host = Arc::new(SpyHost::default());
        let role = McpLeaseRole::LeaderDiscuss {
            run_id: RunId::from_u128(1),
            turn_seq: 1,
            allow_consult: false,
        };
        let lease = host.mint_lease(role).unwrap();
        {
            let mut guard = McpLeaseGuard::new(host.clone(), lease);
            guard.attach("turn-42");
            let dbg = format!("{guard:?}");
            assert!(!dbg.contains("secret-token-value"));
            assert!(dbg.contains("[redacted]"));
        }
        let events = host.events.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                "mint".to_string(),
                "attach:lease-1:turn-42".to_string(),
                "detach:lease-1:turn-42".to_string(),
                "revoke:lease-1".to_string(),
            ]
        );
    }

    #[test]
    fn guard_explicit_release_does_not_double_revoke() {
        let host = Arc::new(SpyHost::default());
        let lease = host
            .mint_lease(McpLeaseRole::Worker {
                run_id: RunId::from_u128(2),
                attempt_id: central_domain::AttemptId::from_u128(3),
            })
            .unwrap();
        let mut guard = McpLeaseGuard::new(host.clone(), lease);
        guard.attach("turn-7");
        guard.release();
        let events = host.events.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                "mint".to_string(),
                "attach:lease-1:turn-7".to_string(),
                "detach:lease-1:turn-7".to_string(),
                "revoke:lease-1".to_string(),
            ]
        );
    }
}
