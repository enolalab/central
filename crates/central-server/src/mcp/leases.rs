use std::collections::HashMap;
use std::sync::Mutex;

use central_application::contracts::McpEndpoint;
use central_application::ports::{McpLeaseHandle, McpLeaseRole};
use central_domain::{AttemptId, PlanHash, RunId};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct LeaseSnapshot {
    pub lease_id: String,
    pub role: McpLeaseRole,
    pub attached_turn: Option<String>,
    pub tool_calls_used: u32,
    pub consults_used: u32,
    pub proposal_committed: Option<PlanHash>,
}

struct LeaseRecord {
    lease_id: String,
    token_hash: [u8; 32],
    role: McpLeaseRole,
    attempt_id: Option<AttemptId>,
    attached_turn: Option<String>,
    tool_calls_used: u32,
    consults_used: u32,
    proposal_committed: Option<PlanHash>,
}

impl LeaseRecord {
    fn snapshot(&self) -> LeaseSnapshot {
        LeaseSnapshot {
            lease_id: self.lease_id.clone(),
            role: self.role.clone(),
            attached_turn: self.attached_turn.clone(),
            tool_calls_used: self.tool_calls_used,
            consults_used: self.consults_used,
            proposal_committed: self.proposal_committed.clone(),
        }
    }
}

#[derive(Default)]
struct LeaseBookInner {
    leases: HashMap<String, LeaseRecord>,
    sessions: HashMap<String, String>,
}

#[derive(Default)]
pub struct LeaseBook {
    inner: Mutex<LeaseBookInner>,
}

