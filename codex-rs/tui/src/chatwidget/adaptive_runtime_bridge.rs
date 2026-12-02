//! Live terminal-event bridge for the deterministic adaptive controller.

use super::*;
use crate::adaptive_budget::mechanical_validation_route;
use crate::adaptive_complexity::AdaptiveComplexityClass;
use crate::adaptive_complexity::AdaptiveImplementationPhase;
use crate::adaptive_complexity::implementation_floor;
use crate::adaptive_controller::AdaptiveControllerDecision;
use crate::adaptive_controller::AdaptiveControllerState;
use crate::adaptive_controller::reduce_adaptive_controller;
use crate::adaptive_controller::reduce_unfinished_authorized_turn;
use crate::adaptive_policy::AdaptiveClassification;
use crate::adaptive_policy::AdaptiveEffort;
use crate::adaptive_policy::AdaptiveFailureKind;
use crate::adaptive_policy::AdaptiveOutcome;
use crate::adaptive_policy::AdaptiveOutcomeSignal;
use crate::adaptive_policy::AdaptiveRoute;
use crate::adaptive_policy::classify_outcome;
use crate::adaptive_policy::stronger_route;
use crate::adaptive_worker::AdaptiveTaskKind;
use crate::adaptive_worker::AdaptiveWorkerRole;
use crate::chatwidget::adaptive_effort::AdaptivePendingAttempt;
use crate::chatwidget::adaptive_effort::AdaptivePendingDecision;
use crate::chatwidget::adaptive_effort::CODEXDD_NO_NATIVE_PROGRESS_TURN_LIMIT;

impl ChatWidget {
    pub(super) fn apply_adaptive_complexity_floor(
        &mut self,
        source_turn_id: &str,
        complexity_class: AdaptiveComplexityClass,
    ) {
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        let (Some(current_family), Some(current_effort)) = (
            self.adaptive_effort.current_family,
            self.adaptive_effort.current_effort,
        ) else {
            return;
        };

        let current_route = AdaptiveRoute {
            family: current_family,
            effort: current_effort,
        };
        let route = implementation_floor(complexity_class)
            .for_preference(self.adaptive_effort.starting_family);
        let decision = if route == current_route {
            AdaptivePendingDecision::ContinueSameRoute
        } else if route.family == current_route.family {
            AdaptivePendingDecision::EscalateEffort
        } else {
            AdaptivePendingDecision::EscalateModel
        };
        let next_attempt = self.adaptive_effort.attempt_number.saturating_add(1);

        self.adaptive_effort.complexity_class = Some(complexity_class);
        self.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::Implementation);
        self.adaptive_effort.current_family = Some(route.family);
        self.adaptive_effort.current_effort = Some(route.effort);
        self.adaptive_effort.attempt_number = next_attempt;
        self.adaptive_effort.unfinished_turn_pressure = 0;
        self.adaptive_effort.consecutive_no_native_progress_turns = 0;
        self.adaptive_effort.last_processed_terminal_turn_id = Some(source_turn_id.to_string());
        self.adaptive_effort.last_outcome = None;
        self.adaptive_effort.last_failure_kind = None;
        self.adaptive_effort.successor_admission = None;
        self.adaptive_effort.pending_attempt = Some(AdaptivePendingAttempt {
            thread_id,
            source_turn_id: source_turn_id.to_string(),
            decision,
            route,
            attempt_number: next_attempt,
            worker_context: self.adaptive_effort.worker_context.clone(),
        });
        self.save_adaptive_effort_for_current_thread();

