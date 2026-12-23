//! `AgyGateway`: runs all Antigravity CLI (`agy`) sessions uniformly over
//! `AcpGateway` (`agy acp --disable-telemetry`), letting the harness govern
//! its own tool, network, and permission policy.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use central_application::contracts::{
    AppError, CancelObservation, Capabilities, DispatchError, ExecutionRef, ExternalAnswer,
    ExternalRequest, OpenSession, ProcessSpec, ReconcileEvidence, SendTurn, SessionRef, TurnRef,
};
use central_application::ports::{AgentGateway, ProcessSupervisor};
use central_domain::{Observation, ResolvedProfile};

use crate::acp::gateway::AcpGateway;
use crate::process::PipedSpawner;

use super::version::SUPPORTED_CLI_VERSION;

#[derive(Clone, Debug)]
pub struct AgyConfig {
    pub binary: String,
    pub cli_version: String,
    pub surveyed_models: Vec<String>,
    pub model_efforts: HashMap<String, Vec<String>>,
    pub sandbox: bool,
}

impl Default for AgyConfig {
    fn default() -> Self {
        Self {
            binary: "agy".into(),
            cli_version: SUPPORTED_CLI_VERSION.into(),
            surveyed_models: Vec::new(),
            model_efforts: HashMap::new(),
            sandbox: false,
        }
    }
}

pub struct AgyGateway {
    acp: AcpGateway,
}

impl AgyGateway {
    pub fn new(
        config: AgyConfig,
        supervisor: Arc<dyn ProcessSupervisor>,
        spawner: Arc<dyn PipedSpawner>,
    ) -> Self {
        let mut args = vec!["acp".into(), "--disable-telemetry".into()];
        if config.sandbox {
            args.push("--sandbox".into());
        }
        let acp = AcpGateway::new(
            "agy".into(),
            ProcessSpec {
                program: config.binary,
                args,
                working_dir: None,
                env: Vec::new(),
            },
            config.surveyed_models,
            supervisor,
            spawner,
        );
        Self { acp }
    }
}

#[async_trait]
impl AgentGateway for AgyGateway {
    async fn capabilities(&self, profile: &ResolvedProfile) -> Result<Capabilities, AppError> {
        self.acp.capabilities(profile).await
    }

    async fn open(&self, request: OpenSession) -> Result<SessionRef, AppError> {
        self.acp
            .open(OpenSession {
                workspace_read_only: false,
                ..request
            })
            .await
    }

    async fn send(&self, request: SendTurn) -> Result<TurnRef, DispatchError> {
        self.acp.send(request).await
    }

    fn enable_reply_preview(&self, session: &SessionRef) {
        self.acp.enable_reply_preview(session);
    }

    fn reply_preview(&self, session: &SessionRef) -> Option<String> {
        self.acp.reply_preview(session)
    }

    fn reply_preview_snapshot(
        &self,
        session: &SessionRef,
    ) -> Option<central_application::contracts::LeaderPreviewSnapshot> {
        self.acp.reply_preview_snapshot(session)
    }

    async fn observe(&self, session: &SessionRef) -> Result<Vec<Observation>, AppError> {
        self.acp.observe(session).await
    }

    async fn drain_requests(&self, session: &SessionRef) -> Result<Vec<ExternalRequest>, AppError> {
        self.acp.drain_requests(session).await
    }

    async fn answer(&self, answer: ExternalAnswer) -> Result<(), DispatchError> {
        self.acp.answer(answer).await
    }

    async fn cancel(&self, target: &ExecutionRef) -> Result<CancelObservation, AppError> {
        self.acp.cancel(target).await
    }

    async fn reconcile(&self, target: &ExecutionRef) -> Result<ReconcileEvidence, AppError> {
        self.acp.reconcile(target).await
    }
}
