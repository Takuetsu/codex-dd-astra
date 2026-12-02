# CodexDD 0.4.7 model integration

The December 2 Windows soak stopped at `/model`. The installed `0.4.6+g3ce21a0e7d00` launched, and its upstream `0.162.0` client catalog omitted GPT‑6.2 Astra and Sol. The [Codex CLI model requirement](https://help.openai.com/en/articles/20001275-chatgpt-work-and-codex) sets the minimum at `0.166.0`.

| Packet | Outcome | Acceptance |
| --- | --- | --- |
| 1.1 | Reconcile upstream `rust-v0.166.0` (`6ff1e1ca3b30fc8b914720681fcf5fe62e95f856`) with the 0.4.6 soak source (`3ce21a0e7d00949d213a75e7c2b6ee5aa1e25b92`) on `dd/codexdd-v0.4.7-gpt-6.2`. | The native build, protocol fixtures, and dependency policy pass. The exact-source candidate approval, bounded repair, targeted retest, and cold-resume checks still pass. |
| 1.2 | Route a GPT‑6.2 adaptive session through Luna, Sol 6.2, and Astra 6.2 using the authenticated catalog and existing authority checks. | The picker exposes both GPT‑6.2 models. The routing tests cover escalation, effort caps, legacy preferences, and selection after resume. |
| 1.3 | Qualify the Windows candidate on `daniel-cl` with the operator's normal profile. | The staged build reports its exact source version, completes one read-only turn on each GPT‑6.2 model, and completes a live adaptive handoff and resume. Confirm package contents and launcher rollback before scheduling the soak. |

Use `py -3 scripts/codexdd_check_soak_models.py <staged-bin-codex.exe> <exact-version>` as the first check in packet 1.3. Run it from the same workspace and with the same Codex profile as the intended soak. A missing model or failed turn stops the check before the installation changes. Run the TUI and adaptive handoff checks on the same package after both live turns pass.