        let model = route.family.model();
        if self.current_model() != model {
            self.app_event_tx
                .send(AppEvent::UpdateModel(model.to_string()));
        }
        let effort = reasoning_effort(route.effort);
        if self.effective_reasoning_effort() != Some(effort.clone()) {
            self.app_event_tx
                .send(AppEvent::UpdateReasoningEffort(Some(effort)));
        }
    }

    pub(super) fn apply_adaptive_implementation_phase(
        &mut self,
        source_turn_id: &str,
        phase: AdaptiveImplementationPhase,
    ) {
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        let Some(complexity_class) = self.adaptive_effort.complexity_class else {
            return;
        };
        let (Some(current_family), Some(current_effort)) = (
            self.adaptive_effort.current_family,
            self.adaptive_effort.current_effort,
        ) else {
            return;
        };
        let current_route = AdaptiveRoute {
            family: current_family,
            effort: current_effort,
        };
        let (route, decision) = match phase {
            AdaptiveImplementationPhase::MechanicalValidation => (
                mechanical_validation_route(self.adaptive_effort.budget_mode),
                AdaptivePendingDecision::EnterMechanicalValidation,
            ),
            AdaptiveImplementationPhase::Implementation => {
                let floor = implementation_floor(complexity_class)
                    .for_preference(self.adaptive_effort.starting_family);
                (
                    stronger_route(current_route, floor).unwrap_or(floor),
                    AdaptivePendingDecision::ResumeImplementation,
                )
            }
        };
        let next_attempt = self.adaptive_effort.attempt_number.saturating_add(1);

        self.adaptive_effort.implementation_phase = Some(phase);
        self.adaptive_effort.current_family = Some(route.family);
        self.adaptive_effort.current_effort = Some(route.effort);
        self.adaptive_effort.attempt_number = next_attempt;
        self.adaptive_effort.unfinished_turn_pressure = 0;
        self.adaptive_effort.consecutive_no_native_progress_turns = 0;
        self.adaptive_effort.last_processed_terminal_turn_id = Some(source_turn_id.to_string());
        self.adaptive_effort.last_outcome = None;
        self.adaptive_effort.last_failure_kind = None;
        self.adaptive_effort.successor_admission = None;
        self.adaptive_effort.pending_attempt = Some(AdaptivePendingAttempt {
            thread_id,
            source_turn_id: source_turn_id.to_string(),
            decision,
            route,
            attempt_number: next_attempt,
            worker_context: self.adaptive_effort.worker_context.clone(),
        });
        self.save_adaptive_effort_for_current_thread();

        let model = route.family.model();
        if self.current_model() != model {
            self.app_event_tx
                .send(AppEvent::UpdateModel(model.to_string()));
        }
        let effort = reasoning_effort(route.effort);
        if self.effective_reasoning_effort() != Some(effort.clone()) {
            self.app_event_tx
                .send(AppEvent::UpdateReasoningEffort(Some(effort)));
        }
    }

    pub(super) fn apply_adaptive_terminal_signal(
        &mut self,
        source_turn_id: &str,
        signal: AdaptiveOutcomeSignal,
    ) {
        self.apply_adaptive_terminal_classification(
            source_turn_id,
            signal,
            classify_outcome(signal),
        );
    }

    pub(super) fn apply_adaptive_unfinished_authorized_turn(
        &mut self,
        source_turn_id: &str,
    ) -> bool {
        // Missing profiles and contract/infrastructure errors are deterministic
        // blockers. They must not become unfinished-turn retries or effort pressure.
        if self.stop_for_nonrepairable_codexdd_profile_error(source_turn_id)
            || self.stop_for_unhanded_codexdd_product_failure(source_turn_id)
        {
            return true;
        }
        let state = &self.adaptive_effort;
        let bound_worker = matches!(
            state.worker_context.role,
            crate::adaptive_worker::AdaptiveWorkerRole::Implementation
                | crate::adaptive_worker::AdaptiveWorkerRole::Validation
                | crate::adaptive_worker::AdaptiveWorkerRole::Repair
        ) && state
            .worker_context
            .authorized_scope
            .as_deref()
            .is_some_and(|scope| !scope.trim().is_empty());
        if !state.enabled
            || state.paused_by_user
            || state.workflow_terminal.is_some()
            || state.last_processed_terminal_turn_id.as_deref() == Some(source_turn_id)
            || !bound_worker
        {
            return false;
        }
        if state.worker_context.role == AdaptiveWorkerRole::Implementation
            && state.validation_targeted_retest_required
            && state.implementation_phase == Some(AdaptiveImplementationPhase::Implementation)
            && let Some(pin) = state
                .assignment_preflight
                .as_ref()
                .filter(|pin| pin.task_kind == AdaptiveTaskKind::SourceChange)
            && let Err(blocker) = crate::adaptive_worker::preflight_mechanical_target(
                Some(pin),
                self.config.cwd.as_path(),
            )
        {
            self.wait_for_repair_checkpoint(source_turn_id, &blocker);
            return true;
        }
        let (Some(starting_family), Some(current_family), Some(current_effort)) = (
            state.starting_family,
            state.current_family,
            state.current_effort,
        ) else {
            return false;
        };
        let current_route = AdaptiveRoute {
            family: current_family,
            effort: current_effort,
        };
        if state.worker_context.role == crate::adaptive_worker::AdaptiveWorkerRole::Validation
            && let Some(thread_id) = self.thread_id()
        {
            let worker_has_conclusive_evidence = state
                .evidence_registry
                .has_conclusive_evidence_for_thread(thread_id);
            let terminalization_already_attempted = matches!(
                state.successor_admission.as_ref(),
                Some(crate::chatwidget::adaptive_effort::AdaptiveSuccessorAdmission::Consumed(
                    permit
                )) if permit.decision == AdaptivePendingDecision::ValidationTerminalization
            );

            // Native Validation evidence belongs to the bound Worker, not only to the most recent
            // continuation turn. Real repositories often produce the decisive test/build evidence
            // on an earlier turn and then spend later turns reviewing or reporting it. Once any
            // conclusive evidence exists for this Worker, omitted terminal reporting gets exactly
            // one same-route terminalization turn regardless of ordinary unfinished pressure.
            if worker_has_conclusive_evidence && !terminalization_already_attempted {
                let next_attempt = state.attempt_number.saturating_add(1);
                self.adaptive_effort.last_processed_terminal_turn_id =
                    Some(source_turn_id.to_string());
                self.adaptive_effort.current_family = Some(current_route.family);
                self.adaptive_effort.current_effort = Some(current_route.effort);
                self.adaptive_effort.attempt_number = next_attempt;
                self.adaptive_effort.transient_retry_consumed = false;
                self.adaptive_effort.unfinished_turn_pressure = 1;
                self.adaptive_effort.last_outcome = None;
                self.adaptive_effort.last_failure_kind = None;
                self.adaptive_effort.successor_admission = None;
                self.adaptive_effort.pending_attempt = Some(AdaptivePendingAttempt {
                    thread_id,
                    source_turn_id: source_turn_id.to_string(),
                    decision: AdaptivePendingDecision::ValidationTerminalization,
                    route: current_route,
                    attempt_number: next_attempt,
                    worker_context: self.adaptive_effort.worker_context.clone(),
                });
                self.save_adaptive_effort_for_current_thread();
                return true;
            }

            // If the dedicated terminalization turn itself ends without ready_for_owner_qa or
            // repair_required, stop deterministically rather than entering the ordinary
            // unfinished-pressure escalation ladder.
            if terminalization_already_attempted {
                self.apply_adaptive_terminal_classification(
                    source_turn_id,
                    AdaptiveOutcomeSignal::Failure(AdaptiveFailureKind::OwnerDecision),
                    AdaptiveClassification::Blocked,
                );
                self.add_info_message(
                    "Validation completed with native evidence but the dedicated terminalization turn ended without ready_for_owner_qa or repair_required. CodexDD stopped the Worker at BLOCKED instead of rerunning validation or escalating compute."
                        .to_string(),
                    None,
                );
                return true;
            }
        }

        // A real native result is productive work, not evidence of a no-op.
        // Carry this decision into the effort controller so a long-running
        // Implementation Worker does not escalate solely because it had many
        // successful tool-using turns.
        let mut native_progress_for_turn = false;

        // Unlike alternating unfinished-turn pressure, this streak cannot reset
        // merely because the model escalated effort. A bound Implementation Worker
        // returning prose without a native result or accepted lifecycle signal
        // must not burn unlimited continuations while its required tool is absent.
        // Normal implementation turns that produced native command/tool evidence
        // reset the streak, preserving long-running productive development.
        if self.adaptive_effort.worker_context.role
            == crate::adaptive_worker::AdaptiveWorkerRole::Implementation
            && self.adaptive_effort.complexity_class.is_some()
        {
            let native_progress = self.thread_id().is_some_and(|thread_id| {
                let evidence = &self.adaptive_effort.evidence_registry;
                if self.adaptive_effort.implementation_phase
                    == Some(AdaptiveImplementationPhase::MechanicalValidation)
                {
                    evidence.has_codexdd_validation_run_for_turn(thread_id, source_turn_id)
                } else {
                    evidence.has_native_implementation_work_for_turn(thread_id, source_turn_id)
                }
            });
            native_progress_for_turn = native_progress;
            let streak = if native_progress {
                0
            } else {
                self.adaptive_effort
                    .consecutive_no_native_progress_turns
                    .saturating_add(1)
            };
            self.adaptive_effort.consecutive_no_native_progress_turns = streak;
            if streak >= CODEXDD_NO_NATIVE_PROGRESS_TURN_LIMIT {
                // Distinguish a missing trusted *phase transition* from a tool
                // that is genuinely missing in an authorized validation turn.
                let phase_guidance = if self.adaptive_effort.implementation_phase
                    == Some(AdaptiveImplementationPhase::Implementation)
                {
                    "The Worker is still in Implementation. run_codexdd_validation is deliberately hidden until a trusted report_adaptive_signal(kind=mechanical_validation) ends this phase and the controller starts the NEXT turn. Check the missing handoff before investigating the native tool or profile."
                } else {
                    "The Worker already entered Mechanical Validation. Inspect the turn-triggered tool catalog and repository-owned profile; do not substitute ad-hoc shell validation."
                };
                self.apply_adaptive_terminal_classification(
                    source_turn_id,
                    AdaptiveOutcomeSignal::Failure(AdaptiveFailureKind::OwnerDecision),
                    AdaptiveClassification::Blocked,
                );
                self.add_info_message(
                    format!(
                        "CodexDD stopped at BLOCKED: {CODEXDD_NO_NATIVE_PROGRESS_TURN_LIMIT} consecutive Implementation turns ended without an accepted lifecycle signal or completed native validation/work result. {phase_guidance} More adaptive effort cannot make an unavailable tool visible. No source repair, model escalation, or PASS receipt is authorized."
                    ),
                    None,
                );
                return true;
            }
        }
        let state = &self.adaptive_effort;

        let controller = AdaptiveControllerState {
            starting_family,
            current_route,
            attempt_number: state.attempt_number,
            transient_retry_consumed: state.transient_retry_consumed,
            paused_by_user: state.paused_by_user,
            terminal: state.workflow_terminal,
        };
        let (reduction, unfinished_turn_pressure) = reduce_unfinished_authorized_turn(
            controller,
            if native_progress_for_turn {
                0
            } else {
                state.unfinished_turn_pressure
            },
        );

        self.adaptive_effort.last_processed_terminal_turn_id = Some(source_turn_id.to_string());
        self.adaptive_effort.current_family = Some(reduction.state.current_route.family);
        self.adaptive_effort.current_effort = Some(reduction.state.current_route.effort);
        self.adaptive_effort.attempt_number = reduction.state.attempt_number;
        self.adaptive_effort.transient_retry_consumed = reduction.state.transient_retry_consumed;
        self.adaptive_effort.unfinished_turn_pressure = if native_progress_for_turn {
            0
        } else {
            unfinished_turn_pressure
        };
        self.adaptive_effort.paused_by_user = reduction.state.paused_by_user;
        self.adaptive_effort.workflow_terminal = reduction.state.terminal;
        self.adaptive_effort.successor_admission = None;
        self.adaptive_effort.pending_attempt = pending_attempt(
            self.thread_id(),
            &self.adaptive_effort.worker_context,
            source_turn_id,
            reduction.decision,
            reduction.state.current_route,
        );
        match reduction.decision {
            AdaptiveControllerDecision::ContinueSameRoute { .. }
            | AdaptiveControllerDecision::EscalateEffort { .. }
            | AdaptiveControllerDecision::RequireModelEscalationReport { .. } => {
                // An ordinary unfinished turn is not capability evidence. Keep status projection
                // neutral even when bounded unfinished pressure raises effort inside one family.
                self.adaptive_effort.last_outcome = None;
                self.adaptive_effort.last_failure_kind = None;
            }
            AdaptiveControllerDecision::EscalateModel { .. } => {
                // This function never authorizes model-family escalation from unfinished pressure.
                // Keep this arm defensive in case the controller contract changes later.
                self.adaptive_effort.last_outcome = Some(AdaptiveOutcome::Unknown);
                self.adaptive_effort.last_failure_kind = Some(AdaptiveFailureKind::Capability);
            }
            AdaptiveControllerDecision::Blocked => {
                self.adaptive_effort.last_outcome = Some(AdaptiveOutcome::Unknown);
                self.adaptive_effort.last_failure_kind = Some(AdaptiveFailureKind::Unknown);
            }
            AdaptiveControllerDecision::InvalidState => {
                self.adaptive_effort.last_outcome = Some(AdaptiveOutcome::Unknown);
                self.adaptive_effort.last_failure_kind = Some(AdaptiveFailureKind::Unknown);
            }
            AdaptiveControllerDecision::NoAction
            | AdaptiveControllerDecision::RetrySameLevel { .. }
            | AdaptiveControllerDecision::ReadyForOwnerQa
            | AdaptiveControllerDecision::PausedByUser => {}
        }
        if let AdaptiveControllerDecision::RequireModelEscalationReport { from, to } =
            reduction.decision
        {
            self.add_info_message(
                format!(
                    "Adaptive model escalation withheld\n  From: {} {:?}\n  Proposed: {} {:?}\n  Required: fresh trusted Capability signal with a nonblank diagnostic report explaining why the stronger model family is warranted.",
                    from.family.model(),
                    from.effort,
                    to.family.model(),
                    to.effort,
                ),
                None,
            );
        }
        self.save_adaptive_effort_for_current_thread();
        self.apply_adaptive_route(reduction.decision, reduction.state.current_route);
        true
    }

    pub(super) fn wait_for_repair_checkpoint(&mut self, source_turn_id: &str, blocker: &str) {
        self.adaptive_effort.last_processed_terminal_turn_id = Some(source_turn_id.to_string());
        self.adaptive_effort.pending_attempt = None;
        self.adaptive_effort.successor_admission = None;
        self.add_info_message(
            format!("CodexDD needs a clean, owner-approved repair checkpoint before the targeted retest. {blocker}"),
            None,
        );
        self.save_adaptive_effort_for_current_thread();
    }

    pub(super) fn apply_adaptive_terminal_classification(
        &mut self,
        source_turn_id: &str,
        signal: AdaptiveOutcomeSignal,
        classification: AdaptiveClassification,
    ) {
        let state = &self.adaptive_effort;
        if !state.enabled
            || state.paused_by_user
            || state.workflow_terminal.is_some()
            || state.last_processed_terminal_turn_id.as_deref() == Some(source_turn_id)
        {
            return;
        }
        let (Some(starting_family), Some(current_family), Some(current_effort)) = (
            state.starting_family,
            state.current_family,
            state.current_effort,
        ) else {
            return;
        };
        let controller = AdaptiveControllerState {
            starting_family,
            current_route: AdaptiveRoute {
                family: current_family,
                effort: current_effort,
            },
            attempt_number: state.attempt_number,
            transient_retry_consumed: state.transient_retry_consumed,
            paused_by_user: state.paused_by_user,
            terminal: state.workflow_terminal,
        };
        let reduction = reduce_adaptive_controller(controller, classification);
        self.adaptive_effort.unfinished_turn_pressure = 0;
        self.adaptive_effort.consecutive_no_native_progress_turns = 0;
        self.adaptive_effort.last_processed_terminal_turn_id = Some(source_turn_id.to_string());
        self.adaptive_effort.current_family = Some(reduction.state.current_route.family);
        self.adaptive_effort.current_effort = Some(reduction.state.current_route.effort);
        self.adaptive_effort.attempt_number = reduction.state.attempt_number;
        self.adaptive_effort.transient_retry_consumed = reduction.state.transient_retry_consumed;
        self.adaptive_effort.paused_by_user = reduction.state.paused_by_user;
        self.adaptive_effort.workflow_terminal = reduction.state.terminal;
        // A new controller result supersedes any previous, unconsumed admission.
        self.adaptive_effort.successor_admission = None;
        self.adaptive_effort.pending_attempt = pending_attempt(
            self.thread_id(),
            &self.adaptive_effort.worker_context,
            source_turn_id,
            reduction.decision,
            reduction.state.current_route,
        );
        project_signal(&mut self.adaptive_effort, signal);
        self.save_adaptive_effort_for_current_thread();
        self.apply_adaptive_route(reduction.decision, reduction.state.current_route);
    }

    fn apply_adaptive_route(&self, decision: AdaptiveControllerDecision, route: AdaptiveRoute) {
        if !matches!(
            decision,
            AdaptiveControllerDecision::EscalateEffort { .. }
                | AdaptiveControllerDecision::EscalateModel { .. }
        ) {
            return;
        }
        let model = route.family.model();
        if self.current_model() != model {
            self.app_event_tx
                .send(AppEvent::UpdateModel(model.to_string()));
        }
        let effort = reasoning_effort(route.effort);
        if self.effective_reasoning_effort() != Some(effort.clone()) {
            self.app_event_tx
                .send(AppEvent::UpdateReasoningEffort(Some(effort)));
        }
    }
}

