# Reliability and fault matrix (CE-P15-R005)

Each row maps a fault class named by the specification to tests that
inject it, and says what the engine does. All the tests run in the
candidate's gates:

* **G** — `scripts/verify.sh`;
* **B** — the bridge `cargo test`;
* **F** — `npx vitest run`.

The names are test functions. Paths are under `communication-engine/`
unless they start with `src/`.

| Fault | Behaviour required | Tests (gate) |
|---|---|---|
| **Timeout / deadline** | typed outcome; no silent success; no resurrection after the deadline | `communication-engine/tests/audio_faults.rs` `open_timeouts_fail_and_the_late_worker_is_reaped`; `audio_devices.rs` `enumeration_failures_and_timeouts_are_typed_and_keep_the_previous_catalog`; `ce-delivery` `a_hung_provider_times_out_then_fails_the_output_without_resurrection`, `a_silent_provider_times_out_and_backpressure_is_not_a_timeout`; `ce-translate` `malformed_output_bounds_timeouts_and_errors_are_typed`; `ce-semantic` `adapter_errors_deadlines_and_repeated_failure`; `ce-route` `the_deadline_is_terminal`, runtime `timeouts_open_a_circuit_and_a_probe_closes_it_again`; `ce-orchestrate` `deadlines_are_typed_outcomes`; bridge `pipeline_deadlines_reach_the_engine` (G, B) |
| **Cancellation** | terminal; nothing published after it; no fallback restarts it | `ce-route` runtime `a_failure_after_a_stop_never_falls_back`, `a_waiting_fallback_never_outlives_what_it_was_for`; `ce-delivery` `cancel_at_each_stage_is_terminal_on_the_threads`, `cancel_during_synthesis_stops_the_job_and_late_chunks_are_stale`; `ce-conversation` `r008_cancelled_utterances_cancel_their_turns`, `r011_stop_cancels_open_speech_ends_the_floor_and_is_final`; `ce-api` `full_buffers_skip_gaps_are_reported_and_cancel_is_terminal`; bridge `speech_is_paused_corrected_interrupted_and_cancelled` (G, B) |
| **Saturation / backpressure** | bounded queues; explicit refusal or reported drop; finals kept before partials | `ce-translate` `saturation_drops_partials_first_and_reports_overload`; `ce-semantic` `partials_are_coalesced_and_finals_are_never_dropped_while_there_is_room`; `ce-delivery` `a_full_queue_rejects_explicitly_and_bounds_hold`; `ce-memory` `a_full_journal_stops_when_the_policy_says_stop`, `a_full_journal_releases_the_oldest_when_the_policy_says_so`; `ce-conversation` `r010_capacity_is_reported_when_nothing_can_be_released`; `ce-api` `streams_are_ordered_credited_resumable_and_end_once` (credit), `full_buffers_skip_gaps_are_reported_and_cancel_is_terminal`; `ce-route` `the_existing_admission_still_refuses_and_says_so`, `the_decision_ring_is_bounded_and_counts_what_it_drops` (G) |
| **Disconnect / device loss** | the stream ends or is invalidated, never silently restarted; captured data kept; output stops | `communication-engine/tests` `device_loss_invalidates_without_silent_restart_and_keeps_captured_data`, `a_device_missing_from_re_enumeration_invalidates_its_streams`; `ce-modality` `audio_health_distinguishes_lost_devices_and_failed_streams`, runtime `the_device_view_follows_hotplug_without_names`; bridge `a_closed_socket_ends_the_speech_output`; API stream resume on a new connection (`streams_are_ordered_credited_resumable_and_end_once`); SDK `src/sdk/ceApi.test.ts` "fails what is in flight when the connection drops, and refuses new requests" (G, B, F) |
| **Malformed data** | rejected with a typed error; never panics; never invents content | `ce-audio-intel` `malformed_and_hostile_input_never_panics`; `ce-speech` `malformed_adapter_output_is_sanitized_counted_and_never_invented`; `ce-translate` `malformed_output_bounds_timeouts_and_errors_are_typed`; `ce-delivery` `malformed_and_mismatched_chunks_fail_the_delivery`; `ce-semantic` `invalid_inputs_are_rejected_and_finals_still_close`; `ce-memory` `queries_fail_closed_on_bad_bounds`, `cursors_are_bounded_validated_truncate_and_end`; `ce-route` `an_invalid_policy_is_refused`; `ce-modality` `frames_outside_the_declared_capabilities_are_refused`; `ce-api` `the_contract_is_versioned_and_strict` (unknown op or field, bad id, oversized frame); bridge `translation_is_opt_in_and_a_bad_request_is_refused`, `other_api_paths_and_foreign_origins_are_refused` (G, B) |
| **Permission / consent revoked** | capture stops at once; held data released; memory erased; keys cut connections | `ce-modality` `losing_permission_or_the_source_releases_held_frames_at_once`, `audio_permission_and_the_capture_indicator_follow_consent_platform_and_streams`, `visual_frames_need_both_permissions_and_ocr_reads_held_frames_only`; runtime `withdrawing_retention_consent_erases_memory_at_once`, `memory_fails_closed_without_consent_retention_or_an_open_session`; `ce-voice` `a_withdrawal_seen_at_access_erases_the_sessions_data_and_nothing_else`; `ce-delivery` `a_failed_recheck_revokes_the_playing_and_queued_profile_deliveries`; `ce-api` `keys_are_scoped_shown_once_rotated_revoked_and_expire` (G) |
| **Storage failure** | an error, not an empty answer; no partial index; failed deletes make erasure "partial", never resurrected; tampering quarantined | `ce-memory` `a_write_failure_stops_recording_and_indexes_nothing`, `a_store_read_failure_is_an_error_not_an_empty_answer`, `a_failed_delete_is_never_resurrected_and_makes_erasure_partial`, `orphans_are_removed_once_the_store_recovers`, `a_tampered_or_missing_record_is_quarantined_never_returned`; `ce-voice` `a_store_failure_defers_the_withdrawal_and_access_stays_denied`, `stored_metadata_corruption_is_caught_before_any_decision` (G) |
| **Panic / component failure** | contained to the component; reported; the rest continues | `a_panic_in_the_backend_is_contained_and_reported`; `ce-semantic` `a_panicking_adapter_is_contained_and_reported`; `ce-translate` `panics_and_load_failures_end_the_worker_cleanly`; `ce-delivery` `a_panicking_provider_fails_one_delivery_and_the_next_still_plays`; `ce-modality` `one_failing_modality_never_stops_another` (G) |
| **Restart** | stage and pipeline restarts reset state cleanly. A process restart starts empty: memory is in-memory only (D-03), and shutdown erases it | bridge `a_pipeline_runs_every_stage_and_survives_reset_and_restart`, `the_conversation_follows_a_restarted_pipeline`; `ce-audio-intel` `format_change_and_stream_restart_reset_state`; `ce-modality` `a_restarted_source_clock_starts_a_new_map`; `ce-memory` `seeded_runs_keep_order_bounds_and_rebuild_equal_to_incremental`; runtime `sessions_are_isolated_and_closing_or_shutdown_erases` (G, B) |

## Soak

* There is no long-duration soak run. What exists:
  * the repeated runs in `performance.md` (3 × 2 200 API requests, 200 of each run as warm-up, and
    3 × 40 Lab sessions on one bridge process, with no restart and no
    error);
  * the property tests (40 seeds for conversation order, 4 000 for router
    determinism, seeded memory runs).
* A multi-hour soak with memory growth tracking is not claimed. It is
  listed in `risks.md` (R-6).

## Known reliability observations

* **O-1.** Audio sent within ~300 ms of `ready` waits for capture start-up
  (`performance.md`). Nothing is lost.
* **O-2.** Paced `stop` → `final` takes either about 1 ms or about 12 ms
  (`performance.md`; `risks.md` R-14). The cause is not traced.
* **Connection report finding 2.** A pipeline restart could keep the
  conversation. The current behaviour is tested by
  `the_conversation_follows_a_restarted_pipeline`. Whether a restart
  should also reset the conversation is an owner question (`risks.md` R-8).
