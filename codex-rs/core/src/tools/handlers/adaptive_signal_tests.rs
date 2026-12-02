use super::*;
use crate::session::step_context::StepContext;
use crate::session::tests::make_session_and_context_with_rx;
use crate::tools::context::ToolCallSource;
use crate::turn_diff_tracker::TurnDiffTracker;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;

#[tokio::test]
async fn production_handler_emits_signal_with_active_turn_identity() {
    let (session, turn, events) = make_session_and_context_with_rx().await;
    let source_turn_id = turn.sub_id.clone();
    let output = AdaptiveSignalHandler
        .handle(ToolInvocation {
            session,
            step_context: StepContext::for_test(Arc::clone(&turn)),
            turn,
            cancellation_token: tokio_util::sync::CancellationToken::new(),
            tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
            call_id: "adaptive-call".to_string(),
            tool_name: ToolName::plain(TOOL_NAME),
            source: ToolCallSource::Direct,
            payload: ToolPayload::Function {
                arguments: json!({
                    "kind": "repair_required",
                    "evidence_refs": ["evidence-b", "evidence-a", "evidence-a"],
                    "diagnostic_note": "non-authoritative"
                })
                .to_string(),
            },
        })
        .await
        .expect("handler output");

    let event = events.recv().await.expect("adaptive signal event");
    assert_eq!(event.id, source_turn_id);
    let EventMsg::AdaptiveRuntimeSignal(signal) = event.msg else {
        panic!("expected adaptive runtime signal");
    };
    assert_eq!(
        signal.signal_kind,
        AdaptiveRuntimeSignalKind::RepairRequired
    );
    assert_eq!(
        signal.evidence_refs,
        vec!["evidence-a".to_string(), "evidence-b".to_string()]
    );
    assert_eq!(signal.diagnostic_note.as_deref(), Some("non-authoritative"));
    assert_eq!(output.log_output(), "{\"status\":\"request_emitted\"}");
    assert!(output.success_for_logging());
}

#[tokio::test]
async fn capability_requires_nonblank_diagnostic_before_emitting_event() {
    for arguments in [
        json!({ "kind": "capability" }),
        json!({ "kind": "capability", "diagnostic_note": "   " }),
    ] {
        let (session, turn, _events) = make_session_and_context_with_rx().await;
        let result = AdaptiveSignalHandler
            .handle(ToolInvocation {
                session,
                step_context: StepContext::for_test(Arc::clone(&turn)),
                turn,
                cancellation_token: tokio_util::sync::CancellationToken::new(),
                tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
                call_id: "reasonless-capability".to_string(),
                tool_name: ToolName::plain(TOOL_NAME),
                source: ToolCallSource::Direct,
                payload: ToolPayload::Function {
                    arguments: arguments.to_string(),
                },
            })
            .await;

        let error = match result {
            Ok(_) => panic!("reasonless capability must be rejected"),
            Err(error) => error,
        };
        assert!(
            error
                .to_string()
                .contains("requires a nonblank diagnostic_note")
        );
    }
}

#[tokio::test]
async fn capability_emits_trimmed_escalation_report() {
    let (session, turn, events) = make_session_and_context_with_rx().await;
    let source_turn_id = turn.sub_id.clone();
    AdaptiveSignalHandler
        .handle(ToolInvocation {
            session,
            step_context: StepContext::for_test(Arc::clone(&turn)),
            turn,
            cancellation_token: tokio_util::sync::CancellationToken::new(),
            tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
            call_id: "reported-capability".to_string(),
            tool_name: ToolName::plain(TOOL_NAME),
            source: ToolCallSource::Direct,
            payload: ToolPayload::Function {
                arguments: json!({
                    "kind": "capability",
                    "diagnostic_note": "  Luna High cannot resolve the bounded constraint; stronger model capability is required.  "
                })
                .to_string(),
            },
        })
        .await
        .expect("reported capability output");

    let event = events.recv().await.expect("adaptive signal event");
    assert_eq!(event.id, source_turn_id);
    let EventMsg::AdaptiveRuntimeSignal(signal) = event.msg else {
        panic!("expected adaptive runtime signal");
    };
    assert_eq!(signal.signal_kind, AdaptiveRuntimeSignalKind::Capability);
    assert_eq!(
        signal.diagnostic_note.as_deref(),
        Some(
            "Luna High cannot resolve the bounded constraint; stronger model capability is required."
        )
    );
}

