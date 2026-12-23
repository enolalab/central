//! Keep previously recorded native bindings addressable during an ACP rollout.

use std::sync::Arc;

use async_trait::async_trait;
use central_application::contracts::{
    AppError, CancelObservation, Capabilities, DispatchError, ExecutionRef, ExternalAnswer,
    ExternalRequest, OpenSession, ReconcileEvidence, SendTurn, SessionRef, TurnRef,
};
use central_application::ports::AgentGateway;
use central_domain::{Observation, ResolvedProfile};

pub struct MigratingGateway {
    acp: Arc<dyn AgentGateway>,
    native: Arc<dyn AgentGateway>,
}

impl MigratingGateway {
    pub fn new(acp: Arc<dyn AgentGateway>, native: Arc<dyn AgentGateway>) -> Self {
        Self { acp, native }
    }

    fn route(&self, binding: &SessionRef) -> &dyn AgentGateway {
        if binding.instance_epoch.starts_with("acp-v1-") {
            &*self.acp
        } else {
            &*self.native
        }
    }
}

#[async_trait]
impl AgentGateway for MigratingGateway {
    async fn capabilities(&self, profile: &ResolvedProfile) -> Result<Capabilities, AppError> {
        self.acp.capabilities(profile).await
    }

    async fn open(&self, request: OpenSession) -> Result<SessionRef, AppError> {
        let gateway = request
            .resume_from
            .as_ref()
            .map_or(&*self.acp, |binding| self.route(binding));
        gateway.open(request).await
    }

    async fn send(&self, request: SendTurn) -> Result<TurnRef, DispatchError> {
        self.route(&request.session).send(request).await
    }

    fn enable_reply_preview(&self, binding: &SessionRef) {
        self.route(binding).enable_reply_preview(binding);
    }

    fn reply_preview(&self, binding: &SessionRef) -> Option<String> {
        self.route(binding).reply_preview(binding)
    }

    fn reply_preview_snapshot(
        &self,
        binding: &SessionRef,
    ) -> Option<central_application::contracts::LeaderPreviewSnapshot> {
        self.route(binding).reply_preview_snapshot(binding)
    }

    async fn observe(&self, binding: &SessionRef) -> Result<Vec<Observation>, AppError> {
        self.route(binding).observe(binding).await
    }

    async fn answer(&self, answer: ExternalAnswer) -> Result<(), DispatchError> {
        self.route(&answer.key.session).answer(answer).await
    }

    async fn cancel(&self, target: &ExecutionRef) -> Result<CancelObservation, AppError> {
        self.route(&target.session).cancel(target).await
    }

    async fn reconcile(&self, target: &ExecutionRef) -> Result<ReconcileEvidence, AppError> {
        self.route(&target.session).reconcile(target).await
    }

    async fn drain_requests(&self, binding: &SessionRef) -> Result<Vec<ExternalRequest>, AppError> {
        self.route(binding).drain_requests(binding).await
    }
}
