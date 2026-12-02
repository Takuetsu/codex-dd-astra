use super::*;
use crate::adaptive_budget::AdaptiveBudgetMode;
use crate::adaptive_complexity::AdaptiveComplexityClass;
use crate::adaptive_complexity::AdaptiveImplementationPhase;
use crate::adaptive_gate_prerequisites::AdaptiveRequiredGate;
use crate::adaptive_policy::AdaptiveEffort;
use crate::adaptive_policy::AdaptiveFamily;
use crate::adaptive_worker::AdaptiveWorkerRole;
use crate::adaptive_worker::AdaptiveWorkflowTerminal;
use crate::app_server_session::TurnPermissionsOverride;
use crate::chatwidget::UserMessage;
use crate::chatwidget::adaptive_effort::AdaptivePendingDecision;
use crate::chatwidget::adaptive_effort::AdaptiveSuccessorAdmission;
use app_test_support::MockResponsesConfig;
use app_test_support::create_mock_responses_server_sequence_unchecked;
use codex_app_server_client::AppServerEvent;
use codex_app_server_protocol::AskForApproval;
use codex_app_server_protocol::CodexErrorInfo;
use codex_app_server_protocol::DynamicToolCallStatus;
use codex_app_server_protocol::ErrorNotification;
use codex_app_server_protocol::ThreadGoalStatus;
use codex_app_server_protocol::ThreadItem;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput;
use codex_protocol::models::ManagedFileSystemPermissions;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSpecialPath;
use codex_protocol::permissions::NetworkSandboxPolicy;
use core_test_support::responses;
use pretty_assertions::assert_eq;
use std::time::Duration;

