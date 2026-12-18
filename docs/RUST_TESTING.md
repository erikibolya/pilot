# Rust / Tauri test inventory

Run everything locally:

```bash
cargo test --workspace
(cd apps/desktop/src-tauri && cargo test)
(cd apps/desktop && npm run typecheck && npm test)
```

| Feature (user-visible) | Test |
|---|---|
| Speech during a running task reaches the planner as a follow-up (supplement or redirect) | `pilot-client`: `followups_are_forwarded_while_task_is_running`; `pilot-brain`: `user_followup_during_running_task_is_forwarded_to_next_planner_turn`; `pilot-protocol`: `user_followup_round_trips_and_defaults_empty_text` |
| Follow-up keeps the task alive even after `done` and is included in the next prompt | `pilot-brain`: same server test checks `user_followups` and "DODATEČNÉ POKYNY BĚHEM PRÁCE" in the prompt |
| Mic mute button in listening overlay (all modes, hit-testing, DPI, visual state) | `pilot-windows`: `listening::tests::control_buttons_layout_and_hit_testing`, `listening::tests::paused_mode_and_control_actions`, `listening::tests::test_double_delivers_actions_from_controls`, `listening::test_double::tests::test_double_set_muted_is_thread_safe_and_persists` |
| Mute state toggles at runtime | `pilot-desktop`: `state::tests::mute_flag_toggles_and_starts_unmuted` |
| Terminal/script launches need Full autonomy + explicit opt-in | `pilot-protocol`: `autonomy_opt_in_flags_require_level`; `pilot-settings`: `autonomy_policy_terminal_requires_full_level_and_opt_in`; `pilot-gate`: `terminal_opt_in_allows_shell_and_script_launches_only_at_full_autonomy` |
| Settings UI exposes the terminal opt-in at level 4 and resets/clears it | `apps/desktop/tests/settings.test.tsx`: "changes autonomy level, gates safety switches and persists via save_config" |
| Planner prompt exposes enabled opt-ins (passwords/payments/terminal) and continuity rules | `pilot-brain`: `prompt::tests::prompt_autonomy_section_changes_with_level`, plus server test checking the follow-up prompt section |
| `inspect` attaches an enlarged crop of the requested region (clamped, zoomed, unique image) | `pilot-capture`: `crop_upscale_rgb_*`; `pilot-protocol`: `crop_frames_round_trip_and_legacy_frames_default_to_none`; `pilot-brain`: prompt tests for crop description, `vision_temp_file_names_keep_full_frame_and_crop_distinct` |
| Invalid-only / prose-only planner output is sent back for correction instead of ending the task | `pilot-brain`: `invalid_only_output_is_returned_to_planner_for_correction`, `repeated_prose_only_output_stops_after_retry_cap` |
| Pilot overlays are excluded from vision screenshots and window-move capture settles | `pilot-windows`: overlay window creation calls `exclude_window_from_capture` (`WDA_EXCLUDEFROMCAPTURE`); live-checked after install (BitBlt capture no longer contains the overlay) |
| Web focus/verification rules, scroll range and inspect semantics in the prompt | `pilot-brain`: `prompt_documents_scroll_limits_inspect_and_web_verification`, `prompt_describes_attached_frame_or_placeholder` |
| Long tasks get a 100-turn budget | `pilot-brain`: `multi_turn_stops_after_max_turns_with_limit_summary` (loops `MAX_PLANNER_TURNS`) |
| Structured knowledge DB (SQLite + FTS5): categories, titles, tags, search/ranking, dedupe/update, legacy JSON migration, UI sync, MCP tools | `pilot-lines`: `speech_tasks_and_open`; `pilot-brain`: `knowledge::tests::*`, `remember_persists_knowledge_for_later_tasks_and_forget_removes_it`, prompt knowledge tests; `pilot-mcp`: `knowledge_mcp_tools_add_search_categories_and_delete`; frontend: "manages, searches and filters structured knowledge in Memory & Knowledge" |
| Scheduled/recurring automations in Pilot: interval/daily/once, pause/resume/run-now/delete, persistence, brain commands, runtime due check, UI | `pilot-lines`: automation parse tests; `pilot-brain`: `automations::tests::*`, `automation_commands_schedule_persist_expose_summary_and_remove`, prompt automation tests; frontend: "creates, pauses, runs now and deletes automations in the Automations page" |
| Overlay control slots: idle Mute+Stop (Pause disabled), working Mute+Pause (Stop disabled), paused Mute+Play+Stop; Pause interrupts/resumes work, Stop turns Pilot fully off immediately from idle and from paused until restarted from tray | `pilot-windows`: `listening::tests::control_buttons_layout_and_hit_testing`, `listening::tests::overlay_is_click_through_except_over_visible_control_buttons`, `listening::tests::test_double_delivers_actions_from_controls`, `listening::tests::test_double_show_paused_and_hide_transitions`; `pilot-desktop`: `voice_runtime::tests::stop_is_full_shutdown_in_idle_and_paused_and_ignored_while_working`, `voice_runtime::tests::resume_prompt_keeps_original_task_and_rechecks_screen`; runtime state machine in `voice_runtime.rs` (live-verified) |
| Paused-task card (bottom-right, Allow/Deny style) names the last task while paused | `pilot-windows`: `task_panel::tests::layout_places_card_bottom_right_above_taskbar`, `task_panel::test_double::tests::test_double_tracks_shown_task_and_visibility` (live-verified) |
| IDOS/order continuity prompt rules (search vs ordering, tab strip hygiene, autocomplete, payment verification) | `pilot-brain`: `prompt_documents_scroll_limits_inspect_and_web_verification` |
| Tool/CLI preference with automatic GUI fallback documented for the planner | `pilot-brain`: `prompt_documents_scroll_limits_inspect_and_web_verification` |
| Listening overlay click-through everywhere except control buttons | `pilot-windows`: `listening::tests::overlay_is_click_through_except_over_visible_control_buttons`; live-checked after install with `WindowFromPoint` on pill body vs Mute button |
| OpenCode reasoning-effort variants (`opencode:provider/model#low`, `#high`, `#max`) are parsed, sent in text and vision requests, and model variants are discovered from `/api/model` | `pilot-brain`: `providers::tests::provider_specs_parse_and_canonicalize`, `providers::tests::provider_specs_reject_bad_input`, `providers::tests::model_variants_parse_from_opencode_model_list`, `providers::tests::opencode_model_json_includes_optional_variant` |
| Adaptive effort routing: fast tier for simple first turns, deep tier (`max`/`high`) for complex/open/follow-up tasks, escalation after an unfinished/invalid fast turn; Settings toggle + fast override | `pilot-brain`: `routing::tests::*`, `server::tests::adaptive_effort_uses_fast_for_simple_and_deep_for_complex_tasks`, `server::tests::adaptive_effort_escalates_after_invalid_fast_turn`; `pilot-settings`: default/roundtrip assertions; frontend: "formats brain.provider from provider + model and tests the connection" (adaptive toggle + fast model persistence) |

Live-only checks (need a human at the microphone): speaking a follow-up while a task is running, muting during listening/recording/working, and confirming the overlay mic icon changes visually. `cargo test -p pilot-capture -- --ignored capture_inspected_region_live` checks real inspected crops on an interactive desktop.
