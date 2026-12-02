//! Exact-once admission state for a controller-authorized adaptive successor.

use super::*;
use crate::adaptive_complexity::AdaptiveImplementationPhase;
use crate::adaptive_evidence::AdaptiveEvidenceOutcome;
use crate::adaptive_policy::AdaptiveEffort;
use crate::adaptive_policy::AdaptiveRoute;
use crate::adaptive_worker::AdaptiveWorkerRole;
use crate::chatwidget::adaptive_effort::AdaptiveSuccessorAdmission;
use crate::chatwidget::adaptive_effort::AdaptiveSuccessorPermit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveAdmissionWaitingReason {
    EffectiveRouteSynchronization,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveAdmissionSuppressedReason {
    AdaptiveDisabled,
    PausedByUser,
    WorkflowTerminal,
    AwaitingTrustedSignal,
    ThreadLifecycle,
    AlreadyReserved,
    AlreadyConsumed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveAdmissionRejectedReason {
    MissingPendingAttempt,
    SourceTurnMismatch,
    ThreadMismatch,
    AttemptMismatch,
    RouteMismatch,
    WorkerContextMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveAdmissionResult {
    Authorized(AdaptiveSuccessorPermit),
    Waiting(AdaptiveAdmissionWaitingReason),
    Suppressed(AdaptiveAdmissionSuppressedReason),
    Rejected(AdaptiveAdmissionRejectedReason),
}

impl ChatWidget {
    pub(crate) fn maybe_submit_adaptive_successor(&mut self) -> bool {
        if matches!(
            self.adaptive_effort.pending_signal.as_ref(),
            Some(crate::chatwidget::adaptive_effort::AdaptivePendingSignal::Awaiting { .. })
        ) {
            return false;
        }
        let Some(source_turn_id) = self.adaptive_effort.last_processed_terminal_turn_id.clone()
        else {
            return false;
        };

        let permit = match self.adaptive_effort.successor_admission.clone() {
            Some(AdaptiveSuccessorAdmission::Reserved(permit)) => permit,
            Some(AdaptiveSuccessorAdmission::Consumed(_)) => return false,
            None => match self.reserve_adaptive_successor_admission(&source_turn_id) {
                AdaptiveAdmissionResult::Authorized(permit) => permit,
                AdaptiveAdmissionResult::Waiting(_)
                | AdaptiveAdmissionResult::Suppressed(_)
                | AdaptiveAdmissionResult::Rejected(_) => return false,
            },
        };

        if !self.adaptive_successor_permit_is_still_valid(&permit) {
            self.adaptive_effort.successor_admission = None;
            self.adaptive_effort.pending_attempt = None;
            self.save_adaptive_effort_for_current_thread();
            return false;
        }

        let requires_complexity_recovery = permit.worker_context.role
            == AdaptiveWorkerRole::Implementation
            && self.adaptive_effort.complexity_class.is_none();

        if !self.consume_adaptive_successor_admission(&permit) {
            return false;
        }
        self.adaptive_effort.pending_attempt = None;
        self.save_adaptive_effort_for_current_thread();

        let (validation_success_refs, validation_failure_refs) =
            if permit.decision
                == crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ValidationTerminalization
            {
                (
                    self.adaptive_effort
                        .evidence_registry
                        .conclusive_refs_for_thread(
                            permit.thread_id,
                            AdaptiveEvidenceOutcome::Success,
                        ),
                    self.adaptive_effort
                        .evidence_registry
                        .conclusive_refs_for_thread(
                            permit.thread_id,
                            AdaptiveEvidenceOutcome::Failure,
                        ),
                )
            } else {
                (Vec::new(), Vec::new())
            };
        let message = UserMessage::from(adaptive_continuation_text(
            &permit,
            requires_complexity_recovery,
            self.adaptive_effort.implementation_phase,
            &validation_success_refs,
            &validation_failure_refs,
            self.adaptive_effort.validation_targeted_retest_required,
            self.adaptive_effort.validation_repair_cycles_used,
            self.adaptive_effort
                .validation_repair_fingerprint
                .as_deref(),
        ));
        let accepted = self.submit_user_message_with_history_record(
            message,
            UserMessageHistoryRecord::UserMessageText,
        );
        if !accepted {
            tracing::error!(
                source_turn_id = %permit.source_turn_id,
                attempt = permit.attempt_number,
                "failed to submit consumed adaptive successor permit"
            );
        }
        accepted
    }

    fn adaptive_successor_permit_is_still_valid(&self, permit: &AdaptiveSuccessorPermit) -> bool {
        let state = &self.adaptive_effort;
        state.enabled
            && !state.paused_by_user
            && state.workflow_terminal.is_none()
            && !self.is_user_turn_pending_or_running()
            && !self.has_queued_follow_up_messages()
            && self.thread_id() == Some(permit.thread_id)
            && state.last_processed_terminal_turn_id.as_deref()
                == Some(permit.source_turn_id.as_str())
            && self.turn_lifecycle.last_turn_id.as_deref() == Some(permit.source_turn_id.as_str())
            && state.attempt_number == permit.attempt_number
            && state.worker_context == permit.worker_context
            && state.pending_attempt.as_ref().is_some_and(|pending| {
                pending.thread_id == permit.thread_id
                    && pending.source_turn_id == permit.source_turn_id
                    && pending.decision == permit.decision
                    && pending.route == permit.route
                    && pending.attempt_number == permit.attempt_number
                    && pending.worker_context == permit.worker_context
            })
            && state.current_family == Some(permit.route.family)
            && state.current_effort == Some(permit.route.effort)
            && self.current_model() == permit.route.family.model()
            && self.effective_reasoning_effort() == Some(reasoning_effort(permit.route.effort))
    }

    /// Reserves the one admission permit authorized by the current pending attempt.
    ///
    /// Slice 7D-B may trust the immutable permit facts, but must atomically consume the same
    /// canonical permit and revalidate thread lifecycle, pause, terminal, Worker binding, and
    /// effective route immediately before submitting a native continuation.
    pub(crate) fn reserve_adaptive_successor_admission(
        &mut self,
        source_turn_id: &str,
    ) -> AdaptiveAdmissionResult {
        let state = &self.adaptive_effort;
        if !state.enabled {
            return AdaptiveAdmissionResult::Suppressed(
                AdaptiveAdmissionSuppressedReason::AdaptiveDisabled,
            );
        }
        if state.paused_by_user {
            return AdaptiveAdmissionResult::Suppressed(
                AdaptiveAdmissionSuppressedReason::PausedByUser,
            );
        }
        if state.workflow_terminal.is_some() {
            return AdaptiveAdmissionResult::Suppressed(
                AdaptiveAdmissionSuppressedReason::WorkflowTerminal,
            );
        }
        if matches!(
            state.pending_signal.as_ref(),
            Some(crate::chatwidget::adaptive_effort::AdaptivePendingSignal::Awaiting { .. })
        ) {
            return AdaptiveAdmissionResult::Suppressed(
                AdaptiveAdmissionSuppressedReason::AwaitingTrustedSignal,
            );
        }
        if self.turn_lifecycle.agent_turn_running || self.bottom_pane.is_task_running() {
            return AdaptiveAdmissionResult::Suppressed(
                AdaptiveAdmissionSuppressedReason::ThreadLifecycle,
            );
        }
        if let Some(admission) = &state.successor_admission {
            return AdaptiveAdmissionResult::Suppressed(match admission {
                AdaptiveSuccessorAdmission::Reserved(_) => {
                    AdaptiveAdmissionSuppressedReason::AlreadyReserved
                }
                AdaptiveSuccessorAdmission::Consumed(_) => {
                    AdaptiveAdmissionSuppressedReason::AlreadyConsumed
                }
            });
        }
        let Some(pending) = state.pending_attempt.as_ref() else {
            return AdaptiveAdmissionResult::Rejected(
                AdaptiveAdmissionRejectedReason::MissingPendingAttempt,
            );
        };
        if pending.source_turn_id != source_turn_id
            || state.last_processed_terminal_turn_id.as_deref() != Some(source_turn_id)
            || self.turn_lifecycle.last_turn_id.as_deref() != Some(source_turn_id)
        {
            return AdaptiveAdmissionResult::Rejected(
                AdaptiveAdmissionRejectedReason::SourceTurnMismatch,
            );
        }
        if self.thread_id() != Some(pending.thread_id) {
            return AdaptiveAdmissionResult::Rejected(
                AdaptiveAdmissionRejectedReason::ThreadMismatch,
            );
        }
        if pending.attempt_number != state.attempt_number {
            return AdaptiveAdmissionResult::Rejected(
                AdaptiveAdmissionRejectedReason::AttemptMismatch,
            );
        }
        let canonical_route = match (state.current_family, state.current_effort) {
            (Some(family), Some(effort)) => AdaptiveRoute { family, effort },
            _ => {
                return AdaptiveAdmissionResult::Rejected(
                    AdaptiveAdmissionRejectedReason::RouteMismatch,
                );
            }
        };
        if pending.route != canonical_route {
            return AdaptiveAdmissionResult::Rejected(
                AdaptiveAdmissionRejectedReason::RouteMismatch,
            );
        }
        if pending.worker_context != state.worker_context {
            return AdaptiveAdmissionResult::Rejected(
                AdaptiveAdmissionRejectedReason::WorkerContextMismatch,
            );
        }
        if self.current_model() != pending.route.family.model()
            || self.effective_reasoning_effort() != Some(reasoning_effort(pending.route.effort))
        {
            return AdaptiveAdmissionResult::Waiting(
                AdaptiveAdmissionWaitingReason::EffectiveRouteSynchronization,
            );
        }

        let permit = AdaptiveSuccessorPermit {
            thread_id: pending.thread_id,
            source_turn_id: pending.source_turn_id.clone(),
            decision: pending.decision,
            route: pending.route,
            attempt_number: pending.attempt_number,
            worker_context: pending.worker_context.clone(),
        };
        self.adaptive_effort.successor_admission =
            Some(AdaptiveSuccessorAdmission::Reserved(permit.clone()));
        self.save_adaptive_effort_for_current_thread();
        AdaptiveAdmissionResult::Authorized(permit)
    }

    pub(crate) fn consume_adaptive_successor_admission(
        &mut self,
        permit: &AdaptiveSuccessorPermit,
    ) -> bool {
        if self.adaptive_effort.successor_admission
            != Some(AdaptiveSuccessorAdmission::Reserved(permit.clone()))
        {
            return false;
        }
        self.adaptive_effort.successor_admission =
            Some(AdaptiveSuccessorAdmission::Consumed(permit.clone()));
        self.save_adaptive_effort_for_current_thread();
        true
    }
}

fn adaptive_continuation_text(
    permit: &AdaptiveSuccessorPermit,
    requires_complexity_recovery: bool,
    implementation_phase: Option<AdaptiveImplementationPhase>,
    validation_success_refs: &[String],
    validation_failure_refs: &[String],
    validation_targeted_retest_required: bool,
    validation_repair_cycles_used: u8,
    validation_repair_fingerprint: Option<&str>,
) -> String {
    let decision = match permit.decision {
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ContinueSameRoute => {
            "ContinueSameRoute"
        }
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::RetrySameLevel => {
            "RetrySameLevel"
        }
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::EscalateEffort => {
            "EscalateEffort"
        }
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::EscalateModel => {
            "EscalateModel"
        }
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::EnterMechanicalValidation => {
            "EnterMechanicalValidation"
        }
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ResumeImplementation => {
            "ResumeImplementation"
        }
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ValidationTerminalization => {
            "ValidationTerminalization"
        }
    };
    let effort = match permit.route.effort {
        AdaptiveEffort::Low => "Low",
        AdaptiveEffort::Medium => "Medium",
        AdaptiveEffort::High => "High",
        AdaptiveEffort::XHigh => "XHigh",
        AdaptiveEffort::Max => "Max",
    };
    let model = permit.route.family.model();
    let attempt = permit.attempt_number;
    if requires_complexity_recovery {
        return format!(
            "[Adaptive continuation] The required initial Implementation complexity reconnaissance was not accepted. Attempt {attempt} remains authorized at {model} {effort} using {decision}. Before any further implementation edits, inspect the bounded task state, report kind=complexity with the complete structured complexity object, and end the turn. Preserve the existing task, scope, worktree, evidence, and acceptance criteria. Do not report ready_for_validation until a complexity class has been accepted."
        );
    }
    match permit.decision {
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ValidationTerminalization => {
            let successful_refs = if validation_success_refs.is_empty() {
                "none".to_string()
            } else {
                validation_success_refs.join(", ")
            };
            let failing_refs = if validation_failure_refs.is_empty() {
                "none".to_string()
            } else {
                validation_failure_refs.join(", ")
            };
            format!(
                "[Adaptive continuation] Objective Validation evidence is already present, but the prior turn ended without the required workflow terminal. Attempt {attempt} remains authorized at {model} {effort} using {decision} for terminalization only. Do not modify the implementation and do not rerun validation that is already complete merely to recreate evidence. Existing successful native evidence refs: {successful_refs}. Existing failing native evidence refs: {failing_refs}. Decide the bounded Validation verdict from the current thread state. If green, call report_adaptive_signal with kind=ready_for_owner_qa and one or more successful native evidence refs. If a blocker is established, call report_adaptive_signal with kind=repair_required and one or more failing native evidence refs. If the existing evidence is insufficient to support the verdict, run only the minimum missing objective validation needed to produce the required native evidence, then report the terminal. End the turn immediately after reporting. Final-answer prose is non-authoritative and cannot close this Worker."
            )
        }
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::EnterMechanicalValidation => {
            if validation_targeted_retest_required {
                format!(
                    "[Adaptive continuation] A bounded source repair was completed. Attempt {attempt} is authorized at {model} {effort} using {decision} for mechanical validation only. Repair cycle {validation_repair_cycles_used}/{} is active for failure fingerprint {}. First call the direct top-level built-in run_codexdd_validation tool with profile=targeted (never through code_mode exec or a nested tool call). If targeted fails, call report_adaptive_signal with kind=implementation_work and include that failed validation-runner evidence ref, then end the turn before editing. If targeted passes, call that same direct top-level run_codexdd_validation tool with profile=work_packet. If work_packet fails, report kind=implementation_work with the failed work-packet evidence ref and end the turn before editing. Only when both targeted and work_packet pass may you call report_adaptive_signal with kind=ready_for_validation; include both successful validation-runner evidence refs. Do not edit source in this turn and do not recreate either profile with ad-hoc shell commands. Infrastructure/contract errors are blockers and do not authorize source edits.",
                    crate::chatwidget::adaptive_effort::CODEXDD_VALIDATION_REPAIR_LIMIT,
                    validation_repair_fingerprint.unwrap_or("unknown"),
                )
            } else {
                format!(
                    "[Adaptive continuation] Source-changing implementation is complete. Attempt {attempt} is authorized at {model} {effort} using {decision} for mechanical validation only. Invoke the repository-owned CodexDD work-packet profile through the direct top-level built-in run_codexdd_validation tool with profile=work_packet, NOT through code_mode exec or a nested tool call. This protected control tool is deliberately unavailable to code-mode nested tools; do not recreate the profile with exec_command or ad-hoc shell commands. Do not edit source in this turn. If the validation runner returns PASS, call report_adaptive_signal with kind=ready_for_validation and include the successful validation-runner evidence ref, then end the turn. If validation fails with a repairable product/test failure, call report_adaptive_signal with kind=implementation_work and include the failed validation-runner evidence ref, then end the turn before editing. If the profile is missing or the runner reports an infrastructure/contract error, stop and report the blocker rather than improvising a replacement validation sequence. Preserve the existing task, scope, worktree, and acceptance criteria."
                )
            }
        }
        crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ResumeImplementation => {
            format!(
                "[Adaptive continuation] Mechanical validation found a repairable product/test failure. Attempt {attempt} is restored at {model} {effort} using {decision}; repair cycle {validation_repair_cycles_used}/{} is active for failure fingerprint {}. Continue only the bounded source-changing repair needed for that failure. Do not broaden scope. When the repair is complete, if source changed, finish at a clean checkpoint and ask the owner to approve the exact descendant before returning to mechanical validation. Once the repaired source is authorized, report kind=mechanical_validation and end the turn. The next mechanical-validation turn must run targeted first and then work_packet before READY_FOR_VALIDATION can be accepted.",
                crate::chatwidget::adaptive_effort::CODEXDD_VALIDATION_REPAIR_LIMIT,
                validation_repair_fingerprint.unwrap_or("unknown"),
            )
        }
        _ if permit.worker_context.role == AdaptiveWorkerRole::Implementation
            && implementation_phase == Some(AdaptiveImplementationPhase::Implementation) =>
        {
            format!(
                "[Adaptive continuation] Attempt {attempt} is authorized at {model} {effort} using {decision} in the Implementation phase, after the complexity gate was accepted. IMPORTANT: run_codexdd_validation is intentionally not exposed while the Worker remains in Implementation; repeatedly searching for it or asking for more model effort cannot expose it. If the assigned task is validation-only or all authorized source work is already complete, immediately call report_adaptive_signal with kind=mechanical_validation (no evidence_refs, complexity or diagnostic_note), then END THIS TURN. Only the controller-authorized NEXT turn enters Mechanical Validation and exposes run_codexdd_validation for profile=work_packet. If source changes are genuinely still required by the existing assignment, perform only those authorized changes, then report kind=mechanical_validation and end the turn when implementation is complete. Do not create an ad-hoc validation script, fabricate receipts, broaden the task or claim PASS. Preserve the existing task, scope, worktree and evidence."
            )
        }
        _ => format!(
            "[Adaptive continuation] Continue the current assigned Worker task from the existing thread state. Attempt {attempt} is authorized at {model} {effort} using {decision}. Preserve the existing task, scope, worktree, evidence, and acceptance criteria. Continue from current progress; do not restart or broaden the task."
        ),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adaptive_policy::AdaptiveFamily;
    use crate::adaptive_worker::AdaptiveWorkerContext;
    use codex_protocol::ThreadId;

    #[test]
    fn accepted_complexity_implementation_prompts_validation_only_mechanical_handoff() {
        for decision in [
            crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ContinueSameRoute,
            crate::chatwidget::adaptive_effort::AdaptivePendingDecision::EscalateEffort,
            crate::chatwidget::adaptive_effort::AdaptivePendingDecision::RetrySameLevel,
        ] {
            let permit = AdaptiveSuccessorPermit {
                thread_id: ThreadId::new(),
                source_turn_id: "completed-complexity".to_string(),
                decision,
                route: AdaptiveRoute {
                    family: AdaptiveFamily::Luna,
                    effort: AdaptiveEffort::Low,
                },
                attempt_number: 2,
                worker_context: AdaptiveWorkerContext {
                    role: AdaptiveWorkerRole::Implementation,
                    authorized_scope: Some(
                        "CodexDD 0.4.4 configured Node native LVO acceptance".to_string(),
                    ),
                },
            };
            let text = adaptive_continuation_text(
                &permit,
                false,
                Some(AdaptiveImplementationPhase::Implementation),
                &[],
                &[],
                false,
                0,
                None,
            );
            assert!(text.contains("validation-only"));
            assert!(text.contains("run_codexdd_validation is intentionally not exposed"));
            assert!(text.contains("report_adaptive_signal with kind=mechanical_validation"));
            assert!(text.contains("then END THIS TURN"));
            assert!(text.contains("Only the controller-authorized NEXT turn"));
            assert!(text.contains("profile=work_packet"));
            assert!(text.contains("If source changes are genuinely still required"));
            assert!(!text.contains("Continue the current assigned Worker task"));
        }
    }

    #[test]
    fn nonimplementation_continuation_does_not_gain_mechanical_validation_authority() {
        let permit = AdaptiveSuccessorPermit {
            thread_id: ThreadId::new(),
            source_turn_id: "reviewer-turn".to_string(),
            decision:
                crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ContinueSameRoute,
            route: AdaptiveRoute {
                family: AdaptiveFamily::Sol,
                effort: AdaptiveEffort::Medium,
            },
            attempt_number: 3,
            worker_context: AdaptiveWorkerContext {
                role: AdaptiveWorkerRole::Validation,
                authorized_scope: Some("independent review".to_string()),
            },
        };
        let text = adaptive_continuation_text(&permit, false, None, &[], &[], false, 0, None);
        assert!(!text.contains("mechanical_validation"));
        assert!(!text.contains("run_codexdd_validation"));
        assert!(text.contains("Continue the current assigned Worker task"));
    }

    #[test]
    fn mechanical_validation_prompt_requires_work_packet_runner_and_receipt() {
        let permit = AdaptiveSuccessorPermit {
            thread_id: ThreadId::new(),
            source_turn_id: "implementation-complete".to_string(),
            decision:
                crate::chatwidget::adaptive_effort::AdaptivePendingDecision::EnterMechanicalValidation,
            route: AdaptiveRoute {
                family: AdaptiveFamily::Sol,
                effort: AdaptiveEffort::Medium,
            },
            attempt_number: 4,
            worker_context: AdaptiveWorkerContext {
                role: AdaptiveWorkerRole::Implementation,
                authorized_scope: Some("codexdd/0.4.0-lvo".to_string()),
            },
        };

        let text = adaptive_continuation_text(
            &permit,
            /*requires_complexity_recovery*/ false,
            Some(AdaptiveImplementationPhase::MechanicalValidation),
            &[],
            &[],
            false,
            0,
            None,
        );

        assert!(text.contains("run_codexdd_validation"));
        assert!(text.contains("profile=work_packet"));
        assert!(text.contains("direct top-level built-in"));
        assert!(text.contains("NOT through code_mode exec or a nested tool call"));
        assert!(text.contains("kind=ready_for_validation"));
        assert!(text.contains("successful validation-runner evidence ref"));
        assert!(text.contains("kind=implementation_work"));
        assert!(text.contains("do not recreate the profile"));
        assert!(text.contains("with exec_command or ad-hoc shell commands"));
    }

    #[test]
    fn repaired_mechanical_validation_prompt_requires_targeted_then_work_packet() {
        let permit = AdaptiveSuccessorPermit {
            thread_id: ThreadId::new(),
            source_turn_id: "repaired-implementation".to_string(),
            decision:
                crate::chatwidget::adaptive_effort::AdaptivePendingDecision::EnterMechanicalValidation,
            route: AdaptiveRoute {
                family: AdaptiveFamily::Sol,
                effort: AdaptiveEffort::Medium,
            },
            attempt_number: 6,
            worker_context: AdaptiveWorkerContext {
                role: AdaptiveWorkerRole::Implementation,
                authorized_scope: Some("codexdd/0.4.0-repair".to_string()),
            },
        };

        let text = adaptive_continuation_text(
            &permit,
            /*requires_complexity_recovery*/ false,
            Some(AdaptiveImplementationPhase::MechanicalValidation),
            &[],
            &[],
            true,
            1,
            Some("v1:work_packet:core-adaptive-tests"),
        );

        assert!(text.contains("Repair cycle 1/2"));
        assert!(text.contains("profile=targeted"));
        assert!(text.contains("profile=work_packet"));
        assert!(text.contains("include both successful validation-runner evidence refs"));
        assert!(text.contains("v1:work_packet:core-adaptive-tests"));
    }

    #[test]
    fn validation_terminalization_prompt_reuses_existing_evidence_and_forbids_rerun() {
        let permit = AdaptiveSuccessorPermit {
            thread_id: ThreadId::new(),
            source_turn_id: "validation-evidence-turn".to_string(),
            decision:
                crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ValidationTerminalization,
            route: AdaptiveRoute {
                family: AdaptiveFamily::Sol,
                effort: AdaptiveEffort::Low,
            },
            attempt_number: 2,
            worker_context: AdaptiveWorkerContext {
                role: AdaptiveWorkerRole::Validation,
                authorized_scope: Some("breakwater/Z-A0.52A-validation".to_string()),
            },
        };

        let text = adaptive_continuation_text(
            &permit,
            /*requires_complexity_recovery*/ false,
            Some(AdaptiveImplementationPhase::MechanicalValidation),
            &["green-proof".to_string()],
            &["failed-proof".to_string()],
            false,
            0,
            None,
        );

        assert!(text.contains("terminalization only"));
        assert!(text.contains("do not rerun validation"));
        assert!(text.contains("green-proof"));
        assert!(text.contains("failed-proof"));
        assert!(text.contains("kind=ready_for_owner_qa"));
        assert!(text.contains("kind=repair_required"));
        assert!(text.contains("Final-answer prose is non-authoritative"));
    }
}