#[tokio::test]
async fn implementation_lifecycle_signals_preserve_failed_validation_reference() {
    for (arguments, expected, expected_refs) in [
        (
            json!({ "kind": "mechanical_validation" }),
            AdaptiveRuntimeSignalKind::MechanicalValidation,
            Vec::<String>::new(),
        ),
        (
            json!({ "kind": "implementation_work", "evidence_refs": ["failed-work-packet", "failed-work-packet"] }),
            AdaptiveRuntimeSignalKind::ImplementationWork,
            vec!["failed-work-packet".to_string()],
        ),
    ] {
        let (session, turn, events) = make_session_and_context_with_rx().await;
        let source_turn_id = turn.sub_id.clone();
        AdaptiveSignalHandler
            .handle(ToolInvocation {
                session,
                step_context: StepContext::for_test(Arc::clone(&turn)),
                turn,
                cancellation_token: tokio_util::sync::CancellationToken::new(),
                tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
                call_id: "lifecycle-signal".to_string(),
                tool_name: ToolName::plain(TOOL_NAME),
                source: ToolCallSource::Direct,
                payload: ToolPayload::Function {
                    arguments: arguments.to_string(),
                },
            })
            .await
            .expect("lifecycle signal");

        let event = events.recv().await.expect("adaptive lifecycle event");
        assert_eq!(event.id, source_turn_id);
        let EventMsg::AdaptiveRuntimeSignal(signal) = event.msg else {
            panic!("expected adaptive runtime signal");
        };
        assert_eq!(signal.signal_kind, expected);
        assert_eq!(signal.evidence_refs, expected_refs);
        assert_eq!(signal.diagnostic_note, None);
    }
}

#[tokio::test]
async fn implementation_lifecycle_signals_reject_missing_or_extraneous_fields() {
    for arguments in [
        json!({ "kind": "mechanical_validation", "evidence_refs": ["unexpected"] }),
        json!({ "kind": "mechanical_validation", "diagnostic_note": "unexpected" }),
        json!({ "kind": "implementation_work" }),
        json!({ "kind": "implementation_work", "evidence_refs": ["  "] }),
        json!({ "kind": "implementation_work", "evidence_refs": ["failed-work-packet"], "diagnostic_note": "unexpected" }),
    ] {
        let (session, turn, _events) = make_session_and_context_with_rx().await;
        let result = AdaptiveSignalHandler
            .handle(ToolInvocation {
                session,
                step_context: StepContext::for_test(Arc::clone(&turn)),
                turn,
                cancellation_token: tokio_util::sync::CancellationToken::new(),
                tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
                call_id: "invalid-lifecycle-signal".to_string(),
                tool_name: ToolName::plain(TOOL_NAME),
                source: ToolCallSource::Direct,
                payload: ToolPayload::Function {
                    arguments: arguments.to_string(),
                },
            })
            .await;
        assert!(
            result.is_err(),
            "invalid lifecycle payload was accepted: {arguments}"
        );
    }
}

#[tokio::test]
async fn repository_handoff_alias_emits_owner_qa_terminal_signal() {
    let (session, turn, events) = make_session_and_context_with_rx().await;
    let source_turn_id = turn.sub_id.clone();
    let output = AdaptiveSignalHandler
        .handle(ToolInvocation {
            session,
            step_context: StepContext::for_test(Arc::clone(&turn)),
            turn,
            cancellation_token: tokio_util::sync::CancellationToken::new(),
            tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
            call_id: "adaptive-handoff-call".to_string(),
            tool_name: ToolName::plain(TOOL_NAME),
            source: ToolCallSource::Direct,
            payload: ToolPayload::Function {
                arguments: json!({
                    "kind": "ready_for_repository_handoff",
                    "evidence_refs": ["success-b", "success-a", "success-a"],
                    "diagnostic_note": "PASS - READY FOR REPOSITORY HANDOFF"
                })
                .to_string(),
            },
        })
        .await
        .expect("handler output");

    let event = events.recv().await.expect("adaptive signal event");
    assert_eq!(event.id, source_turn_id);
    let EventMsg::AdaptiveRuntimeSignal(signal) = event.msg else {
        panic!("expected adaptive runtime signal");
    };
    assert_eq!(
        signal.signal_kind,
        AdaptiveRuntimeSignalKind::ReadyForOwnerQa
    );
    assert_eq!(
        signal.evidence_refs,
        vec!["success-a".to_string(), "success-b".to_string()]
    );
    assert_eq!(
        signal.diagnostic_note.as_deref(),
        Some("PASS - READY FOR REPOSITORY HANDOFF")
    );
    assert_eq!(output.log_output(), "{\"status\":\"request_emitted\"}");
    assert!(output.success_for_logging());
}

