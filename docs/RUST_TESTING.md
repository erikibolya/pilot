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

Live-only checks (need a human at the microphone): speaking a follow-up while a task is running, muting during listening/recording/working, and confirming the overlay mic icon changes visually.
