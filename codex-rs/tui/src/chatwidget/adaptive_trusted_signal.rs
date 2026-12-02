//! Terminal-bound validation and consumption of trusted adaptive signals.

use super::*;
use crate::adaptive_complexity::AdaptiveComplexityClass;
use crate::adaptive_complexity::AdaptiveImplementationPhase;
use crate::adaptive_evidence::ADAPTIVE_FAILURE_PRESSURE_THRESHOLD;
use crate::adaptive_evidence::AUTO_FAILURE_PRESSURE_DIAGNOSTIC;
use crate::adaptive_evidence::AdaptiveEvidenceOutcome;
use crate::adaptive_policy::AdaptiveRoute;
use crate::adaptive_policy::AdaptiveTransition;
use crate::adaptive_policy::next_route;
use crate::adaptive_worker::AdaptiveWorkerRole;
use crate::adaptive_worker::AdaptiveWorkflowTerminal;
use crate::chatwidget::adaptive_effort::AdaptiveOwnedRuntimeQaWait;
use crate::chatwidget::adaptive_effort::AdaptivePendingSignal;
use codex_protocol::protocol::AdaptiveRuntimeSignalKind;

impl ChatWidget {
    /// Terminalize a deterministic native LVO configuration/infrastructure error
    /// without spending another Worker attempt or treating it as capability pressure.
    /// A failed built-in profile event must be current-thread/current-turn and have
    /// no repairable product-failure fingerprint. Source remains untouched.
    pub(super) fn stop_for_nonrepairable_codexdd_profile_error(
        &mut self,
        source_turn_id: &str,
    ) -> bool {
        if !self.adaptive_effort.enabled
            || self.adaptive_effort.paused_by_user
            || self.adaptive_effort.workflow_terminal.is_some()
            || self.adaptive_effort.worker_context.role != AdaptiveWorkerRole::Implementation
            || self.adaptive_effort.implementation_phase
                != Some(AdaptiveImplementationPhase::MechanicalValidation)
        {
            return false;
        }
        let Some(thread_id) = self.thread_id else {
            return false;
        };
        if !self
            .adaptive_effort
            .evidence_registry
            .has_nonrepairable_codexdd_validation_error_for_turn(thread_id, source_turn_id)
        {
            return false;
        }
        self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Consumed {
            source_turn_id: source_turn_id.to_string(),
        });
        self.adaptive_effort.last_outcome = Some(crate::adaptive_policy::AdaptiveOutcome::Unknown);
        self.adaptive_effort.last_failure_kind =
            Some(crate::adaptive_policy::AdaptiveFailureKind::OwnerDecision);
        self.add_info_message(
            "CodexDD Mechanical Validation stopped at BLOCKED: the repository-owned LVO profile is unavailable or returned a nonrepairable infrastructure/contract error. No source repair, model escalation, native PASS or automatic validation handoff is authorized. Preserve the working tree and resolve the profile/configuration blocker before starting a new Worker."
                .to_string(),
            None,
        );
        self.latch_workflow_terminal(source_turn_id, AdaptiveWorkflowTerminal::Blocked);
        true
    }

    /// A product-stage FAIL is repairable only when the Worker explicitly
    /// reports implementation_work with the native same-turn failure receipt.
    /// Without that trusted handoff, do not treat a completed LVO failure as
    /// ordinary unfinished work and auto-continue into more model attempts.
    fn has_repairable_codexdd_failure_for_turn(&self, source_turn_id: &str) -> bool {
        if self.adaptive_effort.worker_context.role != AdaptiveWorkerRole::Implementation
            || self.adaptive_effort.implementation_phase
                != Some(AdaptiveImplementationPhase::MechanicalValidation)
        {
            return false;
        }
        let Some(thread_id) = self.thread_id else {
            return false;
        };
        let evidence = &self.adaptive_effort.evidence_registry;
        let failure_refs = evidence.conclusive_refs_for_turn(
            thread_id,
            source_turn_id,
            AdaptiveEvidenceOutcome::Failure,
        );
        evidence
            .codexdd_repairable_validation_failure_for_turn(
                &failure_refs,
                thread_id,
                source_turn_id,
            )
            .is_some()
    }

    /// No trusted repair authorization was accepted after an objective LVO FAIL.
    /// Preserve the failure receipt, repair budget, and candidate source for
    /// owner review instead of consuming expensive unfinished-turn successors.
    pub(super) fn stop_for_unhanded_codexdd_product_failure(
        &mut self,
        source_turn_id: &str,
    ) -> bool {
        if !self.adaptive_effort.enabled
            || self.adaptive_effort.paused_by_user
            || self.adaptive_effort.workflow_terminal.is_some()
            || !self.has_repairable_codexdd_failure_for_turn(source_turn_id)
        {
            return false;
        }
        self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Consumed {
            source_turn_id: source_turn_id.to_string(),
        });
        self.adaptive_effort.last_outcome = Some(crate::adaptive_policy::AdaptiveOutcome::Unknown);
        self.adaptive_effort.last_failure_kind =
            Some(crate::adaptive_policy::AdaptiveFailureKind::OwnerDecision);
        self.add_info_message(
            "CodexDD Mechanical Validation stopped at BLOCKED: the native work_packet/targeted profile reported a repairable test-stage FAIL, but this turn ended without an accepted evidence-backed implementation_work signal. No automatic retries, model escalation, source repair, or PASS handoff is authorized. Keep the native failure log and obtain owner review before starting a new Worker."
                .to_string(),
            None,
        );
        self.latch_workflow_terminal(source_turn_id, AdaptiveWorkflowTerminal::Blocked);
        true
    }

    pub(super) fn consume_adaptive_signal_at_terminal(&mut self, source_turn_id: &str) -> bool {
        if self.adaptive_effort.workflow_terminal.is_some() {
            return false;
        }
        if self.stop_for_nonrepairable_codexdd_profile_error(source_turn_id) {
            return true;
        }
        // An explicit implementation_work report is the only repair handoff
        // eligible to proceed after native test-stage failure. All other
        // signals (including capability pressure) and missing signals block.
        let pending_repair_handoff = matches!(
            self.adaptive_effort.pending_signal.as_ref(),
            Some(AdaptivePendingSignal::Pending(envelope))
                if envelope.source_turn_id == source_turn_id
                    && envelope.signal_kind == AdaptiveRuntimeSignalKind::ImplementationWork
        );
        if !pending_repair_handoff && self.stop_for_unhanded_codexdd_product_failure(source_turn_id)
        {
            return true;
        }
        let Some(pending_signal) = self.adaptive_effort.pending_signal.as_ref() else {
            return false;
        };
        let envelope = match pending_signal {
            AdaptivePendingSignal::Pending(envelope)
                if envelope.source_turn_id == source_turn_id =>
            {
                envelope
            }
            AdaptivePendingSignal::Conflicted {
                source_turn_id: pending_turn_id,
            } if pending_turn_id == source_turn_id => {
                if !self.native_failure_pressure_available(source_turn_id) {
                    return false;
                }
                self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Consumed {
                    source_turn_id: source_turn_id.to_string(),
                });
                self.apply_capability_signal_with_report(
                    source_turn_id,
                    AUTO_FAILURE_PRESSURE_DIAGNOSTIC,
                );
                return true;
            }
            _ => return false,
        };

        let capability_diagnostic = envelope
            .diagnostic_note
            .as_deref()
            .map(str::trim)
            .filter(|note| !note.is_empty())
            .map(str::to_string);
        let complexity_class = if envelope.signal_kind == AdaptiveRuntimeSignalKind::Complexity {
            envelope
                .diagnostic_note
                .as_deref()
                .and_then(|value| match value {
                    "routine" => Some(AdaptiveComplexityClass::Routine),
                    "standard" => Some(AdaptiveComplexityClass::Standard),
                    "complex" => Some(AdaptiveComplexityClass::Complex),
                    "architectural" => Some(AdaptiveComplexityClass::Architectural),
                    _ => None,
                })
        } else {
            None
        };

        let implementation_work_failure = (envelope.signal_kind
            == AdaptiveRuntimeSignalKind::ImplementationWork)
            .then(|| {
                self.thread_id.and_then(|thread_id| {
                    self.adaptive_effort
                        .evidence_registry
                        .codexdd_repairable_validation_failure_for_turn(
                            &envelope.evidence_refs,
                            thread_id,
                            source_turn_id,
                        )
                })
            })
            .flatten();
        let implementation_work_profile_allowed =
            implementation_work_failure
                .as_ref()
                .is_some_and(|(profile, _)| {
                    profile == crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE
                        || (self.adaptive_effort.validation_targeted_retest_required
                            && profile == "targeted")
                });
        let implementation_work_budget_available =
            self.adaptive_effort.validation_repair_budget_available();

        // D02: Only a trusted, current-turn independent Validation receipt may
        // schedule a fresh host-side Core QA recheck. Neither the model's READY
        // message nor a saved tool result can discharge OwnedRuntimeHealth.
        // One exact approved runtime port must be the ONLY pending gate.
        let pending_owned_qa = (envelope.signal_kind == AdaptiveRuntimeSignalKind::ReadyForOwnerQa)
            .then(|| {
                let state = &self.adaptive_effort;
                let port = state
                    .gate_ledger
                    .as_ref()?
                    .single_pending_owned_runtime_health_port()?;
                let review_thread_id = self.thread_id?;
                let origin_thread_id = state.review_origin_thread_id?;
                if !self
                    .valid_evidence_refs(&envelope.evidence_refs, AdaptiveEvidenceOutcome::Success)
                    || self
                        .owner_qa_prerequisite_admission_with_runtime(
                            &envelope.evidence_refs,
                            Some(port),
                        )
                        .is_err()
                {
                    return None;
                }
                let pin = state.assignment_preflight.as_ref()?;
                Some(AdaptiveOwnedRuntimeQaWait {
                    review_request_id: uuid::Uuid::new_v4(),
                    validation_thread_id: review_thread_id,
                    origin_thread_id,
                    source_turn_id: source_turn_id.to_string(),
                    evidence_refs: envelope.evidence_refs.clone(),
                    expected_root: pin.source_root.clone(),
                    expected_sha: pin.source_sha.clone(),
                    approved_port: port,
                })
            })
            .flatten();
        if let Some(pending) = pending_owned_qa {
            self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Consumed {
                source_turn_id: source_turn_id.to_string(),
            });
            // A QA health request is a terminal-bound handoff, never
            // permission to schedule another model attempt meanwhile.
            self.adaptive_effort.pending_attempt = None;
            self.adaptive_effort.successor_admission = None;
            self.app_event_tx
                .send(AppEvent::ReviewOwnedRuntimeHealthAtQa {
                    validation_thread_id: pending.validation_thread_id,
                    origin_thread_id: pending.origin_thread_id,
                    source_turn_id: pending.source_turn_id.clone(),
                    review_request_id: pending.review_request_id,
                });
            self.adaptive_effort.pending_owned_runtime_qa = Some(pending);
            self.save_adaptive_effort_for_current_thread();
            return true;
        }

        let accepted = match envelope.signal_kind {
            AdaptiveRuntimeSignalKind::Complexity => {
                self.adaptive_effort.worker_context.role == AdaptiveWorkerRole::Implementation
                    && self.adaptive_effort.complexity_class.is_none()
                    && self.adaptive_effort.current_family
                        == Some(crate::adaptive_policy::AdaptiveFamily::Luna)
                    && self.adaptive_effort.current_effort
                        == Some(crate::adaptive_policy::AdaptiveEffort::Low)
                    && envelope.evidence_refs.is_empty()
                    && complexity_class.is_some()
            }
            AdaptiveRuntimeSignalKind::Capability => {
                envelope.evidence_refs.is_empty() && capability_diagnostic.is_some()
            }
            AdaptiveRuntimeSignalKind::MechanicalValidation => {
                self.adaptive_effort.worker_context.role == AdaptiveWorkerRole::Implementation
                    && self.adaptive_effort.complexity_class.is_some()
                    // An already-accepted complexity class plus a bound
                    // Implementation scope can recover a missing legacy phase.
                    // A direct trusted mechanical_validation signal is still
                    // mandatory; this does not expose the native runner early.
                    && matches!(
                        self.adaptive_effort.implementation_phase,
                        None | Some(AdaptiveImplementationPhase::Implementation)
                    )
                    && self
                        .adaptive_effort
                        .worker_context
                        .authorized_scope
                        .as_deref()
                        .is_some_and(|scope| !scope.trim().is_empty())
                    // A previous unfinished turn must not permanently prevent
                    // a subsequent trusted transition into read-only validation.
                    && envelope.evidence_refs.is_empty()
                    && envelope.diagnostic_note.is_none()
                    && self.thread_id.is_some_and(|thread_id| {
                        self.adaptive_effort
                            .evidence_registry
                            .failure_pressure_for_turn(thread_id, source_turn_id)
                            == 0
                    })
            }
            AdaptiveRuntimeSignalKind::ImplementationWork => {
                self.adaptive_effort.worker_context.role == AdaptiveWorkerRole::Implementation
                    && self.adaptive_effort.complexity_class.is_some()
                    && self.adaptive_effort.implementation_phase
                        == Some(AdaptiveImplementationPhase::MechanicalValidation)
                    && implementation_work_failure.is_some()
                    && implementation_work_profile_allowed
                    && implementation_work_budget_available
                    && envelope.diagnostic_note.is_none()
            }
            AdaptiveRuntimeSignalKind::ReadyForValidation => {
                match self.adaptive_effort.worker_context.role {
                    AdaptiveWorkerRole::Repair => true,
                    AdaptiveWorkerRole::Implementation => {
                        self.adaptive_effort.complexity_class.is_some()
                            && self.adaptive_effort.implementation_phase
                                == Some(AdaptiveImplementationPhase::MechanicalValidation)
                            && self.thread_id.is_some_and(|thread_id| {
                                let evidence = &self.adaptive_effort.evidence_registry;
                                let work_packet_passed = evidence
                                    .has_successful_codexdd_work_packet_receipt_for_turn(
                                        &envelope.evidence_refs,
                                        thread_id,
                                        source_turn_id,
                                    );
                                let targeted_passed = !self
                                    .adaptive_effort
                                    .validation_targeted_retest_required
                                    || evidence.has_successful_codexdd_targeted_receipt_for_turn(
                                        &envelope.evidence_refs,
                                        thread_id,
                                        source_turn_id,
                                    );
                                work_packet_passed && targeted_passed
                            })
                    }
                    AdaptiveWorkerRole::Unspecified | AdaptiveWorkerRole::Validation => false,
                }
            }
            AdaptiveRuntimeSignalKind::RepairRequired => {
                self.adaptive_effort.worker_context.role == AdaptiveWorkerRole::Validation
                    && self.valid_evidence_refs(
                        &envelope.evidence_refs,
                        AdaptiveEvidenceOutcome::Failure,
                    )
            }
            AdaptiveRuntimeSignalKind::ReadyForOwnerQa => {
                self.adaptive_effort.worker_context.role == AdaptiveWorkerRole::Validation
                    && self.valid_evidence_refs(
                        &envelope.evidence_refs,
                        AdaptiveEvidenceOutcome::Success,
                    )
                    // A generic command PASS does not grant source/operations/QA approval.
                    && self
                        .owner_qa_prerequisite_admission(&envelope.evidence_refs)
                        .is_ok()
            }
        };
        let signal_kind = envelope.signal_kind;
        if accepted && signal_kind == AdaptiveRuntimeSignalKind::MechanicalValidation {
            if let Err(blocker) =
                crate::adaptive_worker::preflight_mechanical_or_owned_preview_target(
                    &self.adaptive_effort.worker_context,
                    self.adaptive_effort.assignment_preflight.as_ref(),
                    self.adaptive_effort.gate_ledger.as_ref(),
                    self.config.cwd.as_path(),
                )
            {
                self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Consumed {
                    source_turn_id: source_turn_id.to_string(),
                });
                if self.adaptive_effort.validation_targeted_retest_required
                    && self.adaptive_effort.assignment_preflight.is_some()
                {
                    self.wait_for_repair_checkpoint(source_turn_id, &blocker);
                    return true;
                }
                self.adaptive_effort.last_outcome =
                    Some(crate::adaptive_policy::AdaptiveOutcome::Unknown);
                self.adaptive_effort.last_failure_kind =
                    Some(crate::adaptive_policy::AdaptiveFailureKind::OwnerDecision);
                self.add_info_message(blocker, None);
                self.latch_workflow_terminal(source_turn_id, AdaptiveWorkflowTerminal::Blocked);
                return true;
            }
        }
        // Evaluate the READY refusal while the trusted envelope is still
        // borrowed. A later pending-signal state change must not keep a
        // reference into the previous signal alive or relax any evidence gate.
        let missing_ready_prerequisites =
            (!accepted && signal_kind == AdaptiveRuntimeSignalKind::ReadyForOwnerQa).then(|| {
                self.owner_qa_prerequisite_admission(&envelope.evidence_refs)
                    .err()
                    .unwrap_or_else(|| {
                        "current-turn independent validation evidence was not accepted".to_string()
                    })
            });
        self.adaptive_effort.pending_signal = Some(if accepted {
            AdaptivePendingSignal::Consumed {
                source_turn_id: source_turn_id.to_string(),
            }
        } else {
            AdaptivePendingSignal::Cancelled {
                source_turn_id: source_turn_id.to_string(),
            }
        });
        if !accepted {
            if let Some(missing) = missing_ready_prerequisites {
                // Failure to meet a gate is not permission to escalate, rerun
                // a finished test or latch an unverified terminal.
                self.add_info_message(
                    format!(
                        "CodexDD READY_FOR_OWNER_QA withheld: {missing}. Source evidence is preserved; obtain the missing independent, authorized prerequisite evidence before retrying READY."
                    ),
                    None,
                );
                self.save_adaptive_effort_for_current_thread();
                return false;
            }
            if signal_kind == AdaptiveRuntimeSignalKind::ImplementationWork
                && implementation_work_failure.is_some()
                && implementation_work_profile_allowed
                && !implementation_work_budget_available
            {
                self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Consumed {
                    source_turn_id: source_turn_id.to_string(),
                });
                self.add_info_message(
                    format!(
                        "CodexDD validation repair budget exhausted\n  Repair cycles used: {}/{}\n  Failure fingerprint: {}\n  Result: automatic source-changing repair is blocked; owner review is required.",
                        self.adaptive_effort.validation_repair_cycles_used,
                        crate::chatwidget::adaptive_effort::CODEXDD_VALIDATION_REPAIR_LIMIT,
                        implementation_work_failure
                            .as_ref()
                            .map(|(_, fingerprint)| fingerprint.as_str())
                            .unwrap_or("unknown"),
                    ),
                    None,
                );
                self.latch_workflow_terminal(source_turn_id, AdaptiveWorkflowTerminal::Blocked);
                return true;
            }
            if self.stop_for_unhanded_codexdd_product_failure(source_turn_id) {
                return true;
            }
            if self.native_failure_pressure_available(source_turn_id) {
                self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Consumed {
                    source_turn_id: source_turn_id.to_string(),
                });
                self.apply_capability_signal_with_report(
                    source_turn_id,
                    AUTO_FAILURE_PRESSURE_DIAGNOSTIC,
                );
                return true;
            }
            self.save_adaptive_effort_for_current_thread();
            return false;
        }

        match signal_kind {
            AdaptiveRuntimeSignalKind::Complexity => {
                let Some(complexity_class) = complexity_class else {
                    self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Cancelled {
                        source_turn_id: source_turn_id.to_string(),
                    });
                    self.save_adaptive_effort_for_current_thread();
                    return false;
                };
                self.apply_adaptive_complexity_floor(source_turn_id, complexity_class);
            }
            AdaptiveRuntimeSignalKind::Capability => {
                let Some(capability_diagnostic) = capability_diagnostic.as_deref() else {
                    self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Cancelled {
                        source_turn_id: source_turn_id.to_string(),
                    });
                    self.save_adaptive_effort_for_current_thread();
                    return false;
                };
                self.apply_capability_signal_with_report(source_turn_id, capability_diagnostic);
            }
            AdaptiveRuntimeSignalKind::MechanicalValidation => self
                .apply_adaptive_implementation_phase(
                    source_turn_id,
                    AdaptiveImplementationPhase::MechanicalValidation,
                ),
            AdaptiveRuntimeSignalKind::ImplementationWork => {
                let Some((_, fingerprint)) = implementation_work_failure else {
                    self.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Cancelled {
                        source_turn_id: source_turn_id.to_string(),
                    });
                    self.save_adaptive_effort_for_current_thread();
                    return false;
                };
                self.adaptive_effort
                    .record_validation_repair_cycle(fingerprint);
                self.apply_adaptive_implementation_phase(
                    source_turn_id,
                    AdaptiveImplementationPhase::Implementation,
                );
            }
            // READY_FOR_VALIDATION is a hard handoff boundary for the current
            // Implementation/Repair Worker. Validation must run in a fresh,
            // independently bound Worker thread; never mutate this Worker's
            // authority or admit another same-thread adaptive successor.
            AdaptiveRuntimeSignalKind::ReadyForValidation => {
                self.adaptive_effort.clear_validation_repair_state();
                self.latch_workflow_terminal(
                    source_turn_id,
                    AdaptiveWorkflowTerminal::ReadyForValidation,
                );
                if let Some(worker_binding) = self.automatic_validation_binding() {
                    let origin = self.thread_id.zip(
                        self.automatic_validation_source_sha(&worker_binding)
                            .map(str::to_string),
                    );
                    if let Some((origin_thread_id, source_sha)) = origin {
                        self.app_event_tx.send(AppEvent::StartAutomaticValidation {
                            origin_thread_id,
                            source_sha,
                            worker_binding,
                        });
                    } else {
                        self.add_info_message(
                            "SETUP_BLOCKED: automatic independent Validator requires an exact owner-authorized source, scope and gate ledger; no unpinned Validation Worker started."
                                .to_string(),
                            None,
                        );
                    }
                }
            }
            AdaptiveRuntimeSignalKind::RepairRequired => self
                .latch_workflow_terminal(source_turn_id, AdaptiveWorkflowTerminal::RepairRequired),
            AdaptiveRuntimeSignalKind::ReadyForOwnerQa => self
                .latch_workflow_terminal(source_turn_id, AdaptiveWorkflowTerminal::ReadyForOwnerQa),
        }
        true
    }

    fn apply_capability_signal_with_report(&mut self, source_turn_id: &str, diagnostic: &str) {
        if diagnostic == AUTO_FAILURE_PRESSURE_DIAGNOSTIC
            && let Some((from, to)) = self.model_escalation_boundary()
        {
            self.adaptive_effort.unfinished_turn_pressure = 0;
            self.adaptive_effort.last_processed_terminal_turn_id = Some(source_turn_id.to_string());
            self.adaptive_effort.pending_attempt = None;
            self.adaptive_effort.successor_admission = None;
            self.adaptive_effort.last_outcome = None;
            self.adaptive_effort.last_failure_kind = None;
            self.add_info_message(
                format!(
                    "Adaptive model escalation withheld\n  From: {} {:?}\n  Proposed: {} {:?}\n  Native failure pressure: {}/{}\n  Required: a fresh trusted Capability report explaining why stronger model capability is required. Two failed tools alone can raise effort inside one model family, but cannot authorize a model-family jump.",
                    from.family.model(),
                    from.effort,
                    to.family.model(),
                    to.effort,
                    ADAPTIVE_FAILURE_PRESSURE_THRESHOLD,
                    ADAPTIVE_FAILURE_PRESSURE_THRESHOLD,
                ),
                None,
            );
            self.save_adaptive_effort_for_current_thread();
            return;
        }

        if let Some(report) = self.model_escalation_report(diagnostic) {
            self.add_info_message(report, None);
        }
        self.apply_adaptive_terminal_signal(
            source_turn_id,
            crate::adaptive_policy::AdaptiveOutcomeSignal::Failure(
                crate::adaptive_policy::AdaptiveFailureKind::Capability,
            ),
        );
    }

    fn model_escalation_boundary(&self) -> Option<(AdaptiveRoute, AdaptiveRoute)> {
        let state = &self.adaptive_effort;
        let (Some(starting_family), Some(current_family), Some(current_effort)) = (
            state.starting_family,
            state.current_family,
            state.current_effort,
        ) else {
            return None;
        };
        let from = AdaptiveRoute {
            family: current_family,
            effort: current_effort,
        };
        let AdaptiveTransition::EscalateModel(to) = next_route(starting_family, from) else {
            return None;
        };
        Some((from, to))
    }

    fn model_escalation_report(&self, diagnostic: &str) -> Option<String> {
        let (from, to) = self.model_escalation_boundary()?;
        Some(format!(
            "Adaptive model escalation report\n  From: {} {:?}\n  To: {} {:?}\n  Why: {}",
            from.family.model(),
            from.effort,
            to.family.model(),
            to.effort,
            diagnostic.trim(),
        ))
    }

    fn native_failure_pressure_available(&self, source_turn_id: &str) -> bool {
        self.thread_id.is_some_and(|thread_id| {
            self.adaptive_effort.enabled
                && !self.adaptive_effort.paused_by_user
                && self.adaptive_effort.workflow_terminal.is_none()
                && self
                    .adaptive_effort
                    .evidence_registry
                    .failure_pressure_for_turn(thread_id, source_turn_id)
                    >= ADAPTIVE_FAILURE_PRESSURE_THRESHOLD
        })
    }

    /// Explicit prerequisite identity and independent Validator requirements
    /// are checked separately from a same-turn successful tool response.
    /// 3C.1a deliberately refuses positive READY until actual validated
    /// independent + optional runtime-health receipts can be admitted.
    pub(super) fn owner_qa_prerequisite_admission(
        &self,
        evidence_refs: &[String],
    ) -> Result<(), String> {
        self.owner_qa_prerequisite_admission_with_runtime(evidence_refs, None)
    }

    /// A host-verified runtime port may be excluded only during the exact
    /// one-use QA callback, never from ordinary evidence-backed READY checks.
    fn owner_qa_prerequisite_admission_with_runtime(
        &self,
        evidence_refs: &[String],
        host_verified_port: Option<u16>,
    ) -> Result<(), String> {
        let state = &self.adaptive_effort;
        if state.worker_context.role != AdaptiveWorkerRole::Validation
            || !state.worker_assignment_locked
        {
            return Err("independent Validation Worker is not first-assignment locked".to_string());
        }
        let scope = state
            .worker_context
            .authorized_scope
            .as_deref()
            .filter(|scope| !scope.trim().is_empty())
            .ok_or_else(|| "authorized Validation scope is missing".to_string())?;
        let pin = state
            .assignment_preflight
            .as_ref()
            .ok_or_else(|| "Validation Worker has no exact authorized source pin".to_string())?;
        let ledger = state
            .gate_ledger
            .as_ref()
            .ok_or_else(|| "owner-required gate ledger is not bound to this Worker".to_string())?;
        if !ledger.matches_authorized_source(
            scope,
            std::path::Path::new(&pin.source_root),
            &pin.source_sha,
        ) {
            return Err(
                "required gates do not match the assigned source SHA/worktree/scope".to_string(),
            );
        }
        if self.thread_id.is_none_or(|review_thread| {
            state
                .review_origin_thread_id
                .is_none_or(|source_thread| source_thread == review_thread)
        }) {
            return Err(
                "current Validation Worker lacks a distinct authenticated source handoff"
                    .to_string(),
            );
        }
        if !ledger.independent_review_referenced_by(&state.evidence_registry, evidence_refs) {
            return Err(
                "READY signal must cite a current Core-native independent review receipt"
                    .to_string(),
            );
        }
        let mut outstanding = ledger.outstanding(&state.evidence_registry);
        if let Some(port) = host_verified_port {
            if ledger.single_pending_owned_runtime_health_port() != Some(port)
                || !ledger.authorizes_runtime_health_port(
                    scope,
                    std::path::Path::new(&pin.source_root),
                    &pin.source_sha,
                    port,
                )
            {
                return Err(
                    "Core-reviewed runtime port does not match original authorized gate"
                        .to_string(),
                );
            }
            let runtime_gate =
                crate::adaptive_gate_prerequisites::AdaptiveRequiredGate::OwnedRuntimeHealth(vec![
                    port,
                ]);
            if !outstanding.iter().any(|entry| {
                entry.gate == runtime_gate
                    && entry.state == crate::adaptive_gate_prerequisites::AdaptiveGateState::Pending
            }) {
                return Err("runtime-health requirement is blocked or not pending".to_string());
            }
            outstanding.retain(|entry| entry.gate != runtime_gate);
        }
        if !outstanding.is_empty() {
            let details = outstanding
                .iter()
                .map(|gate| format!("{:?}: {:?}", gate.gate, gate.state))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!("required gates are pending or blocked: {details}"));
        }
        Ok(())
    }

    fn valid_evidence_refs(
        &self,
        evidence_refs: &[String],
        expected: AdaptiveEvidenceOutcome,
    ) -> bool {
        let Some(thread_id) = self.thread_id else {
            return false;
        };
        !evidence_refs.is_empty()
            && evidence_refs.iter().all(|evidence_id| {
                self.adaptive_effort
                    .evidence_registry
                    .validate_outcome(evidence_id, thread_id, expected)
                    .is_ok()
            })
    }

    /// Consume the host's response from the live embedded Core request, once,
    /// bound to the same terminalized Validation turn and original source.
    /// The response is never inserted into the model evidence registry or
    /// restored from a serialized checkpoint. Any refusal leaves QA pending.
    pub(crate) fn complete_owned_runtime_qa_review(
        &mut self,
        validation_thread_id: codex_protocol::ThreadId,
        origin_thread_id: codex_protocol::ThreadId,
        source_turn_id: &str,
        review_request_id: uuid::Uuid,
        result: Result<codex_app_server_protocol::ThreadOwnedRuntimeHealthReviewResponse, String>,
    ) {
        let matches_pending = self
            .adaptive_effort
            .pending_owned_runtime_qa
            .as_ref()
            .is_some_and(|pending| {
                pending.review_request_id == review_request_id
                    && pending.validation_thread_id == validation_thread_id
                    && pending.origin_thread_id == origin_thread_id
                    && pending.source_turn_id == source_turn_id
            });
        if !matches_pending {
            return;
        }
        let Some(pending) = self.adaptive_effort.pending_owned_runtime_qa.take() else {
            return;
        };
        let valid_context = self.thread_id == Some(validation_thread_id)
            && self.adaptive_effort.review_origin_thread_id == Some(origin_thread_id)
            && self.turn_lifecycle.last_turn_id.as_deref() == Some(source_turn_id)
            && !self.turn_lifecycle.agent_turn_running
            && self.adaptive_effort.workflow_terminal.is_none()
            && self.adaptive_effort.worker_context.role == AdaptiveWorkerRole::Validation
            && matches!(
                self.adaptive_effort.pending_signal.as_ref(),
                Some(AdaptivePendingSignal::Consumed { source_turn_id: accepted_turn })
                    if accepted_turn == source_turn_id
            );
        let verified = if !valid_context {
            Err("SETUP_BLOCKED: QA turn or Worker identity changed".to_string())
        } else {
            result.and_then(|observation| {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| "SETUP_BLOCKED: QA clock unavailable".to_string())?
                    .as_millis() as u64;
                let observation_id =
                    uuid::Uuid::parse_str(&observation.observation_id).map_err(|_| {
                        "SETUP_BLOCKED: malformed Core observation identity".to_string()
                    })?;
                let same_root = std::path::Path::new(&observation.source_root)
                    .canonicalize()
                    .ok()
                    .zip(
                        std::path::Path::new(&pending.expected_root)
                            .canonicalize()
                            .ok(),
                    )
                    .is_some_and(|(observed, expected)| observed == expected);
                if observation_id.is_nil()
                    || observation.owner_pid == 0
                    || observation.approved_port != pending.approved_port
                    || !observation
                        .source_sha
                        .eq_ignore_ascii_case(&pending.expected_sha)
                    || !same_root
                    || now_ms
                        .checked_sub(observation.observed_at_ms)
                        .is_none_or(|age| age > 5_000)
                {
                    return Err(
                        "SETUP_BLOCKED: Core observation is stale or mismatches original owner"
                            .to_string(),
                    );
                }
                self.owner_qa_prerequisite_admission_with_runtime(
                    &pending.evidence_refs,
                    Some(pending.approved_port),
                )
            })
        };
        match verified {
            Ok(()) => {
                // Do not store the successful observation. Readiness is a
                // single terminal transition after current native revalidation.
                self.latch_workflow_terminal(
                    source_turn_id,
                    AdaptiveWorkflowTerminal::ReadyForOwnerQa,
                );
            }
            Err(reason) => {
                self.add_info_message(
                    format!(
                        "CodexDD READY_FOR_OWNER_QA withheld: {reason}. Core-owned runtime and independent gates remain required; no health PASS was persisted."
                    ),
                    None,
                );
                self.save_adaptive_effort_for_current_thread();
            }
        }
    }

    fn latch_workflow_terminal(
        &mut self,
        source_turn_id: &str,
        terminal: AdaptiveWorkflowTerminal,
    ) {
        self.adaptive_effort.pending_owned_runtime_qa = None;
        self.adaptive_effort.workflow_terminal = Some(terminal);
        self.adaptive_effort.unfinished_turn_pressure = 0;
        self.adaptive_effort.consecutive_no_native_progress_turns = 0;
        self.adaptive_effort.last_processed_terminal_turn_id = Some(source_turn_id.to_string());
        self.adaptive_effort.pending_attempt = None;
        self.adaptive_effort.successor_admission = None;
        self.save_adaptive_effort_for_current_thread();
        if terminal == AdaptiveWorkflowTerminal::ReadyForOwnerQa
            && let Some(thread_id) = self.thread_id
        {
            self.app_event_tx.send(AppEvent::PersistWorkflowState {
                thread_id,
                operation:
                    codex_app_server_protocol::ThreadWorkflowStateOperation::SetReadyForOwnerQa,
                source_turn_id: Some(source_turn_id.to_string()),
                adaptive_state: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adaptive_policy::AdaptiveEffort;
    use crate::adaptive_policy::AdaptiveFamily;
    use crate::chatwidget::tests::make_chatwidget_manual_with_sender;
    use codex_app_server_protocol::AdaptiveRuntimeSignalEnvelope;
    use codex_app_server_protocol::AdaptiveRuntimeSignalNotification;
    use codex_app_server_protocol::CommandExecutionSource;
    use codex_app_server_protocol::CommandExecutionStatus;
    use codex_app_server_protocol::DynamicToolCallStatus;
    use codex_app_server_protocol::ItemCompletedNotification;
    use codex_app_server_protocol::ThreadItem;
    use codex_utils_absolute_path::AbsolutePathBuf;

    #[tokio::test]
    async fn codexdd_046_3d1g_forged_qa_response_without_host_request_refuses() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let validator = ThreadId::new();
        let original = ThreadId::new();
        chat.thread_id = Some(validator);
        chat.complete_owned_runtime_qa_review(
            validator,
            original,
            "forged-qa",
            uuid::Uuid::new_v4(),
            Ok(
                codex_app_server_protocol::ThreadOwnedRuntimeHealthReviewResponse {
                    source_root: std::env::temp_dir().display().to_string(),
                    source_sha: "a".repeat(40),
                    approved_port: 4431,
                    owner_pid: 777,
                    observed_at_ms: 1,
                    observation_id: uuid::Uuid::new_v4().to_string(),
                },
            ),
        );
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        assert!(chat.adaptive_effort.pending_owned_runtime_qa.is_none());
    }

    #[tokio::test]
    async fn codexdd_046_3d1g_late_or_replayed_core_qa_token_refuses() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let validator = ThreadId::new();
        let original = ThreadId::new();
        let correlation = uuid::Uuid::new_v4();
        let source_root = tempfile::tempdir().expect("disposable authorized source");
        chat.thread_id = Some(validator);
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Validation;
        chat.adaptive_effort.review_origin_thread_id = Some(original);
        chat.turn_lifecycle.last_turn_id = Some("review-turn".to_string());
        chat.turn_lifecycle.agent_turn_running = false;
        chat.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Consumed {
            source_turn_id: "review-turn".to_string(),
        });
        chat.adaptive_effort.pending_owned_runtime_qa = Some(AdaptiveOwnedRuntimeQaWait {
            review_request_id: correlation,
            validation_thread_id: validator,
            origin_thread_id: original,
            source_turn_id: "review-turn".to_string(),
            evidence_refs: vec!["independent-native-review".to_string()],
            expected_root: source_root.path().display().to_string(),
            expected_sha: "a".repeat(40),
            approved_port: 4431,
        });
        let late = codex_app_server_protocol::ThreadOwnedRuntimeHealthReviewResponse {
            source_root: source_root.path().display().to_string(),
            source_sha: "a".repeat(40),
            approved_port: 4431,
            owner_pid: 777,
            observed_at_ms: 1,
            observation_id: uuid::Uuid::new_v4().to_string(),
        };
        // A foreign nonce cannot consume the current QA request.
        chat.complete_owned_runtime_qa_review(
            validator,
            original,
            "review-turn",
            uuid::Uuid::new_v4(),
            Ok(late.clone()),
        );
        assert!(chat.adaptive_effort.pending_owned_runtime_qa.is_some());
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        // An old Core observation also refuses, and consumes the correlation.
        chat.complete_owned_runtime_qa_review(
            validator,
            original,
            "review-turn",
            correlation,
            Ok(late.clone()),
        );
        assert!(chat.adaptive_effort.pending_owned_runtime_qa.is_none());
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        // Replaying the response cannot recover READY after the first use.
        chat.complete_owned_runtime_qa_review(
            validator,
            original,
            "review-turn",
            correlation,
            Ok(late),
        );
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
    }

    fn command_evidence(
        thread_id: ThreadId,
        turn_id: &str,
        item_id: &str,
        status: CommandExecutionStatus,
        exit_code: i32,
    ) -> ItemCompletedNotification {
        ItemCompletedNotification {
            item: ThreadItem::CommandExecution {
                model_context: None,
                sandbox_type: None,
                id: item_id.to_string(),
                plugin_id: None,
                script_path: None,
                command: "review command".to_string(),
                cwd: AbsolutePathBuf::from_absolute_path(std::env::current_dir().expect("cwd"))
                    .expect("absolute cwd")
                    .into(),
                process_id: None,
                source: CommandExecutionSource::Agent,
                status,
                command_actions: Vec::new(),
                aggregated_output: None,
                exit_code: Some(exit_code),
                duration_ms: Some(1),
            },
            thread_id: thread_id.to_string(),
            turn_id: turn_id.to_string(),
            completed_at_ms: 1,
        }
    }

    fn validation_evidence(
        thread_id: ThreadId,
        turn_id: &str,
        item_id: &str,
        profile: &str,
        success: bool,
    ) -> ItemCompletedNotification {
        ItemCompletedNotification {
            item: ThreadItem::DynamicToolCall {
                id: item_id.to_string(),
                namespace: None,
                tool: crate::adaptive_evidence::CODEXDD_VALIDATION_TOOL_NAME.to_string(),
                arguments: serde_json::json!({ "profile": profile }),
                status: DynamicToolCallStatus::Completed,
                content_items: None,
                success: Some(success),
                duration_ms: Some(1),
            },
            thread_id: thread_id.to_string(),
            turn_id: turn_id.to_string(),
            completed_at_ms: 1,
        }
    }

    fn failed_validation_evidence(
        thread_id: ThreadId,
        turn_id: &str,
        item_id: &str,
        profile: &str,
        fingerprint: &str,
    ) -> ItemCompletedNotification {
        ItemCompletedNotification {
            item: ThreadItem::DynamicToolCall {
                id: item_id.to_string(),
                namespace: None,
                tool: crate::adaptive_evidence::CODEXDD_VALIDATION_TOOL_NAME.to_string(),
                arguments: serde_json::json!({
                    "profile": profile,
                    "failure_fingerprint": fingerprint,
                }),
                status: DynamicToolCallStatus::Completed,
                content_items: None,
                success: Some(false),
                duration_ms: Some(1),
            },
            thread_id: thread_id.to_string(),
            turn_id: turn_id.to_string(),
            completed_at_ms: 1,
        }
    }

    #[tokio::test]
    async fn missing_node_profile_blocks_mechanical_without_retry_or_false_handoff() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "node-profile-unavailable";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("breakwater/Z-A0.55E tooling integration".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        // This built-in error is never a native PASS or a repairable test FAIL.
        chat.register_adaptive_evidence(&ItemCompletedNotification {
            item: ThreadItem::DynamicToolCall {
                id: "missing-profile-call".to_string(),
                namespace: None,
                tool: crate::adaptive_evidence::CODEXDD_VALIDATION_TOOL_NAME.to_string(),
                arguments: serde_json::json!({
                    "profile": "work_packet",
                    "result": "error",
                    "run_id": "blocked-run",
                    "branch": "codex/tooling/validation-evidence-retention",
                    "head_sha": "65ee0ba1fc79a5711e93d8fcf0f4672954344ea6",
                    "log_path": "C:\\codexdd\\validation\\blocked-run\\validation.log",
                    "failure_fingerprint": null
                }),
                status: DynamicToolCallStatus::Completed,
                content_items: None,
                success: Some(false),
                duration_ms: Some(1),
            },
            thread_id: thread_id.to_string(),
            turn_id: turn_id.to_string(),
            completed_at_ms: 1,
        });

        assert_eq!(
            chat.adaptive_effort
                .validation_status
                .as_ref()
                .map(|s| s.result.as_str()),
            Some("error")
        );
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.apply_adaptive_unfinished_authorized_turn(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 1);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn missing_native_progress_blocks_before_runaway_adaptive_escalation() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        chat.thread_id = Some(ThreadId::new());
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("isolated Node LVO smoke; no source edits".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Routine);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::Implementation);
        chat.turn_lifecycle.agent_turn_running = false;

        for (index, turn_id) in ["no-tool-1", "no-tool-2", "no-tool-3"].iter().enumerate() {
            chat.turn_lifecycle.last_turn_id = Some((*turn_id).to_string());
            assert!(chat.apply_adaptive_unfinished_authorized_turn(turn_id));
            if index < 2 {
                assert_eq!(chat.adaptive_effort.workflow_terminal, None);
                assert_eq!(
                    chat.adaptive_effort.consecutive_no_native_progress_turns,
                    (index + 1) as u8
                );
            }
        }
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 3);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn genuine_native_activity_resets_no_progress_streak() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("bounded ongoing implementation".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::Implementation);
        chat.turn_lifecycle.agent_turn_running = false;

        assert!(chat.apply_adaptive_unfinished_authorized_turn("no-tool-1"));
        assert_eq!(chat.adaptive_effort.consecutive_no_native_progress_turns, 1);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 1);

        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            "native-work-2",
            "native-work-command",
            CommandExecutionStatus::Completed,
            0,
        ));
        assert!(chat.apply_adaptive_unfinished_authorized_turn("native-work-2"));
        assert_eq!(chat.adaptive_effort.consecutive_no_native_progress_turns, 0);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);

        assert!(chat.apply_adaptive_unfinished_authorized_turn("no-tool-3"));
        assert_eq!(chat.adaptive_effort.consecutive_no_native_progress_turns, 1);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 1);
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
    }

    #[tokio::test]
    async fn codexdd_046_3b4_c03_productive_native_turns_do_not_escalate_effort() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("bounded productive multi-turn implementation".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::Implementation);
        chat.turn_lifecycle.agent_turn_running = false;

        let initial_family = chat.adaptive_effort.current_family;
        let initial_effort = chat.adaptive_effort.current_effort;
        let initial_attempt = chat.adaptive_effort.attempt_number;
        for index in 0..12 {
            let turn = format!("productive-turn-{index}");
            let item = format!("productive-native-command-{index}");
            chat.register_adaptive_evidence(&command_evidence(
                thread_id,
                &turn,
                &item,
                CommandExecutionStatus::Completed,
                0,
            ));
            assert!(chat.apply_adaptive_unfinished_authorized_turn(&turn));
            assert_eq!(chat.adaptive_effort.consecutive_no_native_progress_turns, 0);
            assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);
            assert_eq!(chat.adaptive_effort.current_family, initial_family);
            assert_eq!(chat.adaptive_effort.current_effort, initial_effort);
            assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        }
        assert_eq!(chat.adaptive_effort.attempt_number, initial_attempt + 12);
    }

    #[tokio::test]
    async fn codexdd_046_3b4_c05_replayed_turn_refuses_but_new_native_progress_continues() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("bounded replay-refusal and native progress".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::Implementation);
        chat.adaptive_effort.attempt_number = 2;
        chat.adaptive_effort.unfinished_turn_pressure = 1;
        chat.adaptive_effort.last_processed_terminal_turn_id =
            Some("already-counted-turn".to_string());
        chat.turn_lifecycle.agent_turn_running = false;
        let before_route = (
            chat.adaptive_effort.current_family,
            chat.adaptive_effort.current_effort,
        );
        assert!(!chat.apply_adaptive_unfinished_authorized_turn("already-counted-turn"));
        assert_eq!(chat.adaptive_effort.attempt_number, 2);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 1);
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            "fresh-native-turn",
            "fresh-native-command",
            CommandExecutionStatus::Completed,
            0,
        ));
        assert!(chat.apply_adaptive_unfinished_authorized_turn("fresh-native-turn"));
        assert_eq!(chat.adaptive_effort.attempt_number, 3);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);
        assert_eq!(chat.adaptive_effort.consecutive_no_native_progress_turns, 0);
        assert_eq!(
            (
                chat.adaptive_effort.current_family,
                chat.adaptive_effort.current_effort
            ),
            before_route
        );
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
    }

    #[tokio::test]
    async fn control_only_tool_lookups_do_not_mask_implementation_stall() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("Node LVO missing native tool exposure".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Routine);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::Implementation);
        chat.turn_lifecycle.agent_turn_running = false;

        for (index, turn_id) in ["lookup-1", "lookup-2", "lookup-3"].iter().enumerate() {
            chat.register_adaptive_evidence(&ItemCompletedNotification {
                item: ThreadItem::DynamicToolCall {
                    id: format!("control-lookup-{index}"),
                    namespace: None,
                    tool: "get_context_remaining".to_string(),
                    arguments: serde_json::json!({}),
                    status: DynamicToolCallStatus::Completed,
                    content_items: None,
                    success: Some(true),
                    duration_ms: Some(1),
                },
                thread_id: thread_id.to_string(),
                turn_id: (*turn_id).to_string(),
                completed_at_ms: 1,
            });
            assert!(chat.apply_adaptive_unfinished_authorized_turn(turn_id));
        }

        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
    }

    #[tokio::test]
    async fn shell_inspection_cannot_extend_missing_native_lvo_tool_loop() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("isolated mechanical validation tool exposure".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Routine);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = false;

        for (index, turn_id) in ["lookup-1", "lookup-2", "lookup-3"].iter().enumerate() {
            chat.register_adaptive_evidence(&command_evidence(
                thread_id,
                turn_id,
                &format!("shell-inspection-{index}"),
                CommandExecutionStatus::Completed,
                0,
            ));
            assert!(chat.apply_adaptive_unfinished_authorized_turn(turn_id));
        }
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn pinned_benchmark_refuses_mechanical_transition_before_tool_execution() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "pinned-benchmark-no-mechanical";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("bounded benchmark".to_string());
        chat.adaptive_effort.assignment_preflight =
            Some(crate::adaptive_worker::AdaptiveWorkerPreflight {
                task_kind: crate::adaptive_worker::AdaptiveTaskKind::Benchmark,
                source_root: "not-used-in-benchmark-rejection".to_string(),
                source_sha: "a".repeat(40),
            });
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::Implementation);
        chat.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Pending(
            AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::MechanicalValidation,
                evidence_refs: Vec::new(),
                diagnostic_note: None,
            },
        ));
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(
            chat.adaptive_effort.implementation_phase,
            Some(AdaptiveImplementationPhase::Implementation)
        );
    }

    #[tokio::test]
    async fn accepted_complexity_with_missing_phase_can_report_mechanical_validation() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "trusted-missing-implementation-phase";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("isolated native LVO acceptance".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase = None;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::MechanicalValidation,
                evidence_refs: Vec::new(),
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.implementation_phase,
            Some(AdaptiveImplementationPhase::MechanicalValidation)
        );
        assert!(chat.adaptive_effort.pending_attempt.is_some());
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
    }

    #[tokio::test]
    async fn missing_phase_does_not_skip_unaccepted_complexity_or_worker_binding() {
        for (complexity, role, scope) in [
            (
                None,
                AdaptiveWorkerRole::Implementation,
                Some("isolated acceptance".to_string()),
            ),
            (
                Some(AdaptiveComplexityClass::Standard),
                AdaptiveWorkerRole::Validation,
                Some("isolated acceptance".to_string()),
            ),
            (
                Some(AdaptiveComplexityClass::Standard),
                AdaptiveWorkerRole::Implementation,
                None,
            ),
        ] {
            let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
            let thread_id = ThreadId::new();
            let turn_id = "untrusted-missing-phase";
            chat.thread_id = Some(thread_id);
            chat.dispatch_adaptive_command("astra");
            chat.adaptive_effort.worker_context.role = role;
            chat.adaptive_effort.worker_context.authorized_scope = scope;
            chat.adaptive_effort.complexity_class = complexity;
            chat.adaptive_effort.implementation_phase = None;
            chat.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Pending(
                AdaptiveRuntimeSignalEnvelope {
                    source_turn_id: turn_id.to_string(),
                    signal_kind: AdaptiveRuntimeSignalKind::MechanicalValidation,
                    evidence_refs: Vec::new(),
                    diagnostic_note: None,
                },
            ));
            assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
            assert_ne!(
                chat.adaptive_effort.implementation_phase,
                Some(AdaptiveImplementationPhase::MechanicalValidation)
            );
            assert!(chat.adaptive_effort.pending_attempt.is_none());
        }
    }

    #[tokio::test]
    async fn trusted_mechanical_handoff_recovers_after_one_unfinished_turn() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "trusted-recovered-handoff";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("isolate missing tool exposure".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Routine);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::Implementation);
        chat.adaptive_effort.unfinished_turn_pressure = 1;
        chat.adaptive_effort.consecutive_no_native_progress_turns = 1;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::MechanicalValidation,
                evidence_refs: Vec::new(),
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.implementation_phase,
            Some(AdaptiveImplementationPhase::MechanicalValidation)
        );
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);
        assert_eq!(chat.adaptive_effort.consecutive_no_native_progress_turns, 0);
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        assert!(chat.adaptive_effort.pending_attempt.is_some());
    }

    #[tokio::test]
    async fn nonrepairable_profile_error_overrides_capability_pressure_and_green_signal() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "profile-error-before-terminal";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope = Some("bounded Node fix".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&validation_evidence(
            thread_id,
            turn_id,
            "profile-error",
            "work_packet",
            false,
        ));
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "diagnostic-failed",
            CommandExecutionStatus::Failed,
            1,
        ));
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Pending(ref signal))
                if signal.signal_kind == AdaptiveRuntimeSignalKind::Capability
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                evidence_refs: vec!["profile-error".to_string()],
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 1);
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
    }

    #[tokio::test]
    async fn product_failures_and_other_turns_do_not_trigger_configuration_block() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "current-mechanical-turn";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope = Some("bounded tests".to_string());
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&failed_validation_evidence(
            thread_id,
            turn_id,
            "repairable-test-failure",
            "work_packet",
            "v1:work_packet:core-adaptive-tests",
        ));
        chat.register_adaptive_evidence(&validation_evidence(
            thread_id,
            "previous-mechanical-turn",
            "prior-error",
            "work_packet",
            false,
        ));
        assert!(!chat.stop_for_nonrepairable_codexdd_profile_error(turn_id));
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
    }

    #[tokio::test]
    async fn capability_signal_requires_nonblank_diagnostic_report() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "capability-without-report";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope = Some("bounded repair".to_string());
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::Capability,
                evidence_refs: Vec::new(),
                diagnostic_note: Some("   ".to_string()),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.current_family,
            Some(AdaptiveFamily::Luna)
        );
        assert_eq!(
            chat.adaptive_effort.current_effort,
            Some(AdaptiveEffort::Low)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 1);
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Cancelled { .. })
        ));
    }

    #[tokio::test]
    async fn diagnostic_capability_signal_can_cross_model_family_boundary() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "luna-high-capability-report";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope = Some("bounded repair".to_string());
        chat.adaptive_effort.current_family = Some(AdaptiveFamily::Luna);
        chat.adaptive_effort.current_effort = Some(AdaptiveEffort::High);
        chat.adaptive_effort.attempt_number = 5;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::Capability,
                evidence_refs: Vec::new(),
                diagnostic_note: Some(
                    "Current model repeatedly failed the bounded implementation step.".to_string(),
                ),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.current_family,
            Some(AdaptiveFamily::Sol)
        );
        assert_eq!(
            chat.adaptive_effort.current_effort,
            Some(AdaptiveEffort::Low)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 6);
        assert_eq!(
            chat.adaptive_effort.last_failure_kind,
            Some(crate::adaptive_policy::AdaptiveFailureKind::Capability)
        );
    }

    #[tokio::test]
    async fn trusted_capability_reports_cross_each_gpt61_family_boundary() {
        for (from_family, to_family, turn_id) in [
            (
                AdaptiveFamily::Sol,
                AdaptiveFamily::Sol61,
                "sol-high-to-sol61",
            ),
            (
                AdaptiveFamily::Sol61,
                AdaptiveFamily::Astra,
                "sol61-high-to-astra",
            ),
        ] {
            let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
            let thread_id = ThreadId::new();
            chat.thread_id = Some(thread_id);
            chat.dispatch_adaptive_command("astra");
            chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
            chat.adaptive_effort.worker_context.authorized_scope =
                Some("bounded family-boundary proof".to_string());
            chat.adaptive_effort.current_family = Some(from_family);
            chat.adaptive_effort.current_effort = Some(AdaptiveEffort::High);
            chat.adaptive_effort.attempt_number = 8;
            chat.turn_lifecycle.agent_turn_running = true;
            chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

            chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
                thread_id: thread_id.to_string(),
                signal: AdaptiveRuntimeSignalEnvelope {
                    source_turn_id: turn_id.to_string(),
                    signal_kind: AdaptiveRuntimeSignalKind::Capability,
                    evidence_refs: Vec::new(),
                    diagnostic_note: Some(
                        "The current family cannot satisfy the bounded implementation constraint."
                            .to_string(),
                    ),
                },
            });

            chat.turn_lifecycle.agent_turn_running = false;
            assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
            assert_eq!(chat.adaptive_effort.current_family, Some(to_family));
            assert_eq!(
                chat.adaptive_effort.current_effort,
                Some(AdaptiveEffort::Low)
            );
            assert_eq!(
                chat.adaptive_effort.last_failure_kind,
                Some(crate::adaptive_policy::AdaptiveFailureKind::Capability)
            );
        }
    }

    #[tokio::test]
    async fn native_failure_pressure_still_escalates_effort_inside_one_family() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "luna-low-native-pressure";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope = Some("bounded repair".to_string());
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "same-family-failure-1",
            CommandExecutionStatus::Failed,
            1,
        ));
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "same-family-failure-2",
            CommandExecutionStatus::Failed,
            1,
        ));

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.current_family,
            Some(AdaptiveFamily::Luna)
        );
        assert_eq!(
            chat.adaptive_effort.current_effort,
            Some(AdaptiveEffort::Medium)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 2);
        assert_eq!(
            chat.adaptive_effort.last_failure_kind,
            Some(crate::adaptive_policy::AdaptiveFailureKind::Capability)
        );
    }

    #[tokio::test]
    async fn native_failure_pressure_cannot_cross_model_family_boundary_without_report() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "luna-high-native-pressure";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope = Some("bounded repair".to_string());
        chat.adaptive_effort.current_family = Some(AdaptiveFamily::Luna);
        chat.adaptive_effort.current_effort = Some(AdaptiveEffort::High);
        chat.adaptive_effort.attempt_number = 5;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "boundary-failure-1",
            CommandExecutionStatus::Failed,
            1,
        ));
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "boundary-failure-2",
            CommandExecutionStatus::Failed,
            1,
        ));

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.current_family,
            Some(AdaptiveFamily::Luna)
        );
        assert_eq!(
            chat.adaptive_effort.current_effort,
            Some(AdaptiveEffort::High)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 5);
        assert_eq!(
            chat.adaptive_effort
                .last_processed_terminal_turn_id
                .as_deref(),
            Some(turn_id)
        );
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        assert_eq!(chat.adaptive_effort.last_failure_kind, None);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn explicit_capability_report_supersedes_synthetic_pressure_and_crosses_boundary() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "luna-high-pressure-then-explicit-report";
        let report = "Luna High cannot resolve the bounded implementation constraint; stronger model capability is required.";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope = Some("bounded repair".to_string());
        chat.adaptive_effort.current_family = Some(AdaptiveFamily::Luna);
        chat.adaptive_effort.current_effort = Some(AdaptiveEffort::High);
        chat.adaptive_effort.attempt_number = 5;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "upgrade-failure-1",
            CommandExecutionStatus::Failed,
            1,
        ));
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "upgrade-failure-2",
            CommandExecutionStatus::Failed,
            1,
        ));
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Pending(ref signal))
                if signal.diagnostic_note.as_deref() == Some(AUTO_FAILURE_PRESSURE_DIAGNOSTIC)
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::Capability,
                evidence_refs: Vec::new(),
                diagnostic_note: Some(report.to_string()),
            },
        });
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Pending(ref signal))
                if signal.diagnostic_note.as_deref() == Some(report)
        ));

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.current_family,
            Some(AdaptiveFamily::Sol)
        );
        assert_eq!(
            chat.adaptive_effort.current_effort,
            Some(AdaptiveEffort::Low)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 6);
        assert_eq!(
            chat.adaptive_effort.last_failure_kind,
            Some(crate::adaptive_policy::AdaptiveFailureKind::Capability)
        );
    }

    #[tokio::test]
    async fn repair_ready_for_validation_with_extra_evidence_refs_is_hard_handoff() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "repair-ready-for-validation-with-sha-evidence";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Repair;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("breakwater/Z-A0.47B behavior repair".to_string());
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                evidence_refs: vec!["682e7ec25e08d63d8868013b9ffa91d5b74e2c69".to_string()],
                diagnostic_note: Some(
                    "Bounded repair complete; no authorized repair work remains.".to_string(),
                ),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::ReadyForValidation)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 1);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn repair_ready_for_validation_is_hard_handoff_and_admits_no_successor() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "repair-ready-for-independent-validation";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Repair;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("breakwater/Z-A0.45-parent-campaign-equipment-validity-r1".to_string());
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                evidence_refs: Vec::new(),
                diagnostic_note: Some("READY_FOR_VALIDATION".to_string()),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::ReadyForValidation)
        );
        assert_eq!(
            chat.adaptive_effort.worker_context.role,
            AdaptiveWorkerRole::Repair
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 1);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn implementation_ready_for_validation_requires_complexity_first() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "implementation-ready-before-complexity";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.3.4-initial-complexity-gate".to_string());
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                evidence_refs: Vec::new(),
                diagnostic_note: Some("READY_FOR_VALIDATION".to_string()),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(chat.adaptive_effort.complexity_class, None);
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Cancelled { ref source_turn_id })
                if source_turn_id == turn_id
        ));
    }

    #[tokio::test]
    async fn implementation_ready_for_validation_is_hard_handoff_and_admits_no_successor() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "implementation-ready-for-independent-validation";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("breakwater/Z-A0.46A-buildstamp-repair".to_string());
        // Mirror the observed runaway at the top of the ladder. A valid handoff
        // must preserve the completed Worker's route/attempt rather than reset
        // the same thread to a Validation Worker at Luna Low.
        chat.adaptive_effort.current_family = Some(AdaptiveFamily::Astra);
        chat.adaptive_effort.current_effort = Some(AdaptiveEffort::Max);
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Architectural);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.adaptive_effort.attempt_number = 28;
        chat.adaptive_effort.unfinished_turn_pressure = 1;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());
        chat.register_adaptive_evidence(&validation_evidence(
            thread_id,
            turn_id,
            "work-packet-validation",
            crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
            true,
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                evidence_refs: vec!["work-packet-validation".to_string()],
                diagnostic_note: Some("READY_FOR_VALIDATION".to_string()),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::ReadyForValidation)
        );
        assert_eq!(
            chat.adaptive_effort.worker_context.role,
            AdaptiveWorkerRole::Implementation
        );
        assert_eq!(
            chat.adaptive_effort
                .worker_context
                .authorized_scope
                .as_deref(),
            Some("breakwater/Z-A0.46A-buildstamp-repair")
        );
        assert_eq!(
            chat.adaptive_effort.current_family,
            Some(AdaptiveFamily::Astra)
        );
        assert_eq!(
            chat.adaptive_effort.current_effort,
            Some(AdaptiveEffort::Max)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 28);
        assert_eq!(chat.adaptive_effort.unfinished_turn_pressure, 0);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn initial_targeted_failure_cannot_skip_required_work_packet_gate() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "initial-targeted-failure";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.4.0-initial-work-packet".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());
        chat.register_adaptive_evidence(&failed_validation_evidence(
            thread_id,
            turn_id,
            "initial-targeted-failure-evidence",
            "targeted",
            "v1:targeted:core-adaptive-tests",
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ImplementationWork,
                evidence_refs: vec!["initial-targeted-failure-evidence".to_string()],
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;

        // An initial targeted-only failure cannot grant repair authority in
        // place of the required work_packet receipt. The failed native profile
        // now terminates at BLOCKED instead of permitting another unfinished
        // continuation that could retry or escalate without authorization.
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.implementation_phase,
            Some(AdaptiveImplementationPhase::MechanicalValidation)
        );
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 1);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn native_failed_work_packet_without_repair_handoff_blocks_before_successor() {
        for (consume_signal, turn_id) in [
            (true, "failed-profile-without-signal"),
            (false, "failed-profile-unfinished-turn"),
        ] {
            let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
            let thread_id = ThreadId::new();
            chat.thread_id = Some(thread_id);
            chat.dispatch_adaptive_command("astra");
            chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
            chat.adaptive_effort.worker_context.authorized_scope =
                Some("BREAKWATER validation-only native work_packet acceptance".to_string());
            chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Routine);
            chat.adaptive_effort.implementation_phase =
                Some(AdaptiveImplementationPhase::MechanicalValidation);
            chat.turn_lifecycle.agent_turn_running = true;
            chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

            chat.register_adaptive_evidence(&failed_validation_evidence(
                thread_id,
                turn_id,
                "failed-changed-format",
                crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
                "v1:work_packet:changed-format",
            ));
            chat.turn_lifecycle.agent_turn_running = false;

            assert!(if consume_signal {
                chat.consume_adaptive_signal_at_terminal(turn_id)
            } else {
                chat.apply_adaptive_unfinished_authorized_turn(turn_id)
            });
            assert_eq!(
                chat.adaptive_effort.workflow_terminal,
                Some(AdaptiveWorkflowTerminal::Blocked)
            );
            assert_eq!(chat.adaptive_effort.attempt_number, 1);
            assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
            assert_eq!(chat.adaptive_effort.pending_attempt, None);
            assert_eq!(chat.adaptive_effort.successor_admission, None);
            assert!(!chat.maybe_submit_adaptive_successor());
        }
    }

    #[tokio::test]
    async fn rejected_repair_signal_cannot_extend_failed_work_packet() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "failed-work-packet-bad-repair-ref";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("bounded native validation without ad-hoc repair".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Routine);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());
        chat.register_adaptive_evidence(&failed_validation_evidence(
            thread_id,
            turn_id,
            "real-failed-profile",
            crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
            "v1:work_packet:changed-format",
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ImplementationWork,
                evidence_refs: vec!["stale-or-fabricated-repair-ref".to_string()],
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert!(!chat.maybe_submit_adaptive_successor());
    }

    #[tokio::test]
    async fn prior_turn_product_failure_does_not_block_current_implementation_turn() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("source-turn isolation for work_packet evidence".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Routine);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = false;

        chat.register_adaptive_evidence(&failed_validation_evidence(
            thread_id,
            "previous-failed-turn",
            "previous-failure",
            crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
            "v1:work_packet:changed-format",
        ));
        assert!(chat.apply_adaptive_unfinished_authorized_turn("current-no-validation"));
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        assert_eq!(chat.adaptive_effort.attempt_number, 2);
    }

    #[tokio::test]
    async fn implementation_work_requires_failed_lvo_receipt_and_consumes_one_repair_cycle() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "repairable-work-packet-failure";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.4.0-bounded-repair".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());
        chat.register_adaptive_evidence(&failed_validation_evidence(
            thread_id,
            turn_id,
            "failed-work-packet",
            crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
            "v1:work_packet:core-adaptive-tests",
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ImplementationWork,
                evidence_refs: vec!["failed-work-packet".to_string()],
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;

        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.implementation_phase,
            Some(AdaptiveImplementationPhase::Implementation)
        );
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 1);
        assert_eq!(
            chat.adaptive_effort
                .validation_repair_fingerprint
                .as_deref(),
            Some("v1:work_packet:core-adaptive-tests")
        );
        assert!(chat.adaptive_effort.validation_targeted_retest_required);
        assert!(matches!(
            chat.adaptive_effort.pending_attempt,
            Some(ref pending)
                if pending.decision
                    == crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ResumeImplementation
        ));
    }

    #[tokio::test]
    async fn infrastructure_validation_failure_cannot_authorize_source_repair() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "infrastructure-validation-failure";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.4.0-infrastructure-fail-closed".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        // A failed native LVO call without a repairable failure_fingerprint models
        // an execution/contract/infrastructure error. It is evidence of failure,
        // but it must not grant source-changing repair authority.
        chat.register_adaptive_evidence(&validation_evidence(
            thread_id,
            turn_id,
            "infrastructure-error",
            crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
            false,
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ImplementationWork,
                evidence_refs: vec!["infrastructure-error".to_string()],
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;

        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.implementation_phase,
            Some(AdaptiveImplementationPhase::MechanicalValidation)
        );
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
        assert_eq!(chat.adaptive_effort.validation_repair_fingerprint, None);
        assert!(!chat.adaptive_effort.validation_targeted_retest_required);
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
    }

    #[tokio::test]
    async fn second_repair_with_changed_fingerprint_consumes_global_cycle_two() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "second-repair-different-stage";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.4.0-global-repair-budget".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.adaptive_effort.validation_repair_cycles_used = 1;
        chat.adaptive_effort.validation_repair_fingerprint =
            Some("v1:work_packet:core-adaptive-tests".to_string());
        chat.adaptive_effort.validation_targeted_retest_required = true;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&failed_validation_evidence(
            thread_id,
            turn_id,
            "different-targeted-failure",
            "targeted",
            "v1:targeted:tui-adaptive-tests",
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ImplementationWork,
                evidence_refs: vec!["different-targeted-failure".to_string()],
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;

        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.implementation_phase,
            Some(AdaptiveImplementationPhase::Implementation)
        );
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 2);
        assert_eq!(
            chat.adaptive_effort
                .validation_repair_fingerprint
                .as_deref(),
            Some("v1:targeted:tui-adaptive-tests")
        );
        assert!(chat.adaptive_effort.validation_targeted_retest_required);
        assert!(matches!(
            chat.adaptive_effort.pending_attempt,
            Some(ref pending)
                if pending.decision
                    == crate::chatwidget::adaptive_effort::AdaptivePendingDecision::ResumeImplementation
        ));
    }

    #[tokio::test]
    async fn third_repair_request_hard_blocks_instead_of_admitting_source_edits() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "repair-budget-exhausted";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.4.0-bounded-repair".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.adaptive_effort.validation_repair_cycles_used =
            crate::chatwidget::adaptive_effort::CODEXDD_VALIDATION_REPAIR_LIMIT;
        chat.adaptive_effort.validation_repair_fingerprint =
            Some("v1:work_packet:core-adaptive-tests".to_string());
        chat.adaptive_effort.validation_targeted_retest_required = true;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());
        chat.register_adaptive_evidence(&failed_validation_evidence(
            thread_id,
            turn_id,
            "persistent-failure",
            crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
            "v1:work_packet:core-adaptive-tests",
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ImplementationWork,
                evidence_refs: vec!["persistent-failure".to_string()],
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;

        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::Blocked)
        );
        assert_eq!(
            chat.adaptive_effort.implementation_phase,
            Some(AdaptiveImplementationPhase::MechanicalValidation)
        );
        assert_eq!(
            chat.adaptive_effort.validation_repair_cycles_used,
            crate::chatwidget::adaptive_effort::CODEXDD_VALIDATION_REPAIR_LIMIT
        );
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
    }

    #[tokio::test]
    async fn repaired_candidate_requires_targeted_and_work_packet_receipts() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "repaired-validation";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.4.0-bounded-repair".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.adaptive_effort.validation_repair_cycles_used = 1;
        chat.adaptive_effort.validation_repair_fingerprint =
            Some("v1:work_packet:core-adaptive-tests".to_string());
        chat.adaptive_effort.validation_targeted_retest_required = true;
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());
        chat.register_adaptive_evidence(&validation_evidence(
            thread_id,
            turn_id,
            "work-packet-pass",
            crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
            true,
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                evidence_refs: vec!["work-packet-pass".to_string()],
                diagnostic_note: Some("READY_FOR_VALIDATION".to_string()),
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;
        assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);

        chat.register_adaptive_evidence(&validation_evidence(
            thread_id,
            turn_id,
            "targeted-pass",
            "targeted",
            true,
        ));
        chat.adaptive_effort.pending_signal = Some(AdaptivePendingSignal::Pending(
            AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                evidence_refs: vec!["targeted-pass".to_string(), "work-packet-pass".to_string()],
                diagnostic_note: Some("READY_FOR_VALIDATION".to_string()),
            },
        ));

        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::ReadyForValidation)
        );
        assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
        assert_eq!(chat.adaptive_effort.validation_repair_fingerprint, None);
        assert!(!chat.adaptive_effort.validation_targeted_retest_required);
    }

    #[tokio::test]
    async fn implementation_ready_for_validation_rejects_missing_work_packet_receipt() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "implementation-ready-without-lvo-receipt";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.4.0-lvo-receipt-gate".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Standard);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                evidence_refs: Vec::new(),
                diagnostic_note: Some("READY_FOR_VALIDATION".to_string()),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
    }

    #[tokio::test]
    async fn implementation_ready_for_validation_rejects_targeted_or_stale_receipt() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "implementation-ready-current-turn";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Implementation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("codexdd/0.4.0-lvo-current-receipt".to_string());
        chat.adaptive_effort.complexity_class = Some(AdaptiveComplexityClass::Complex);
        chat.adaptive_effort.implementation_phase =
            Some(AdaptiveImplementationPhase::MechanicalValidation);
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&validation_evidence(
            thread_id,
            turn_id,
            "targeted-validation",
            "targeted",
            true,
        ));
        chat.register_adaptive_evidence(&validation_evidence(
            thread_id,
            "prior-mechanical-turn",
            "stale-work-packet-validation",
            crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
            true,
        ));
        for evidence_id in [
            "targeted-validation",
            "stale-work-packet-validation",
            "failed-work-packet-validation",
        ] {
            // Register the nonrepairable native error only at the final case:
            // once it exists, the entire Worker turn must hard-stop at BLOCKED
            // regardless of which evidence reference the signal carries.
            if evidence_id == "failed-work-packet-validation" {
                chat.register_adaptive_evidence(&validation_evidence(
                    thread_id,
                    turn_id,
                    "failed-work-packet-validation",
                    crate::adaptive_evidence::CODEXDD_WORK_PACKET_PROFILE,
                    false,
                ));
            }
            chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
                thread_id: thread_id.to_string(),
                signal: AdaptiveRuntimeSignalEnvelope {
                    source_turn_id: turn_id.to_string(),
                    signal_kind: AdaptiveRuntimeSignalKind::ReadyForValidation,
                    evidence_refs: vec![evidence_id.to_string()],
                    diagnostic_note: Some("READY_FOR_VALIDATION".to_string()),
                },
            });
            chat.turn_lifecycle.agent_turn_running = false;
            if evidence_id == "failed-work-packet-validation" {
                // A native failed profile receipt without a product fingerprint is
                // nonrepairable: reject the handoff and hard-stop at BLOCKED.
                assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
                assert_eq!(
                    chat.adaptive_effort.workflow_terminal,
                    Some(AdaptiveWorkflowTerminal::Blocked)
                );
                assert_eq!(chat.adaptive_effort.validation_repair_cycles_used, 0);
                assert_eq!(chat.adaptive_effort.pending_attempt, None);
            } else {
                // Targeted-only and stale PASS receipts cannot complete the handoff.
                assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
                assert_eq!(chat.adaptive_effort.workflow_terminal, None);
            }
            chat.turn_lifecycle.agent_turn_running = true;
        }
    }

    #[tokio::test]
    async fn green_reviewer_command_without_required_gates_cannot_claim_owner_qa() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "green-review-after-pressure";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Validation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("cycle-vengeance/A-B1-independent-review".to_string());
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "review-failure-1",
            CommandExecutionStatus::Failed,
            1,
        ));
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "review-failure-2",
            CommandExecutionStatus::Failed,
            1,
        ));
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Pending(ref signal))
                if signal.signal_kind == AdaptiveRuntimeSignalKind::Capability
        ));

        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "review-green-proof",
            CommandExecutionStatus::Completed,
            0,
        ));
        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForOwnerQa,
                evidence_refs: vec!["review-green-proof".to_string()],
                diagnostic_note: Some("PASS - READY FOR REPOSITORY HANDOFF".to_string()),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Cancelled { .. })
        ));
        assert_eq!(
            chat.adaptive_effort.current_family,
            Some(AdaptiveFamily::Luna)
        );
        assert_eq!(
            chat.adaptive_effort.current_effort,
            Some(AdaptiveEffort::Low)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 1);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        // Rejected READY is neither a successful terminal nor an implicit
        // capability/model escalation caused by earlier unrelated failures.
        assert_eq!(chat.adaptive_effort.last_outcome, None);
    }

    #[tokio::test]
    async fn codexdd_046_3c1a_green_review_still_requires_full_and_independent_gates() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let worktree = tempfile::tempdir().expect("disposable source root");
        let sha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let scope = "isolated authorized candidate verification";
        let thread_id = ThreadId::new();
        let turn_id = "partial-positive-review";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Validation;
        chat.adaptive_effort.worker_context.authorized_scope = Some(scope.to_string());
        chat.adaptive_effort.worker_assignment_locked = true;
        chat.adaptive_effort.assignment_preflight =
            Some(crate::adaptive_worker::AdaptiveWorkerPreflight {
                task_kind: crate::adaptive_worker::AdaptiveTaskKind::SourceChange,
                source_root: worktree.path().display().to_string(),
                source_sha: sha.to_string(),
            });
        chat.adaptive_effort.gate_ledger = Some(
            crate::adaptive_gate_prerequisites::AdaptiveGateLedger::new(
                scope,
                worktree.path(),
                sha,
                vec![
                    crate::adaptive_gate_prerequisites::AdaptiveRequiredGate::SourceProfile(
                        "release".to_string(),
                    ),
                    crate::adaptive_gate_prerequisites::AdaptiveRequiredGate::OwnedRuntimeHealth(
                        vec![4331, 4332],
                    ),
                    crate::adaptive_gate_prerequisites::AdaptiveRequiredGate::IndependentValidation,
                ],
            )
            .expect("authorized task gates"),
        );
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "generic-review-green",
            CommandExecutionStatus::Completed,
            0,
        ));
        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForOwnerQa,
                evidence_refs: vec!["generic-review-green".to_string()],
                diagnostic_note: Some("PASS".to_string()),
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;
        assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        assert_eq!(
            chat.adaptive_effort
                .gate_ledger
                .as_ref()
                .expect("gate requirements preserved")
                .outstanding(&chat.adaptive_effort.evidence_registry)
                .len(),
            3
        );
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Cancelled { .. })
        ));
    }

    #[tokio::test]
    async fn codexdd_046_3c1a_foreign_worktree_cannot_acquire_owner_qa_from_green_exec() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let authorized = tempfile::tempdir().expect("owner worktree");
        let foreign = tempfile::tempdir().expect("foreign worktree");
        let thread_id = ThreadId::new();
        let turn_id = "wrong-worktree-review";
        let scope = "isolated authorized candidate";
        let sha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Validation;
        chat.adaptive_effort.worker_context.authorized_scope = Some(scope.to_string());
        chat.adaptive_effort.worker_assignment_locked = true;
        chat.adaptive_effort.assignment_preflight =
            Some(crate::adaptive_worker::AdaptiveWorkerPreflight {
                task_kind: crate::adaptive_worker::AdaptiveTaskKind::SourceChange,
                source_root: foreign.path().display().to_string(),
                source_sha: sha.to_string(),
            });
        chat.adaptive_effort.gate_ledger = Some(
            crate::adaptive_gate_prerequisites::AdaptiveGateLedger::new(
                scope,
                authorized.path(),
                sha,
                vec![
                    crate::adaptive_gate_prerequisites::AdaptiveRequiredGate::IndependentValidation,
                ],
            )
            .expect("authorized gate"),
        );
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "green-foreign-exec",
            CommandExecutionStatus::Completed,
            0,
        ));
        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::ReadyForOwnerQa,
                evidence_refs: vec!["green-foreign-exec".to_string()],
                diagnostic_note: None,
            },
        });
        chat.turn_lifecycle.agent_turn_running = false;
        assert!(!chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(chat.adaptive_effort.workflow_terminal, None);
        assert_eq!(
            chat.adaptive_effort
                .gate_ledger
                .as_ref()
                .expect("gates")
                .outstanding(&chat.adaptive_effort.evidence_registry)
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn repair_required_terminal_overrides_armed_failure_pressure_and_admits_no_successor() {
        let (mut chat, _sender, _rx, _op_rx) = make_chatwidget_manual_with_sender().await;
        let thread_id = ThreadId::new();
        let turn_id = "failed-validation-repair-required";
        chat.thread_id = Some(thread_id);
        chat.dispatch_adaptive_command("astra");
        chat.adaptive_effort.worker_context.role = AdaptiveWorkerRole::Validation;
        chat.adaptive_effort.worker_context.authorized_scope =
            Some("breakwater/Z-A0.46A-independent-validation".to_string());
        chat.turn_lifecycle.agent_turn_running = true;
        chat.turn_lifecycle.last_turn_id = Some(turn_id.to_string());

        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "validation-failure-1",
            CommandExecutionStatus::Failed,
            1,
        ));
        chat.register_adaptive_evidence(&command_evidence(
            thread_id,
            turn_id,
            "validation-failure-2",
            CommandExecutionStatus::Failed,
            1,
        ));
        assert!(matches!(
            chat.adaptive_effort.pending_signal,
            Some(AdaptivePendingSignal::Pending(ref signal))
                if signal.signal_kind == AdaptiveRuntimeSignalKind::Capability
        ));

        chat.handle_adaptive_runtime_signal(AdaptiveRuntimeSignalNotification {
            thread_id: thread_id.to_string(),
            signal: AdaptiveRuntimeSignalEnvelope {
                source_turn_id: turn_id.to_string(),
                signal_kind: AdaptiveRuntimeSignalKind::RepairRequired,
                evidence_refs: vec![
                    "validation-failure-1".to_string(),
                    "validation-failure-2".to_string(),
                ],
                diagnostic_note: Some("FAIL Z-A0.46A REPAIR_REQUIRED".to_string()),
            },
        });

        chat.turn_lifecycle.agent_turn_running = false;
        assert!(chat.consume_adaptive_signal_at_terminal(turn_id));
        assert_eq!(
            chat.adaptive_effort.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::RepairRequired)
        );
        assert_eq!(
            chat.adaptive_effort.current_family,
            Some(AdaptiveFamily::Luna)
        );
        assert_eq!(
            chat.adaptive_effort.current_effort,
            Some(AdaptiveEffort::Low)
        );
        assert_eq!(chat.adaptive_effort.attempt_number, 1);
        assert_eq!(chat.adaptive_effort.pending_attempt, None);
        assert_eq!(chat.adaptive_effort.successor_admission, None);
        assert!(!chat.maybe_submit_adaptive_successor());
    }
}