fn pending_attempt(
    thread_id: Option<codex_protocol::ThreadId>,
    worker_context: &crate::adaptive_worker::AdaptiveWorkerContext,
    source_turn_id: &str,
    decision: AdaptiveControllerDecision,
    route: AdaptiveRoute,
) -> Option<AdaptivePendingAttempt> {
    let thread_id = thread_id?;
    let (decision, attempt_number) = match decision {
        AdaptiveControllerDecision::ContinueSameRoute { next_attempt, .. } => {
            (AdaptivePendingDecision::ContinueSameRoute, next_attempt)
        }
        AdaptiveControllerDecision::RetrySameLevel { next_attempt, .. } => {
            (AdaptivePendingDecision::RetrySameLevel, next_attempt)
        }
        AdaptiveControllerDecision::EscalateEffort { next_attempt, .. } => {
            (AdaptivePendingDecision::EscalateEffort, next_attempt)
        }
        AdaptiveControllerDecision::EscalateModel { next_attempt, .. } => {
            (AdaptivePendingDecision::EscalateModel, next_attempt)
        }
        AdaptiveControllerDecision::NoAction
        | AdaptiveControllerDecision::RequireModelEscalationReport { .. }
        | AdaptiveControllerDecision::ReadyForOwnerQa
        | AdaptiveControllerDecision::Blocked
        | AdaptiveControllerDecision::PausedByUser
        | AdaptiveControllerDecision::InvalidState => return None,
    };
    Some(AdaptivePendingAttempt {
        thread_id,
        source_turn_id: source_turn_id.to_string(),
        decision,
        route,
        attempt_number,
        worker_context: worker_context.clone(),
    })
}