fn sha256_bytes(value: &str) -> [u8; 32] {
    let digest = Sha256::digest(value.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn generate_32_byte_token_hex() -> String {
    // Two OS-CSPRNG UUIDv4 values yield 32 random bytes (256 bits) -> 64 hex chars.
    let first = Uuid::new_v4().as_u128();
    let second = Uuid::new_v4().as_u128();
    format!("{first:032x}{second:032x}")
}

impl LeaseBook {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mint(&self, role: McpLeaseRole, url: String) -> McpLeaseHandle {
        let lease_id = format!("lease-{}", Uuid::new_v4());
        let bearer_token = generate_32_byte_token_hex();
        let token_hash = sha256_bytes(&bearer_token);
        let initial_attempt = match &role {
            McpLeaseRole::Worker { attempt_id, .. }
            | McpLeaseRole::Verifier { attempt_id, .. } => Some(*attempt_id),
            McpLeaseRole::LeaderDiscuss { .. } | McpLeaseRole::LeaderPlan { .. } => None,
        };
        let record = LeaseRecord {
            lease_id: lease_id.clone(),
            token_hash,
            role: role.clone(),
            attempt_id: initial_attempt,
            attached_turn: None,
            tool_calls_used: 0,
            consults_used: 0,
            proposal_committed: None,
        };
        let mut guard = self.inner.lock().expect("lease book lock");
        guard.leases.insert(lease_id.clone(), record);
        McpLeaseHandle {
            lease_id,
            endpoint: McpEndpoint {
                url,
                bearer_token,
                server_name: "central".to_string(),
            },
            role,
        }
    }

    pub fn authenticate_token(&self, token: &str) -> Option<LeaseSnapshot> {
        if token.is_empty() {
            return None;
        }
        let presented = sha256_bytes(token);
        let guard = self.inner.lock().expect("lease book lock");
        let mut matched: Option<LeaseSnapshot> = None;
        for record in guard.leases.values() {
            if constant_time_eq(&record.token_hash, &presented) {
                matched = Some(record.snapshot());
            }
        }
        matched
    }

    pub fn get(&self, lease_id: &str) -> Option<LeaseSnapshot> {
        let guard = self.inner.lock().expect("lease book lock");
        guard.leases.get(lease_id).map(LeaseRecord::snapshot)
    }

    pub fn attach_turn(&self, lease_id: &str, turn_id: &str) {
        let mut guard = self.inner.lock().expect("lease book lock");
        if let Some(record) = guard.leases.get_mut(lease_id) {
            record.attached_turn = Some(turn_id.to_string());
        }
    }

    pub fn detach_turn(&self, lease_id: &str, turn_id: &str) {
        let mut guard = self.inner.lock().expect("lease book lock");
        if let Some(record) = guard.leases.get_mut(lease_id) {
            if record.attached_turn.as_deref() == Some(turn_id) {
                record.attached_turn = None;
            }
        }
    }

    pub fn bind_attempt(&self, lease_id: &str, attempt_id: AttemptId) {
        let mut guard = self.inner.lock().expect("lease book lock");
        if let Some(record) = guard.leases.get_mut(lease_id) {
            record.attempt_id = Some(attempt_id);
        }
    }

    pub fn revoke_lease(&self, lease_id: &str) {
        let mut guard = self.inner.lock().expect("lease book lock");
        guard.leases.remove(lease_id);
        guard.sessions.retain(|_, owner| owner != lease_id);
    }

    pub fn revoke_attempt(&self, attempt_id: AttemptId) {
        let mut guard = self.inner.lock().expect("lease book lock");
        guard
            .leases
            .retain(|_, record| record.attempt_id != Some(attempt_id));
        let active_leases: std::collections::HashSet<String> =
            guard.leases.keys().cloned().collect();
        guard
            .sessions
            .retain(|_, owner| active_leases.contains(owner));
    }

    pub fn revoke_run(&self, run_id: RunId) {
        let mut guard = self.inner.lock().expect("lease book lock");
        guard
            .leases
            .retain(|_, record| record.role.run_id() != run_id);
        let active_leases: std::collections::HashSet<String> =
            guard.leases.keys().cloned().collect();
        guard
            .sessions
            .retain(|_, owner| active_leases.contains(owner));
    }

    pub fn revoke_all(&self) {
        let mut guard = self.inner.lock().expect("lease book lock");
        guard.leases.clear();
        guard.sessions.clear();
    }

    pub fn create_session(&self, lease_id: &str) -> Option<String> {
        let mut guard = self.inner.lock().expect("lease book lock");
        if !guard.leases.contains_key(lease_id) {
            return None;
        }
        let session_id = Uuid::new_v4().to_string();
        guard
            .sessions
            .insert(session_id.clone(), lease_id.to_string());
        Some(session_id)
    }

    pub fn validate_session(&self, session_id: &str, lease_id: &str) -> bool {
        let guard = self.inner.lock().expect("lease book lock");
        guard.sessions.get(session_id).map(String::as_str) == Some(lease_id)
    }

    pub fn delete_session(&self, session_id: &str, lease_id: &str) -> bool {
        let mut guard = self.inner.lock().expect("lease book lock");
        if guard.sessions.get(session_id).map(String::as_str) == Some(lease_id) {
            guard.sessions.remove(session_id);
            true
        } else {
            false
        }
    }

    pub fn increment_tool_call(&self, lease_id: &str) -> Option<u32> {
        let mut guard = self.inner.lock().expect("lease book lock");
        let record = guard.leases.get_mut(lease_id)?;
        record.tool_calls_used = record.tool_calls_used.saturating_add(1);
        Some(record.tool_calls_used)
    }

    pub fn try_reserve_consult(&self, lease_id: &str, max_per_turn: u32) -> Result<u32, u32> {
        let mut guard = self.inner.lock().expect("lease book lock");
        let Some(record) = guard.leases.get_mut(lease_id) else {
            return Err(0);
        };
        if record.consults_used >= max_per_turn {
            return Err(record.consults_used);
        }
        record.consults_used += 1;
        Ok(record.consults_used)
    }

    pub fn set_proposal_committed(&self, lease_id: &str, hash: PlanHash) {
        let mut guard = self.inner.lock().expect("lease book lock");
        if let Some(record) = guard.leases.get_mut(lease_id) {
            record.proposal_committed = Some(hash);
        }
    }

    pub fn proposal_committed(&self, lease_id: &str) -> Option<PlanHash> {
        let guard = self.inner.lock().expect("lease book lock");
        guard
            .leases
            .get(lease_id)
            .and_then(|record| record.proposal_committed.clone())
    }

    pub fn proposal_committed_for_attempt(&self, attempt_id: AttemptId) -> Option<PlanHash> {
        let guard = self.inner.lock().expect("lease book lock");
        guard
            .leases
            .values()
            .find(|record| record.attempt_id == Some(attempt_id))
            .and_then(|record| record.proposal_committed.clone())
    }
}