#[tokio::test]
async fn worktree_creation_event_requires_feature() -> Result<()> {
    let (mut app, mut events, _op_rx) = make_test_app_with_channels().await;
    app.config.features.disable(Feature::Worktrees)?;
    let mut tui = crate::tui::test_support::make_test_tui()?;
    let mut app_server = Box::pin(crate::start_embedded_app_server_for_picker(&app.config)).await?;
    while events.try_recv().is_ok() {}
    app.handle_event(
        &mut tui,
        &mut app_server,
        AppEvent::StartManagedWorktree {
            mode: crate::app_event::ManagedWorktreeMode::New,
            name: None,
            worker_binding: None,
        },
    )
    .await?;
    drain_managed_worktree_start(&mut app, &mut app_server).await;
    let message = std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|event| match event {
            AppEvent::InsertHistoryCell(cell) => {
                Some(lines_to_single_string(&cell.display_lines(/*width*/ 100)))
            }
            _ => None,
        })
        .expect("disabled feature message");
    insta::assert_snapshot!(message, @"■ Enable worktrees in your Codex configuration to create a worktree.");
    assert!(!app.config.codex_home.join("worktrees").exists());
    app_server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn worktree_creation_rejects_untrusted_source_before_allocation() -> Result<()> {
    use crate::app_event::ManagedWorktreeMode;

    let (mut app, mut events, _op_rx) = make_test_app_with_channels().await;
    app.config.features.enable(Feature::Worktrees)?;
    app.config.active_project.trust_level =
        Some(codex_protocol::config_types::TrustLevel::Untrusted);
    let thread_id = ThreadId::new();
    app.primary_thread_id = Some(thread_id);
    app.chat_widget
        .handle_thread_session_quiet(test_thread_session(thread_id, app.config.cwd.to_path_buf()));
    let mut tui = crate::tui::test_support::make_test_tui()?;
    let mut app_server = Box::pin(crate::start_embedded_app_server_for_picker(&app.config)).await?;
    for mode in [ManagedWorktreeMode::New, ManagedWorktreeMode::Fork] {
        if mode == ManagedWorktreeMode::Fork {
            app.config.active_project.trust_level =
                Some(codex_protocol::config_types::TrustLevel::Trusted);
            crate::legacy_core::config::set_project_trust_level(
                &app.config.codex_home,
                app.config.cwd.as_path(),
                codex_protocol::config_types::TrustLevel::Untrusted,
            )
            .map_err(|error| color_eyre::eyre::eyre!(error.to_string()))?;
        }
        while events.try_recv().is_ok() {}
        app.handle_event(
            &mut tui,
            &mut app_server,
            AppEvent::StartManagedWorktree {
                mode,
                name: None,
                worker_binding: None,
            },
        )
        .await?;
        drain_managed_worktree_start(&mut app, &mut app_server).await;
        let message = std::iter::from_fn(|| events.try_recv().ok())
            .find_map(|event| match event {
                AppEvent::InsertHistoryCell(cell) => {
                    Some(lines_to_single_string(&cell.display_lines(/*width*/ 100)))
                }
                _ => None,
            })
            .expect("source trust error");
        insta::allow_duplicates! {
            insta::assert_snapshot!(message, @"■ Cannot create a worktree from an explicitly untrusted source.");
        }
        assert!(!app.config.codex_home.join("worktrees").exists());
    }
    app_server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn worktree_creation_rejects_running_agent_before_allocation() -> Result<()> {
    let (mut app, mut events, _op_rx) = make_test_app_with_channels().await;
    let home = tempfile::tempdir()?;
    app.config.codex_home = home.path().to_path_buf().abs();
    app.config.features.enable(Feature::Worktrees)?;
    app.config.active_project.trust_level = Some(codex_protocol::config_types::TrustLevel::Trusted);
    let primary = ThreadId::new();
    app.primary_thread_id = Some(primary);
    app.chat_widget
        .handle_thread_session_quiet(test_thread_session(primary, app.config.cwd.to_path_buf()));
    let child = ThreadId::new();
    app.agent_navigation.upsert(
        child, /*agent_nickname*/ None, /*agent_role*/ None, /*is_closed*/ false,
    );
    app.agent_navigation.set_running(child, /*is_running*/ true);
    let mut tui = crate::tui::test_support::make_test_tui()?;
    let mut server = Box::pin(crate::start_embedded_app_server_for_picker(&app.config)).await?;
    while events.try_recv().is_ok() {}

    app.handle_event(
        &mut tui,
        &mut server,
        AppEvent::StartManagedWorktree {
            mode: crate::app_event::ManagedWorktreeMode::New,
            name: None,
            worker_binding: None,
        },
    )
    .await?;
    drain_managed_worktree_start(&mut app, &mut server).await;

    assert!(!app.pending_managed_worktree_creation);
    assert!(!home.path().join("worktrees").exists());
    let message = std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|event| match event {
            AppEvent::InsertHistoryCell(cell) => {
                Some(lines_to_single_string(&cell.display_lines(/*width*/ 100)))
            }
            _ => None,
        })
        .expect("running agent message");
    insta::assert_snapshot!(message, @"■ Cannot change: another agent is running.");
    server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn turn_start_failure_is_shown_without_exiting() -> Result<()> {
    let (mut app, mut app_event_rx, mut op_rx) = make_test_app_with_channels().await;
    let mut tui = crate::tui::test_support::make_test_tui()?;
    let mut app_server = Box::pin(crate::start_embedded_app_server_for_picker(&app.config)).await?;
    let thread_id = ThreadId::from_string("123e4567-e89b-12d3-a456-426614174000")?;
    app.active_thread_id = Some(thread_id);
    app.chat_widget
        .handle_thread_session(test_thread_session(thread_id, app.config.cwd.to_path_buf()));
    while app_event_rx.try_recv().is_ok() {}

    app.chat_widget
        .restore_user_message_to_composer(UserMessage::from("hello"));
    app.chat_widget
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let op = next_user_turn_op(&mut op_rx);
    while let Ok(event) = app_event_rx.try_recv() {
        app.handle_event(&mut tui, &mut app_server, event).await?;
        drain_managed_worktree_start(&mut app, &mut app_server).await;
    }

    let control = app
        .handle_event(&mut tui, &mut app_server, AppEvent::CodexOp(op))
        .await?;

    assert!(matches!(control, AppRunControl::Continue));
    let error_cell = std::iter::from_fn(|| app_event_rx.try_recv().ok())
        .find_map(|event| match event {
            AppEvent::InsertHistoryCell(cell) => Some(cell),
            _ => None,
        })
        .expect("turn/start failure should be added to history");
    let transcript = app
        .transcript_cells
        .iter()
        .map(|cell| lines_to_single_string(&cell.display_lines(/*width*/ 80)))
        .chain(std::iter::once(lines_to_single_string(
            &error_cell.display_lines(/*width*/ 80),
        )))
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(transcript, @r"
    › hello

    ■ Failed to start turn: turn/start failed in TUI: turn/start failed: thread not found: 123e4567-e89b-12d3-a456-426614174000 (code -32600)
    ");

    app_server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn codexdd_candidate_approval_updates_live_tui_source_pin() -> Result<()> {
    Box::pin(run_candidate_approval_fixture(false)).await
}

#[cfg(windows)]
#[tokio::test]
async fn codexdd_candidate_approval_adaptive_trusted_signal_hands_repair_to_validator() -> Result<()>
{
    Box::pin(run_candidate_approval_fixture(true)).await
}

async fn run_candidate_approval_fixture(verify_repair: bool) -> Result<()> {
    let checkout = tempfile::tempdir()?;
    let root = checkout.path();
    let git = |args: &[&str]| -> Result<String> {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()?;
        assert!(
            output.status.success(),
            "fixture Git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr),
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_string())
    };
    git(&["init", "-q"])?;
    git(&["config", "user.name", "CodexDD candidate test"])?;
    git(&["config", "user.email", "codexdd@example.invalid"])?;
    if cfg!(windows) {
        std::fs::create_dir(root.join("scripts"))?;
        for (file, profile) in [
            ("codexdd-test-workpacket.ps1", "work-packet"),
            ("codexdd-test-targeted.ps1", "targeted"),
            ("codexdd-test-independent.ps1", "independent-review"),
        ] {
            std::fs::write(
                root.join("scripts").join(file),
                candidate_validation_script(profile, verify_repair),
            )?;
        }
        git(&["add", "scripts"])?;
    }
    git(&["commit", "--allow-empty", "--no-gpg-sign", "-qm", "base"])?;
    let base_sha = git(&["rev-parse", "HEAD"])?;

    let acknowledgement = |id| {
        responses::sse(vec![
            responses::ev_response_created(id),
            responses::ev_assistant_message(id, "Complete."),
            responses::ev_completed(id),
        ])
    };
    let mut sequence = vec![
        acknowledgement("worker-assignment"),
        acknowledgement("candidate-approval"),
        candidate_fixture_tool(
            "initial-work-packet",
            "run_codexdd_validation",
            r#"{"profile":"work_packet"}"#,
        ),
    ];
    if verify_repair {
        sequence.push(candidate_fixture_tool(
            "repair-handoff",
            "report_adaptive_signal",
            r#"{"kind":"implementation_work","evidence_refs":["initial-work-packet"]}"#,
        ));
    }
    sequence.push(acknowledgement("validation-complete"));
    if verify_repair {
        sequence.extend([
            responses::sse(vec![
                responses::ev_response_created("repair-edit"),
                responses::ev_apply_patch_custom_tool_call(
                    "repair-edit",
                    "*** Begin Patch\n*** Update File: candidate.txt\n@@\n-candidate content\n+repaired content\n*** End Patch\n",
                ),
                responses::ev_completed("repair-edit"),
            ]),
            candidate_fixture_tool("premature-mechanical-validation", "report_adaptive_signal", r#"{"kind":"mechanical_validation"}"#),
            acknowledgement("repair-complete"),
            candidate_fixture_tool("repair-complete-signal", "report_adaptive_signal", r#"{"kind":"mechanical_validation"}"#),
            acknowledgement("mechanical-handoff-complete"),
            candidate_fixture_tool("targeted-retest", "run_codexdd_validation", r#"{"profile":"targeted"}"#),
            candidate_fixture_tool("repaired-work-packet", "run_codexdd_validation", r#"{"profile":"work_packet"}"#),
            candidate_fixture_tool("ready-for-validation", "report_adaptive_signal", r#"{"kind":"ready_for_validation","evidence_refs":["targeted-retest","repaired-work-packet"]}"#),
            acknowledgement("retest-complete"),
            candidate_fixture_tool("independent-review", "run_codexdd_independent_validation", r#"{"profile":"independent_review"}"#),
            candidate_fixture_tool("ready-for-owner-qa", "report_adaptive_signal", r#"{"kind":"ready_for_owner_qa","evidence_refs":["independent-review"]}"#),
            acknowledgement("review-complete"),
        ]);
    }
    let backend = create_mock_responses_server_sequence_unchecked(sequence).await;
    let home = tempfile::tempdir()?;
    let mock_config = MockResponsesConfig::new(&backend.uri());
    let mock_config = if cfg!(windows) {
        // The isolated native fixture writes its validation logs outside the worktree.
        mock_config.with_sandbox_mode("danger-full-access")
    } else {
        mock_config
    };
    let mock_config = if verify_repair {
        mock_config.with_model(AdaptiveFamily::Luna.model())
    } else {
        mock_config
    };
    mock_config.write(home.path())?;
    let config = ConfigBuilder::default()
        .codex_home(home.path().to_path_buf())
        .harness_overrides(ConfigOverrides {
            cwd: Some(root.to_path_buf()),
            ..Default::default()
        })
        .build()
        .await?;
    let mut server = crate::start_embedded_app_server_for_picker(&config).await?;
    let mut started = server.start_thread(&config).await?;
    let thread_id = started.session.thread_id;
    let model = started.session.model.clone();
    let assignment = format!(
        "[adaptive_worker]\nrole = \"implementation\"\nauthorized_scope = \"isolated source packet\"\ntask_kind = \"source_change\"\nsource_root = '{}'\nsource_sha = \"{base_sha}\"\nrequired_gates = [{{ kind = \"source_profile\", profile = \"work_packet\" }}, {{ kind = \"independent_validation\" }}]\n\nWork only on the isolated candidate.",
        root.display(),
    );
    let text_input = |text| {
        vec![UserInput::Text {
            text,
            text_elements: Vec::new(),
        }]
    };
    // Establish an existing Worker on both sides before exercising the later
    // owner approval through the ordinary App submission route.
    let initial_turn = server
        .turn_start(
            thread_id,
            uuid::Uuid::new_v4().to_string(),
            text_input(assignment.clone()),
            None,
            root.to_path_buf(),
            None,
            None,
            TurnPermissionsOverride::Preserve,
            &[],
            model.clone(),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await?;
    time::timeout(Duration::from_secs(45), async {
        while let Some(event) = server.next_event().await {
            if let AppServerEvent::ServerNotification(notification) = event
                && let ServerNotification::TurnCompleted(done) = *notification
                && done.thread_id == thread_id.to_string()
                && done.turn.id == initial_turn.turn.id
            {
                return;
            }
        }
        panic!("app-server closed before the first turn completed");
    })
    .await?;
    let state = &mut started.session.adaptive_effort;
    assert!(state.observe_worker_assignment_text(&assignment).unwrap());
    state.enabled = true;
    state.complexity_class = Some(AdaptiveComplexityClass::Standard);
    state.implementation_phase = Some(AdaptiveImplementationPhase::MechanicalValidation);

    let (mut app, mut events, _ops) = make_test_app_with_channels().await;
    app.local_settings = crate::local_settings::LocalSettings::from(&config);
    app.config = config;
    let mut tui = crate::tui::test_support::make_test_tui()?;
    app.replace_chat_widget_with_app_server_thread(
        &mut tui,
        started,
        session_lifecycle::ThreadAttachPresentation::Fresh,
        /*initial_user_message*/ None,
    )
    .await?;
    assert!(
        app.chat_widget
            .adaptive_implementation_mechanical_validation_active()
    );

    std::fs::write(root.join("candidate.txt"), "candidate content\n")?;
    git(&["add", "candidate.txt"])?;
    git(&["commit", "--no-gpg-sign", "-qm", "candidate"])?;
    let candidate_sha = git(&["rev-parse", "HEAD"])?;
    let owner_turn = |text| {
        AppCommand::user_turn(
            uuid::Uuid::new_v4().to_string(),
            text_input(text),
            root.to_path_buf(),
            AskForApproval::Never,
            None,
            model.clone(),
            verify_repair.then_some(ReasoningEffortConfig::Low),
            None,
            None,
            None,
            None,
        )
    };
    let approval = owner_turn(format!(
        "[codexdd_candidate]\nprevious_sha = \"{base_sha}\"\ncandidate_sha = \"{candidate_sha}\"\n\nApprove this exact candidate."
    ));
    let dirty_path = root.join("untracked.txt");
    std::fs::write(&dirty_path, "must be preserved")?;
    let rejection = app
        .try_submit_active_thread_op_via_app_server(&mut server, thread_id, &approval)
        .await
        .expect_err("Core must reject a dirty candidate");
    assert!(format!("{rejection:#}").contains("candidate is dirty"));
    assert_eq!(std::fs::read_to_string(&dirty_path)?, "must be preserved");
    std::fs::remove_file(dirty_path)?;

    assert!(
        app.try_submit_active_thread_op_via_app_server(&mut server, thread_id, &approval)
            .await?
    );
    drive_candidate_fixture_turn(&mut app, &mut server, thread_id).await?;
    assert_candidate_fixture_source(&app, &candidate_sha);

    if cfg!(windows) {
        if verify_repair {
            let state = app.chat_widget.adaptive_effort_for_test_mut();
            state.starting_family = Some(AdaptiveFamily::Luna);
            state.current_family = Some(AdaptiveFamily::Luna);
            state.current_effort = Some(AdaptiveEffort::Low);
            state.budget_mode = AdaptiveBudgetMode::Conserve;
            state.attempt_number = 1;
            state.complexity_class = Some(AdaptiveComplexityClass::Routine);
            app.chat_widget
                .set_reasoning_effort(Some(ReasoningEffortConfig::Low));
        }
        assert!(
            app.chat_widget
                .adaptive_implementation_mechanical_validation_active()
        );
        let validation =
            owner_turn("Run the native work_packet profile for this candidate.".to_string());
        assert!(
            app.try_submit_active_thread_op_via_app_server(&mut server, thread_id, &validation)
                .await?
        );
        let items = drive_candidate_fixture_turn(&mut app, &mut server, thread_id).await?;
        check_candidate_fixture_receipt(
            &items,
            "initial-work-packet",
            "work_packet",
            &candidate_sha,
            !verify_repair,
        );
    }

    if verify_repair {
        let state = app.chat_widget.adaptive_effort_for_test();
        assert_eq!(state.validation_repair_cycles_used, 1);
        assert_eq!(
            state.validation_repair_fingerprint.as_deref(),
            Some("v1:work_packet:candidate-handoff")
        );
        assert!(state.validation_targeted_retest_required);
        assert_eq!(
            state.implementation_phase,
            Some(AdaptiveImplementationPhase::Implementation)
        );

        let repair = next_candidate_fixture_successor(
            &mut app,
            &mut events,
            AdaptivePendingDecision::ResumeImplementation,
        );
        assert!(
            app.try_submit_active_thread_op_via_app_server(&mut server, thread_id, &repair)
                .await?
        );
        drive_candidate_fixture_turn(&mut app, &mut server, thread_id).await?;
        assert_eq!(
            std::fs::read_to_string(root.join("candidate.txt"))?.trim(),
            "repaired content"
        );
        assert_eq!(git(&["status", "--porcelain"])?, "M candidate.txt");
        let state = app.chat_widget.adaptive_effort_for_test();
        assert!(state.pending_attempt.is_none());
        assert_eq!(state.workflow_terminal, None);
        assert!(
            std::iter::from_fn(|| events.try_recv().ok())
                .all(|event| !matches!(event, AppEvent::CodexOp(AppCommand::UserTurn { .. })))
        );
        assert_candidate_fixture_source(&app, &candidate_sha);

        git(&["add", "candidate.txt"])?;
        git(&["commit", "--no-gpg-sign", "-qm", "repair candidate"])?;
        let repaired_sha = git(&["rev-parse", "HEAD"])?;
        let approve_repair = owner_turn(format!(
            "[codexdd_candidate]\nprevious_sha = \"{candidate_sha}\"\ncandidate_sha = \"{repaired_sha}\"\n\nApprove this exact repaired candidate. Report mechanical_validation and end the turn."
        ));
        assert!(
            app.try_submit_active_thread_op_via_app_server(&mut server, thread_id, &approve_repair)
                .await?
        );
        drive_candidate_fixture_turn(&mut app, &mut server, thread_id).await?;
        assert_candidate_fixture_source(&app, &repaired_sha);
        let state = app.chat_widget.adaptive_effort_for_test();
        assert_eq!(
            state
                .gate_ledger
                .as_ref()
                .expect("rebound owner gate ledger")
                .outstanding(&state.evidence_registry)
                .len(),
            2,
            "the new SHA must start with both gates pending"
        );
        assert_eq!(state.validation_repair_cycles_used, 1);
        assert!(
            app.chat_widget
                .adaptive_implementation_mechanical_validation_active()
        );

        let retest = next_candidate_fixture_successor(
            &mut app,
            &mut events,
            AdaptivePendingDecision::EnterMechanicalValidation,
        );
        assert!(
            app.try_submit_active_thread_op_via_app_server(&mut server, thread_id, &retest)
                .await?
        );
        let items = drive_candidate_fixture_turn(&mut app, &mut server, thread_id).await?;
        let targeted = check_candidate_fixture_receipt(
            &items,
            "targeted-retest",
            "targeted",
            &repaired_sha,
            true,
        );
        let work_packet = check_candidate_fixture_receipt(
            &items,
            "repaired-work-packet",
            "work_packet",
            &repaired_sha,
            true,
        );
        assert!(
            targeted < work_packet,
            "targeted must run before work_packet"
        );
        let state = app.chat_widget.adaptive_effort_for_test();
        assert_eq!(
            state.workflow_terminal,
            Some(AdaptiveWorkflowTerminal::ReadyForValidation)
        );
        assert!(!state.validation_targeted_retest_required);
        assert!(state.pending_attempt.is_none());
        Box::pin(verify_candidate_fixture_review(
            &mut app,
            &mut server,
            &mut tui,
            &mut events,
            thread_id,
            &repaired_sha,
        ))
        .await?;
    }
    server.shutdown().await?;
    Ok(())
}

async fn verify_candidate_fixture_review(
    app: &mut App,
    server: &mut AppServerSession,
    tui: &mut crate::tui::Tui,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<AppEvent>,
    implementation: ThreadId,
    repaired_sha: &str,
) -> Result<()> {
    let mut handoffs = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| matches!(event, AppEvent::StartAutomaticValidation { .. }));
    let handoff = handoffs.next().expect("automatic Validator handoff");
    assert!(handoffs.next().is_none(), "duplicate Validator handoff");
    let AppEvent::StartAutomaticValidation {
        origin_thread_id,
        source_sha,
        ..
    } = &handoff
    else {
        unreachable!("only automatic Validator handoffs were selected");
    };
    assert_eq!(*origin_thread_id, implementation);
    assert_eq!(source_sha, repaired_sha);
    app.handle_event(tui, server, handoff).await?;

    let validator = app.chat_widget.thread_id().expect("fresh Validator thread");
    assert_ne!(validator, implementation);
    assert_candidate_fixture_source(app, repaired_sha);
    let state = app.chat_widget.adaptive_effort_for_test();
    assert_eq!(state.review_origin_thread_id, Some(implementation));
    assert_eq!(state.worker_context.role, AdaptiveWorkerRole::Validation);
    assert_eq!(state.workflow_terminal, None);
    let ledger = state.gate_ledger.as_ref().expect("owner gate requirements");
    assert_eq!(
        ledger
            .outstanding(&state.evidence_registry)
            .into_iter()
            .map(|gate| gate.gate)
            .collect::<Vec<_>>(),
        vec![AdaptiveRequiredGate::IndependentValidation]
    );

    let mut assignments =
        std::iter::from_fn(|| events.try_recv().ok()).filter_map(|event| match event {
            AppEvent::CodexOp(op @ AppCommand::UserTurn { .. }) => Some(op),
            AppEvent::SubmitThreadOp {
                thread_id,
                op: op @ AppCommand::UserTurn { .. },
            } if thread_id == validator => Some(op),
            _ => None,
        });
    let assignment = assignments.next().expect("automatic Validator assignment");
    assert!(
        assignments.next().is_none(),
        "duplicate Validator assignment"
    );
    assert!(
        app.try_submit_active_thread_op_via_app_server(server, validator, &assignment)
            .await?
    );
    let items = drive_candidate_fixture_turn(app, server, validator).await?;
    check_candidate_fixture_receipt(
        &items,
        "independent-review",
        "independent_review",
        repaired_sha,
        true,
    );
    let state = app.chat_widget.adaptive_effort_for_test();
    assert_eq!(
        state.workflow_terminal,
        Some(AdaptiveWorkflowTerminal::ReadyForOwnerQa)
    );
    assert!(
        state
            .gate_ledger
            .as_ref()
            .expect("owner gate requirements")
            .ready_for_owner_qa(&state.evidence_registry)
    );
    Ok(())
}

fn candidate_fixture_tool(id: &str, tool: &str, arguments: &str) -> String {
    responses::sse(vec![
        responses::ev_response_created(id),
        responses::ev_function_call(id, tool, arguments),
        responses::ev_completed(id),
    ])
}

fn candidate_validation_script(profile: &str, verify_repair: bool) -> String {
    let failure = if verify_repair {
        format!(
            r#"if ((Get-Content -Raw -LiteralPath 'candidate.txt').Trim() -ne 'repaired content') {{
[Console]::Out.WriteLine('CODEXDD_VALIDATION_JSON {{"contract_version":1,"event":"stage_end","profile":"{profile}","stage":"candidate-handoff","ordinal":1,"stage_count":1,"status":"fail","native_exit_code":1}}')
[Console]::Out.WriteLine('CODEXDD_VALIDATION_JSON {{"contract_version":1,"event":"profile_end","profile":"{profile}","status":"fail","exit_code":1,"completed_stages":0,"failed_stage":"candidate-handoff"}}')
exit 1
}}"#
        )
    } else {
        String::new()
    };
    format!(
        r#"[Console]::Out.WriteLine('CODEXDD_VALIDATION_JSON {{"contract_version":1,"event":"profile_begin","profile":"{profile}","stage_count":1}}')
[Console]::Out.WriteLine('CODEXDD_VALIDATION_JSON {{"contract_version":1,"event":"stage_begin","profile":"{profile}","stage":"candidate-handoff","ordinal":1,"stage_count":1}}')
{failure}
[Console]::Out.WriteLine('CODEXDD_VALIDATION_JSON {{"contract_version":1,"event":"stage_end","profile":"{profile}","stage":"candidate-handoff","ordinal":1,"stage_count":1,"status":"pass","native_exit_code":0}}')
[Console]::Out.WriteLine('CODEXDD_VALIDATION_JSON {{"contract_version":1,"event":"profile_end","profile":"{profile}","status":"pass","exit_code":0,"completed_stages":1}}')
exit 0
"#
    )
}

async fn drive_candidate_fixture_turn(
    app: &mut App,
    server: &mut AppServerSession,
    thread_id: ThreadId,
) -> Result<Vec<ThreadItem>> {
    let thread_id = thread_id.to_string();
    Ok(time::timeout(Duration::from_secs(90), async {
        let mut items = Vec::new();
        while let Some(event) = server.next_event().await {
            let mut completed = false;
            if let AppServerEvent::ServerNotification(notification) = &event {
                match notification.as_ref() {
                    ServerNotification::ItemCompleted(item) if item.thread_id == thread_id => {
                        items.push(item.item.clone());
                    }
                    ServerNotification::TurnCompleted(done) if done.thread_id == thread_id => {
                        assert_eq!(done.turn.status, TurnStatus::Completed, "{done:?}");
                        completed = true;
                    }
                    _ => {}
                }
            }
            app.handle_app_server_event(server, event).await;
            while let Some(event) = app
                .active_thread_rx
                .as_mut()
                .and_then(|rx| rx.try_recv().ok())
            {
                app.handle_thread_event_now(event);
            }
            if completed {
                return items;
            }
        }
        panic!("app-server closed before the fixture turn completed");
    })
    .await?)
}

fn check_candidate_fixture_receipt(
    items: &[ThreadItem],
    call_id: &str,
    profile: &str,
    sha: &str,
    passed: bool,
) -> usize {
    let (index, receipt) = items
        .iter()
        .enumerate()
        .find(|(_, item)| matches!(item, ThreadItem::DynamicToolCall { id, .. } if id == call_id))
        .unwrap_or_else(|| panic!("missing {profile} Core receipt {call_id}: {items:?}"));
    let ThreadItem::DynamicToolCall {
        arguments,
        status,
        success,
        ..
    } = receipt
    else {
        unreachable!("the receipt was selected as a dynamic tool call");
    };
    assert_eq!(*status, DynamicToolCallStatus::Completed, "{arguments}");
    assert_eq!(*success, Some(passed), "{arguments}");
    assert_eq!(arguments["head_sha"], sha);
    assert_eq!(arguments["profile"], profile);
    assert_eq!(arguments["result"], if passed { "pass" } else { "fail" });
    index
}

fn assert_candidate_fixture_source(app: &App, sha: &str) {
    let state = app.chat_widget.adaptive_effort_for_test();
    let pin = state
        .assignment_preflight
        .as_ref()
        .expect("approved source pin");
    assert_eq!(pin.source_sha, sha);
    assert!(
        state
            .gate_ledger
            .as_ref()
            .expect("owner gate manifest")
            .matches_authorized_source(
                state.worker_context.authorized_scope.as_deref().unwrap(),
                Path::new(&pin.source_root),
                sha,
            )
    );
}

fn next_candidate_fixture_successor(
    app: &mut App,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<AppEvent>,
    decision: AdaptivePendingDecision,
) -> AppCommand {
    app.chat_widget.maybe_submit_adaptive_successor();
    let state = app.chat_widget.adaptive_effort_for_test();
    assert!(matches!(&state.successor_admission,
        Some(AdaptiveSuccessorAdmission::Consumed(permit)) if permit.decision == decision));
    let mut turns = std::iter::from_fn(|| events.try_recv().ok()).filter_map(|event| match event {
        AppEvent::CodexOp(op @ AppCommand::UserTurn { .. }) => Some(op),
        _ => None,
    });
    let successor = turns
        .next()
        .expect("missing controller-authorized successor");
    assert!(
        turns.next().is_none(),
        "more than one continuation was submitted"
    );
    successor
}

#[tokio::test]
async fn misalignment_policy_blocks_queued_turns_and_goal_resumption() -> Result<()> {
    let (mut app, _app_event_rx, mut op_rx) = make_test_app_with_channels().await;
    let checkout = tempfile::tempdir()?;
    app.config.cwd = AbsolutePathBuf::from_absolute_path(checkout.path())?;
    for args in [
        vec!["init", "--quiet"],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "initial",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(checkout.path())
                .status()?
                .success()
        );
    }
    let mut tui = crate::tui::test_support::make_test_tui()?;
    let mut app_server = crate::start_embedded_app_server_for_picker(&app.config).await?;
    let started = app_server.start_thread(&app.config).await?;
    let thread_id = started.session.thread_id;
    let session = started.session.clone();
    app.enqueue_primary_thread_session(started.session, started.turns)
        .await?;
    app_server
        .thread_goal_set(
            thread_id,
            Some("Do not restart this stopped goal".to_string()),
            Some(ThreadGoalStatus::Blocked),
            /*token_budget*/ None,
        )
        .await?;
    app.chat_widget
        .restore_user_message_to_composer("queued before terminal failure".into());
    app.chat_widget
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let queued_turn = next_user_turn_op(&mut op_rx);
    let failed_turn = Turn {
        error: Some(AppServerTurnError {
            misalignment: None,
            message: "misalignment policy violation".to_string(),
            codex_error_info: Some(CodexErrorInfo::MisalignmentPolicyViolation),
            additional_details: None,
        }),
        ..test_turn("turn-1", TurnStatus::Failed, Vec::new())
    };
    app.enqueue_primary_thread_session(session, vec![failed_turn])
        .await?;
    let precaution = render_bottom_popup(&app.chat_widget, /*width*/ 80);
    let AppServerRequestId::Integer(next_request_id) = app_server.next_request_id() else {
        unreachable!("embedded app-server request IDs are integers");
    };

    app.maybe_prompt_resume_paused_goal_after_resume(&mut app_server, thread_id)
        .await;
    for event in [
        AppEvent::CodexOp(queued_turn),
        AppEvent::CodexOp(crate::app_command::AppCommand::ExecApproval {
            id: "queued-approval".to_string(),
            turn_id: None,
            decision: codex_app_server_protocol::CommandExecutionApprovalDecision::Accept,
        }),
        AppEvent::SetThreadGoalStatus {
            thread_id,
            status: ThreadGoalStatus::Active,
        },
        AppEvent::SetThreadGoalDraft {
            thread_id,
            draft: crate::goal_files::GoalDraft {
                objective: "Do not replace this stopped goal".to_string(),
                ..Default::default()
            },
            mode: crate::app_event::ThreadGoalSetMode::ReplaceExisting,
        },
        AppEvent::StartSide {
            parent_thread_id: thread_id,
            user_message: Some("Do not fork this stopped thread".into()),
        },
        AppEvent::ForkCurrentSession { name: None },
        AppEvent::StartManagedWorktree {
            mode: crate::app_event::ManagedWorktreeMode::Fork,
            name: None,
            worker_binding: None,
        },
        AppEvent::OpenAgentPicker,
        AppEvent::SelectAgentThread(thread_id),
    ] {
        app.handle_event(&mut tui, &mut app_server, event).await?;
    }

    assert!(!app.config.codex_home.join("worktrees").exists());
    assert_eq!(
        app_server.next_request_id(),
        AppServerRequestId::Integer(next_request_id + 1)
    );
    assert_eq!(
        render_bottom_popup(&app.chat_widget, /*width*/ 80),
        precaution
    );
    assert_eq!(
        app_server
            .thread_goal_get(thread_id)
            .await?
            .goal
            .unwrap()
            .status,
        ThreadGoalStatus::Blocked
    );

    app_server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn misalignment_policy_in_parent_stops_active_side_conversation() -> Result<()> {
    let (mut app, _app_event_rx, mut op_rx) = make_test_app_with_channels().await;
    let parent_thread_id = ThreadId::new();
    let side_thread_id = ThreadId::new();
    app.primary_thread_id = Some(parent_thread_id);
    app.active_thread_id = Some(side_thread_id);
    app.side_threads
        .insert(side_thread_id, SideThreadState::new(parent_thread_id));
    app.chat_widget.handle_thread_session(test_thread_session(
        side_thread_id,
        app.config.cwd.to_path_buf(),
    ));
    app.chat_widget
        .restore_user_message_to_composer("pending side turn".into());
    app.chat_widget
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    while op_rx.try_recv().is_ok() {}

    app.enqueue_thread_notification(
        parent_thread_id,
        ServerNotification::Error(ErrorNotification {
            error: AppServerTurnError {
                misalignment: None,
                message: "misalignment policy violation".to_string(),
                codex_error_info: Some(CodexErrorInfo::MisalignmentPolicyViolation),
                additional_details: None,
            },
            will_retry: false,
            thread_id: parent_thread_id.to_string(),
            turn_id: "parent-turn".to_string(),
        }),
    )
    .await?;

    assert!(app.chat_widget.has_misalignment_policy_violation());
    assert!(
        render_bottom_popup(&app.chat_widget, /*width*/ 80)
            .contains("Chat stopped as a precaution")
    );
    assert_matches!(op_rx.try_recv(), Ok(Op::Interrupt));

    Ok(())
}

#[tokio::test]
async fn launch_permissions_preserve_server_owned_constrained_profile() -> Result<()> {
    let (mut app, _events, _ops) = make_test_app_with_channels().await;
    app.harness_overrides.sandbox_mode =
        Some(codex_protocol::config_types::SandboxMode::DangerFullAccess);
    app.config
        .permissions
        .set_permission_profile(PermissionProfile::Disabled)?;
    app.remember_launch_permissions();
    let mut profile = PermissionProfile::workspace_write();
    let PermissionProfile::Managed {
        file_system: ManagedFileSystemPermissions::Restricted { entries, .. },
        ..
    } = &mut profile
    else {
        unreachable!("workspace-write uses managed permissions");
    };
    entries.push(FileSystemSandboxEntry {
        path: FileSystemPath::GlobPattern {
            pattern: "**/*.secret".into(),
        },
        access: FileSystemAccessMode::Deny,
        missing_path_behavior: None,
    });
    app.config.permissions.set_permission_profile(profile)?;
    app.harness_overrides.sandbox_mode =
        Some(codex_protocol::config_types::SandboxMode::WorkspaceWrite);
    app.remember_launch_permissions();
    assert_eq!(app.runtime_permission_profile_override, None);
    Ok(())
}

#[tokio::test]
async fn unsupported_legacy_permissions_are_shown_without_exiting() -> Result<()> {
    let (mut app, mut app_event_rx, mut op_rx) = make_test_app_with_channels().await;
    let mut tui = crate::tui::test_support::make_test_tui()?;
    let mut app_server = Box::pin(crate::start_embedded_app_server_for_picker(&app.config)).await?;
    let thread_id = ThreadId::new();
    app.active_thread_id = Some(thread_id);
    app.chat_widget
        .handle_thread_session(test_thread_session(thread_id, app.config.cwd.to_path_buf()));

    let extra_root = codex_utils_absolute_path::AbsolutePathBuf::resolve_path_against_base(
        "extra",
        app.config.cwd.as_path(),
    );
    let permission_profile = PermissionProfile::Managed {
        network: NetworkSandboxPolicy::Restricted,
        file_system: ManagedFileSystemPermissions::Restricted {
            entries: vec![
                FileSystemSandboxEntry {
                    path: FileSystemPath::Special {
                        value: FileSystemSpecialPath::Root,
                    },
                    access: FileSystemAccessMode::Read,
                    missing_path_behavior: None,
                },
                FileSystemSandboxEntry {
                    path: FileSystemPath::Path {
                        path: extra_root.into(),
                    },
                    access: FileSystemAccessMode::Write,
                    missing_path_behavior: None,
                },
            ],
            glob_scan_max_depth: None,
        },
    };
    app.config
        .permissions
        .set_permission_profile(permission_profile.clone())?;
    app.chat_widget.set_permission_profile_with_active_profile(
        permission_profile,
        /*active_permission_profile*/ None,
    )?;
    app.runtime_permission_profile_override =
        Some(RuntimePermissionProfileOverride::from_config(&app.config));
    while app_event_rx.try_recv().is_ok() {}

    app.chat_widget
        .restore_user_message_to_composer(UserMessage::from("hello"));
    app.chat_widget
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let op = next_user_turn_op(&mut op_rx);
    app.chat_widget
        .restore_user_message_to_composer(UserMessage::from("queued follow-up"));
    app.chat_widget
        .handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.chat_widget.has_queued_follow_up_messages());
    while let Ok(event) = app_event_rx.try_recv() {
        app.handle_event(&mut tui, &mut app_server, event).await?;
    }

    let control = app
        .handle_event(&mut tui, &mut app_server, AppEvent::CodexOp(op))
        .await?;

    assert!(matches!(control, AppRunControl::Continue));
    assert!(app.chat_widget.has_queued_follow_up_messages());
    let error_cell = std::iter::from_fn(|| app_event_rx.try_recv().ok())
        .find_map(|event| match event {
            AppEvent::InsertHistoryCell(cell) => Some(cell),
            _ => None,
        })
        .expect("unsupported permissions should be added to history");
    insta::assert_snapshot!(
        lines_to_single_string(&error_cell.display_lines(/*width*/ 200)),
        @"■ Failed to start turn: the selected permission profile cannot be safely represented by the legacy app-server sandbox policy; select a named or legacy-compatible permission profile"
    );

    app.handle_event(
        &mut tui,
        &mut app_server,
        AppEvent::SettingsSelectionSettled,
    )
    .await?;
    assert!(app.chat_widget.has_queued_follow_up_messages());

    app.config
        .permissions
        .set_permission_profile(PermissionProfile::read_only())?;
    app.chat_widget.set_permission_profile_with_active_profile(
        PermissionProfile::read_only(),
        /*active_permission_profile*/ None,
    )?;
    app.runtime_permission_profile_override =
        Some(RuntimePermissionProfileOverride::from_config(&app.config));
    app.handle_event(
        &mut tui,
        &mut app_server,
        AppEvent::SettingsSelectionSettled,
    )
    .await?;
    assert!(!app.chat_widget.has_queued_follow_up_messages());

    app_server.shutdown().await?;
    Ok(())
}