#[test]
fn tool_spec_documents_repository_handoff_terminal_mapping() {
    let ToolSpec::Function(spec) = AdaptiveSignalHandler.spec() else {
        panic!("expected function tool spec");
    };
    assert!(spec.description.contains("READY FOR REPOSITORY HANDOFF"));
    assert!(spec.description.contains("ready_for_repository_handoff"));
    assert!(
        spec.description
            .contains("capability request must include a nonblank diagnostic report")
    );
    assert!(
        spec.description
            .contains("Final-answer prose is non-authoritative")
    );
    assert!(spec.description.contains("mechanical_validation"));
    assert!(spec.description.contains("validation-only acceptance task"));
    assert!(
        spec.description.contains(
            "intentionally hidden until the following trusted Mechanical Validation turn"
        )
    );
    assert!(spec.description.contains("implementation_work"));
}

#[tokio::test]
async fn production_handler_rejects_authority_fields() {
    let (session, turn, _events) = make_session_and_context_with_rx().await;
    for field in [
        "thread_id",
        "source_turn_id",
        "terminal_turn_id",
        "role",
        "scope",
        "model",
        "effort",
        "attempt",
        "requested_next_route",
    ] {
        let mut arguments = json!({
            "kind": "capability",
            "diagnostic_note": "Current route lacks required capability."
        });
        arguments[field] = json!("caller authority");
        let result = AdaptiveSignalHandler
            .handle(ToolInvocation {
                session: Arc::clone(&session),
                step_context: StepContext::for_test(Arc::clone(&turn)),
                turn: Arc::clone(&turn),
                cancellation_token: tokio_util::sync::CancellationToken::new(),
                tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
                call_id: "adaptive-call".to_string(),
                tool_name: ToolName::plain(TOOL_NAME),
                source: ToolCallSource::Direct,
                payload: ToolPayload::Function {
                    arguments: arguments.to_string(),
                },
            })
            .await;
        assert!(result.is_err(), "field {field} must be rejected");
    }
}

#[tokio::test]
async fn complexity_report_is_classified_before_emitting_event() {
    let (session, turn, events) = make_session_and_context_with_rx().await;
    let source_turn_id = turn.sub_id.clone();

    AdaptiveSignalHandler
        .handle(ToolInvocation {
            session,
            step_context: StepContext::for_test(Arc::clone(&turn)),
            turn,
            cancellation_token: tokio_util::sync::CancellationToken::new(),
            tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
            call_id: "complexity-recon".to_string(),
            tool_name: ToolName::plain(TOOL_NAME),
            source: ToolCallSource::Direct,
            payload: ToolPayload::Function {
                arguments: json!({
                    "kind": "complexity",
                    "complexity": {
                        "estimated_files": 12,
                        "cross_module": true,
                        "public_api_or_data_model": true,
                        "persistent_state_or_serialization": true,
                        "concurrency_or_async": false,
                        "build_release_or_toolchain": false,
                        "uncertain_root_cause": true,
                        "broad_test_surface": true
                    }
                })
                .to_string(),
            },
        })
        .await
        .expect("complexity report");

    let event = events.recv().await.expect("adaptive complexity event");
    assert_eq!(event.id, source_turn_id);
    let EventMsg::AdaptiveRuntimeSignal(signal) = event.msg else {
        panic!("expected adaptive runtime signal");
    };
    assert_eq!(signal.signal_kind, AdaptiveRuntimeSignalKind::Complexity);
    assert!(signal.evidence_refs.is_empty());
    assert_eq!(signal.diagnostic_note.as_deref(), Some("architectural"));
}

#[tokio::test]
async fn complexity_requires_structured_report_and_rejects_smuggled_authority() {
    for arguments in [
        json!({ "kind": "complexity" }),
        json!({
            "kind": "complexity",
            "diagnostic_note": "architectural",
            "complexity": {
                "estimated_files": 1,
                "cross_module": false,
                "public_api_or_data_model": false,
                "persistent_state_or_serialization": false,
                "concurrency_or_async": false,
                "build_release_or_toolchain": false,
                "uncertain_root_cause": false,
                "broad_test_surface": false
            }
        }),
    ] {
        let (session, turn, _events) = make_session_and_context_with_rx().await;
        let result = AdaptiveSignalHandler
            .handle(ToolInvocation {
                session,
                step_context: StepContext::for_test(Arc::clone(&turn)),
                turn,
                cancellation_token: tokio_util::sync::CancellationToken::new(),
                tracker: Arc::new(Mutex::new(TurnDiffTracker::default())),
                call_id: "invalid-complexity".to_string(),
                tool_name: ToolName::plain(TOOL_NAME),
                source: ToolCallSource::Direct,
                payload: ToolPayload::Function {
                    arguments: arguments.to_string(),
                },
            })
            .await;
        assert!(result.is_err());
    }
}