fn project_signal(
    state: &mut crate::chatwidget::adaptive_effort::AdaptiveEffortState,
    signal: AdaptiveOutcomeSignal,
) {
    match signal {
        AdaptiveOutcomeSignal::Completed => {}
        AdaptiveOutcomeSignal::Failed => {
            state.last_outcome = Some(AdaptiveOutcome::Unknown);
            state.last_failure_kind = Some(AdaptiveFailureKind::Unknown);
        }
        AdaptiveOutcomeSignal::Failure(kind) => {
            state.last_failure_kind = Some(kind);
            state.last_outcome = match kind {
                AdaptiveFailureKind::UserInterrupted => Some(AdaptiveOutcome::UserInterrupted),
                AdaptiveFailureKind::ReadyForOwnerQa => Some(AdaptiveOutcome::ReadyForOwnerQa),
                AdaptiveFailureKind::Capability
                | AdaptiveFailureKind::TransientInfrastructure
                | AdaptiveFailureKind::Authentication
                | AdaptiveFailureKind::Quota
                | AdaptiveFailureKind::Environment
                | AdaptiveFailureKind::Permission
                | AdaptiveFailureKind::Dependency
                | AdaptiveFailureKind::ModelUnavailable
                | AdaptiveFailureKind::OwnerDecision
                | AdaptiveFailureKind::AuthorizationOrScope
                | AdaptiveFailureKind::Unknown => Some(AdaptiveOutcome::Unknown),
            };
        }
        AdaptiveOutcomeSignal::UserInterrupted => {
            state.last_outcome = Some(AdaptiveOutcome::UserInterrupted);
            state.last_failure_kind = None;
        }
        AdaptiveOutcomeSignal::ReadyForOwnerQa => {
            state.last_outcome = Some(AdaptiveOutcome::ReadyForOwnerQa);
            state.last_failure_kind = None;
        }
    }
}

fn reasoning_effort(effort: AdaptiveEffort) -> ReasoningEffortConfig {
    match effort {
        AdaptiveEffort::Low => ReasoningEffortConfig::Low,
        AdaptiveEffort::Medium => ReasoningEffortConfig::Medium,
        AdaptiveEffort::High => ReasoningEffortConfig::High,
        AdaptiveEffort::XHigh => ReasoningEffortConfig::XHigh,
        AdaptiveEffort::Max => ReasoningEffortConfig::Max,
    }
}
