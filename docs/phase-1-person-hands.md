# Phase 1 contract

T-1462 · Baseline `2574fe9199b8` · Held for the crown. The builder implements the core and writer stubs and connects the normal product entry points. The expected values, five frames and rig verdicts in this ticket are the acceptance criteria.

A hand addressed to the person survives unrelated work. In the two-board observation, a newer reason displaced 39% of hands on one board, unrelated typing cleared 30%, and three asks died unanswered. Phase 1 gives those requests identities on their original tickets. The board-wide inbox, answering in place, crown filtering and archive checklists have no contract here.

## Rulings and their checks

1. **Several hands.** Append in writer order, including raises in the same millisecond. Each ticket owns its ids. Mint a ULID for a new hand and bind the asker to the authenticated session. Keep all other hands in the same order. Checks include `event_by_open_state`, `identical_words_from_a_different_asker_get_their_own_id` and `shim_receipts_duplicate_has_no_effect_and_restart_preserves_both_ids`.
2. **Same words.** Compare the output of main's `sanitize_reason` (single-line scrub, byte limit, trim). Comparison is exact and case-sensitive within ticket and asker. A blank raise or edit is refused. A replay returns the original id and current whole-second age. It writes no bytes, changes no version or file timestamp, emits no activity and raises no second alert. After closure the same words can open a fresh id. Checks include `same_scrubbed_words_replay_the_first_hand_and_its_age`, `a_blank_raise_and_a_blank_edit_leave_the_entire_record_intact`, the two-asker and shim replay scripts, and the per-id notifier script in ruling 11.
3. **Lifetime (A).** The person can lower the selected id on the terminal or their paired phone. Its asker can withdraw it. Archive and delete remove the open hands. Undo while the board still offers it restores the exact ids, askers, words, raise times and order. Restoring from the archive after the offer has moved on starts with no open hands. A snooze preserves the asks for its return. The writer scripts check memory and disk: `undoing_the_offered_archive_restores_both_askers_exactly`, `undoing_the_offered_delete_restores_both_askers_exactly` and `restoring_from_the_archive_after_undo_moves_on_has_no_open_hand`. The snooze, page departure and restart scripts cover the other paths.
4. **Replace and withdraw.** `raise_hand({id,reason})` replaces only the caller's own open row, preserving id, asker, position and original clock. An edit colliding with another of the same asker's open reasons refuses with the existing id and leaves both intact. `lower_hand({id})` withdraws exactly one of the caller's open rows. A stale, foreign or wrong-ticket id changes nothing. The person uses a distinct, id-bearing command. A legacy client's automatic, idless page acknowledgement cannot act on a person hand. Checks include `replacement_keeps_age_and_position_and_refuses_a_collision`, `withdrawing_or_rewording_another_askers_id_changes_nothing`, both writer ownership scripts, `an_old_clients_idless_page_departure_cannot_lower_a_person_hand` and the selected-id wire script.
5. **What the agent sees.** Both edit tools require Annotate or Full on the caller's ticket. The catalog grows from 25 to 26, with `lower_hand` after `raise_hand`. Ordinary reads keep their present tier. The raiser's receipt carries the caller's personal open count on this ticket. Ages are whole elapsed seconds, floored at zero if the clock moved backwards. A normal own `get_ticket` includes the open list even when empty, oldest first. The rest of the ticket follows the existing compact/full contract. Other sessions' summaries keep the representative reason. Checks include `tool_catalog_and_both_annotate_schemas`, `tool_words_describe_ownership_persistence_and_the_crown_exception`, `own_read_includes_only_this_sessions_open_hands` and both shim receipt scripts. PH1/PH2 and their Codex counterparts measure whether the agent understands.
6. **Cap.** Nine open person hands on the entire ticket across all askers. Deduplicate before checking capacity. Edits and withdrawals still work at nine. The tenth distinct raise names the oldest open id and its reason and describes both operations on the caller's own hands. Closing one releases a slot. Checks are `tenth_refused_but_replay_replace_and_withdraw_still_work_at_nine` and `tenth_raise_names_oldest_and_both_available_moves`.
7. **Crown.** Determine whose hand it is when raised. A holder's own hand and a worker hand outside main's crown claim are for the person. Preserve the existing single, transient worker mark and crown wake for workers the crown started, watches or holds. Main already treats a hold as a watch here. Preserve delivery, retries, its quoted reason and the separate told-hand receipt. The crown's acknowledgement consumes its worker mark alone, even if that ticket also has earlier person hands. A later watch cannot take a person's outstanding request. Checks include `the_crowns_own_and_an_unclaimed_workers_asks_stay_with_the_person`, `acknowledging_a_watched_worker_leaves_its_earlier_person_hand_open`, the existing `told_hand_e2e` suite and crown wake tests.
8. **Card.** Show the **oldest** open reason. Main gives the card one short reason line and the cursor card a whole-width line above its name. Keeping that first request visible prevents the observed displacement; ` +2` on both lines accounts for the later requests. Reserve room for the suffix when clipping. One hand has no `+0`. A partial close promotes the oldest survivor. `!1` still means one ticket, including when the same ticket has another needs-you cause. Checks include `card_one`, `card_three`, `any_open_hand_keeps_the_ticket_on_attention_and_off_both_train_lanes` and the phone card case.
9. **Conversation.** Put a hand at its raise time in its asker's conversation. Merge a recorded tool call with the board's row at that position. The reason can change while the row keeps its place. A board-only hand has a row even without a native transcript. Show other askers' words in their own conversations. The state row contains column and creation information. On closing, retain the original row, faded, with the actor and closure time. The ticket retains its latest sixteen closures in closure order across all askers. Native historical transcripts remain the provider's. At either width, each outstanding ask has its own ticket rail row. Selecting it reveals its raise and surrounding words in the asker's conversation. Checks are the three page frames, `hand_rows_interleave_with_their_askers_words_once_at_raise_time`, `person_lower_then_asker_withdraw_records_actor_time_and_original_row` and `sixteen_most_recent_closures_survive_across_askers`.
10. **Phone (C).** The shared card receives `hand: {reason, more}`. The displayed asker’s conversation receives `hands: [{id, ms, reason}]` while open. One tap on a row’s Lower button sends that hand’s id. The row keeps its words and position, loses its button and shows “lowered by you” and the closure time. Preserve scalar reads on older clients. A host advertises `lower_hand_by_id` before a phone offers the control. Checks are `phone_card_counts_the_ticket_while_its_conversation_lists_only_its_asker`, the three phone tests in `web/mesophon/person-hands.test.js` and the paired authorization and writer tests below.
11. **Existing side effects.** The reader and event inventory below covers the distinctions between a person's hand, the crown's worker mark and its already-told memo. Preserve the other board effects of each event.
12. **On disk.** New fields have serde defaults. Flat `open_hands` and `closed_hands` arrays follow the ticket's existing serde conventions. Closed rows keep the original id, author, words and raise time, plus `closed_by` and `closed_ms`. An unclaimed v7 `[raised]` becomes one ticket-local `legacy` hand, with its original author, its original reason and its seconds converted to milliseconds. No hand becomes an empty list. A missing legacy author remains unknown and only the person can explicitly lower it. For a crown-claimed pending mark preserve main's existing crown delivery, including after restart. Save native hand data under per-ticket schema 8 whenever either array is nonempty. A v7 binary skips that ticket with its existing future-version notice and leaves the file alone. **It shows no card for a ticket with three hands.** The next new binary sees all three again. An empty ticket with no retained closures stays readable at v7. Checks include the three-hands downgrade, old-empty, missing-author and closed-only restart scripts. The downgrade oracle freezes the old ticket-header rule; the upgrade uses the actual store.

### Exact public hand fields

An example real raise, its withdrawal and the field on the asker's own ticket are shown below. `H` denotes the validated server-minted ULID. The scripts check every raise and withdrawal receipt key, count, status and word, validate the time and version and bind the same id across calls. On replay the status is `already_open`, on edit `replaced`; the age always uses the original raise. Existing readers that cannot decode the current receipt keep their existing compatible raise response. The protocol-mismatch lifeline accepts an ordinary raise, with the existing session and tier checks.

```json
{"id":"H","reason":"Pick a date","status":"opened","age_secs":0,"open_count":1,"stays":"This hand stays until the person lowers it or you withdraw it.","board_version":12}
{"id":"H","status":"withdrawn","open_count":0}
{"open_hands":[{"id":"H","reason":"Pick a date","age_secs":9}]}
```

### Event by initial state

Here A and B are distinct ids; A is older. Each cell gives the resulting open ids in order. Every row starts from a fresh state. Core checks outcomes and identities. Daemon scripts actually invoke each non-lowering event twice, once with the old single and once with two native askers, and check the saved state. The core table supplies its own fixed ids and clock.

| Event | Empty | A | A, B |
| --- | --- | --- | --- |
| New C | C | A, C | A, B, C |
| Replay A's words by its asker | new id | A, same id | A, B, same A |
| Replace A's words by its asker | refuse | A | A, B |
| Person lowers A / owner withdraws A | refuse | empty | B |
| Other asker edits or withdraws A | refuse | refuse, A | refuse, A, B |
| Archive or delete | empty | empty | empty |
| Undo that archive or delete while offered | empty | A, exact | A, B, exact |
| Restore from archive after the undo offer has moved on | empty | empty | empty |
| Prompt / turn / dialog / focus / park / page / restart | empty | A | A, B |
| One crown-directed worker hand acknowledged | empty | A | A, B |

## Ruling 11 · main's readers and erasers

| Main road | Phase 1 outcome |
| --- | --- |
| `Ticket::hand_raised`, `Board::raised_tickets`, `needs_you_count`, focused status line, board header, folded columns, needs-you ink and card order | **Kept.** Any open hand lights the ticket once. Archived and snoozed tickets are excluded. Ordinary woke, unsent and attention flags keep their own edges. |
| Card renderer, cursor hand row and its short-lived lowered cache | **R8.** Oldest plus the remaining count. On the final explicit close the present quiet cursor-row grace can expire independently of durable conversation history. |
| `notify::Differ::scan`, coalescer, TUI notifier, native banners and sounds | **B.** Each newly opened person-hand id gets a banner with its own reason and the configured needs-you sound, including two openings on one ticket between scans. Replay, replacement and partial closure are quiet. Preserve the person’s notification and privacy settings, crown suppression and independent session/attention events. Checks: `every_new_id_notifies_with_its_reason_while_replays_edits_and_closes_are_quiet` and `two_hands_opened_between_scans_each_get_a_banner_and_the_needs_you_sound`. |
| `train::lane`/planner, `agent_merge_view`, `trainhold::tell_parked_worker`, `inactive_candidate` | **Kept.** Either automatic merge or rebase waits on any hand. Keep the merge explanation, parked-worker follow-up and inactivity eligibility consistent. Person-authorized merge, forge observation and manual holds keep main's own checks. |
| Turn observation, owed prompts, move attribution and automove | **R3.** An ordinary completed turn still moves to its configured column. A hand is no new automove veto. Preserve acknowledgements, prompt counters, move guards, settlement and high-confidence state transitions. |
| `agent_state_view` (live, asleep or stopped), own/keyed `get_ticket` and `list_board`, `word_parts` and seen stamps | **R5/R8.** Summary `state.raised` uses the oldest reason. Own reads add the caller's list. Changes to even the second hand invalidate the hand part of a keyed write receipt. An identical replay leaves it valid. Existing key and conversation authority applies. |
| `agent_raise_hand`, `hear_hand`, crown wake eligibility/finish snapshot, quoted wake, `told`, `crown_hands`, `forget_told_hand`, `crown_wake_events` | **R7.** Keep pending, retried and already-told crown work on its main road. The “hand since lowered” detail refers to the mark named by that wake. A crown-directed mark uses its own words even beside a person's older open hand. Previously told words can expire on main's events without changing any person row. Unattended PRs have forge news and no agent to raise a hand. |
| MCP catalog/tiers/parser, compatibility shim, crown's `PERSONS_STEPS`/wake rules, `UNDER_CROWN`, keyed refusal/help words, board/mod tool exposure | **R4/R5/R7.** State ownership, persistence, own reads and the crown exception factually. Preserve ordinary-turn/delivery facts, the old plain raise lifeline and the no-injected-prompt promise. Agent and crown have the same own-id boundary. |
| Activity feed, local mutation metadata, board version, broadcast | **R2/R4.** Successful distinct raises are separate board events. Keep actor, operation and ticket, with the reason out of the feed. Edits/closures report actual mutations. A replay, foreign edit or cap refusal creates no save, version edge, feed event, relight or wake. No unsolicited prompt is sent to the asker. |
| TUI ticket page and preview (and the transcript dialog until T-1777), native Claude/Codex/agy history extraction; phone `control_board`, `phone_hand`, transcript projection and `withHand` | **R8–10.** Keep the native transcripts read-only. Merge recorded and board-only rows by identity, origin and raise position. Keep single-hand readers usable. Historical provider tool calls may outlive the sixteen board closure records. |
| `apply_change`: Stop, new work without a prompt (including shell work), leaving permission/question/plan dialogs, and lower-confidence signals | **R3.** Neither a turn boundary nor answering a provider's dialog closes a person's hand. Normal handling of the dialog and its input continues. |
| Hook prompt submit, ordinary/relayed/queued prompts, harness notice, Codex new turn or accepted mid-turn steer, `settle_owed` acknowledging a shell line | **R3.** No implicit person close, whoever supplied the prompt. Existing classification still matters for attribution, delivery and main's told-hand memo. |
| `OpenedTicket`, page departure acknowledgement worker, `FocusStart` and `FocusEnd`, park record (deliberate, crown, automatic, inactivity), resume/reclaim/restart | **R3/R7.** Navigation, looking, working, parking and process lifetimes preserve person hands. Keep woke-marker acknowledgement and background responsiveness. Bind a queued lower and its reply to the selected hand id; equal timestamps or a newly raised hand cannot retarget the command. A former client's idless lower cannot clear them. |
| Terminal or paired lower, asker MCP command, archival and deletion | **R3/R4/A/C.** Lower or withdraw closes the named row. Archiving a ticket or column and deleting a ticket close all its open hands. Offered undo restores the exact prior hands. A later archive restore or a duplicate starts with none. A snooze preserves them. |

**Paired authority (C, approved “phone yes”, 2026-11-23).** The owner’s paired device may lower an open person hand on a ticket visible to it. The native command is `{"cmd":"lower_hand_by_id","ticket":"T","hand":"H"}`. The paired request substitutes `"op"` for `"cmd"`. Both target the same command and ticket. Its authorization row is `Action::LowerHand × Resource::Ticket` for Local or Paired. Other principals and target kinds are denied. The daemon obtains Paired from the authenticated owner channel. A claimed paired identity on a local envelope is refused. The grant covers neither raising, replacing nor withdrawing as an asker.

The phone success reply is `{"result":"edited","ticket":"T"}`. A refusal is `{"result":"rejected","message":"…"}`: missing or empty id → `hand id is required`; stale, closed or wrong-ticket id → `hand is not open on this ticket`; hidden or unknown ticket → `ticket unavailable`. Refusals preserve ticket memory and files. An unpaired device gets no channel. A revoked grant gets `{"result":"revoked"}`. The writer records `device:<authenticated id>` as the person and stamps the close time. The phone projects `closed_by:"person"` and `closed_ms`. Tests cover the authorization table, exact wire shape, real paired channel, rejected writer edits, local socket impersonation and the tapped browser row. The crown accepted the rest of this inventory.

## Ticket page navigation

Space opens the ticket page with its normal session selection. Enter on a session enters its pane, and detaching returns to that session row. From the first session, Up (or `k`) selects the newest hand in NEEDS YOU immediately above it. Further Up walks toward the oldest. Down (or `j`) retraces the rows into SESSIONS, then continues through the remaining rail. Selecting a hand brings its asker's transcript and the words around that raise into view on the first frame. The separate `;` shortcut is retired.

*Superseded by T-1962: `X` (on the hand's own head as `X dismiss`) still sends the selected ticket and hand ID, and its row leaves the list at once; the cursor takes the next hand, or the asker's session when none is left. A row lowered elsewhere keeps the rule below.* On an open hand row, `X` sends the selected ticket and hand ID. The cursor, rail order and transcript reading position stay put. The row takes the existing faded hand ink, and the transcript keeps its “lowered by you” attribution and time. Revisiting the row during the same visit shows it there, including after the last hand closes. Leaving and reopening lists only outstanding hands. With none outstanding, NOTES sits at its ordinary distance from SESSIONS. The conversation keeps the closure. Lowercase `x` still sleeps an eligible session.

## Two complete expected screens

The five hand-written files live in `crates/mesimon-tui/testdata/golden/person_hands/`. The tests compare the real rendered buffer and ink to fixed expectations. Golden-update mode cannot regenerate them. The full-width page uses the supported 20-row height and a shell on the rail so the complete hand conversation can be pasted into a ticket note.

### Board with three hands · 120 × 30

```text
 BOARD   mesimon › kanban-tui  !1    7 tickets

   TODO                     2    IN PROGRESS              2    REVIEW                   2    DONE                    1

   Decay treatments       >1y    ⠋ Fix OSC-11 detection >1y    ! Grapheme truncation  >1y    z Painted accent bar  >1y
                                                                 Keep the accent? +2
   Keymap validator       >1y    ⠋ Adopt drawer import  >1y                           T-5

                                                               x Flaky e2e on runner  >1y


















 ! Keep the accent? +2
 T-5 Grapheme truncation ∙ created >1y ago
 enter ticket ∙ HJKL move card ∙ tab description                                                      esc menu ∙ ? keys
```

### Page with three hands, second selected · 120 × 20

```text
 TICKET (T-5)   mesimon › kanban-tui  !1

 Grapheme truncation
 REVIEW for >1y ∙ created >1y ago


  PREVIEW                                                                                  NEEDS YOU                 3

   ! claude raised a hand  >1y                                                             ! Keep the accent?
   Keep the accent?                                                                        ! Which width?
                                                                                           ! Ship the change?
 › ! claude raised a hand  >1y  X lower
   Which width?                                                                            SESSIONS                  2

   ! claude raised a hand  >1y                                                            ✓ ✻ claude               >1y
   Ship the change?                                                                       ◦ $ bash                 >1y



 X lower hand ∙ jk select row ∙ r rename ∙ d delete ∙ n describe                                                 ? keys
```

### Reading a just-lowered hand

On the agy test ticket, the live session raised the first and third hands. The stopped session raised the middle one. These excerpts show the middle hand immediately after `X`. The terminal paints its rail words and transcript body in faded hand ink. The time beside “lowered by you” is the person's local clock.

```text
120 × 30

 PREVIEW                                                    NEEDS YOU
   you                                                        ! Keep the accent?
 ❯ Read the width proof.                                      ¡ Which width?
                                                              ! Ship the change?
   ¡ agy raised a hand  >1y ∙ lowered by you 10:04
   Which width?                                             SESSIONS
                                                              ᐱ agy
   agy                                                        ᐱ agy
   Width proof complete.                                        enter resumes

                                                            NOTES
                                                              ≡ description
```

```text
80 × 24

 NEEDS YOU
   ! Keep the accent?
   ¡ Which width?
   ! Ship the change?
 SESSIONS
   ᐱ agy
   ᐱ agy
     enter resumes
 NOTES
   ≡ description

 PREVIEW
   ¡ agy raised a hand  >1y ∙ lowered by you 10:04
   Which width?
   agy
   Width proof complete.
```

The tests read these facts from rendered cells, including the position of surrounding text before and after lowering. The complete narrow frame and the frame with earlier closures are also checked in. [80 × 24](../crates/mesimon-tui/testdata/golden/person_hands/ticket_three_80x24.txt) · [120 × 30](../crates/mesimon-tui/testdata/golden/person_hands/ticket_closed_120x30.txt)

### Handoff for the revised page

Integration commit `9befb0f90132a090bcb7e47ad9e4abb355b83e3a` has main `ebb8abda` and held Phase 1 `2a4b4571` as parents. The phone conversation kept both the live/thinking/queued-prompt display and the per-hand controls. The integration base passed all 3,578 active workspace unit tests. The independent change above it touches the ticket-page tests, fixtures, expected screens and contract.

| Earlier assertion | Revised expectation |
| --- | --- |
| `lowering_the_selected_hand_shows_the_next_askers_conversation` | Lowering the first hand leaves the first asker's conversation in place. The other ID stays open. |
| `lower_names_the_selected_id_and_cycle_wraps`, `with_none_selected_the_footer_offers_the_key_that_selects_one`, and the help sheet | Walk the rail to the named hand, including when two askers used identical words. Semicolon has no effect on a session or hand row and appears in neither footer nor help. |
| `cycling_to_a_different_asker_shows_their_conversation` and `after_switching_sessions_x_lowers_a_visibly_selected_hand` | The selected index belongs to the hand row. Its asker's conversation appears beside it. One ordinary step up from the second hand selects the first. |
| `x_only_lowers_the_hand_the_drawn_frame_marks`, its long-conversation case, the ninth-hand and empty-seat cases | Read the selection from the visibly marked rail row. Preserve fast-key safety, full words in the preview, orphan authorship and visibility with crowded notes. |
| Chronology and native-call pairing cases | Count a reason once within the transcript. Its second appearance on the rail is expected. |
| Three page frames, `golden_ticket_live_hand_120`, and `narrow_frame_keeps_the_existing_rename_and_delete_keys` | Paint the hand section at either width. The session still offers focus and sleep. Lower belongs to the selected open hand. Keep rename and delete on the narrow footer. |
| `acknowledgement_waits_do_not_block_navigation_or_each_typed_character` and `a_raised_hand_survives_the_board_and_is_lowered_by_leaving_its_page` | Select and draw the hand before X in the fixture. Preserve the existing acknowledgement, page-exit, board-count and fading assertions. |

The normal entry point is `cargo test -p mesimon-tui --lib`. The two new green controls establish that the real agy reader pairs each call to the intended ID and that zero hands preserve the original geometry. The selected-ID daemon wire test also passes. The operator demo uses real agy Hydrogen. Its earlier scenario cue in `ci/demo/scenarios/hands-that-stay.toml` still advertises semicolon and needs the rail directions when the demo is updated.

**24 expected TUI failures on the integration implementation**

```text
ui::tests::golden_ticket_live_hand_120
ui::tests::phase1_contract::cold_read::lowering_the_selected_hand_keeps_its_askers_conversation
ui::tests::phase1_contract::cold_read::second_read::a_live_pane_without_a_native_transcript_shows_what_x_will_lower
ui::tests::phase1_contract::cold_read::second_read::selecting_the_ninth_hand_on_a_narrow_page_shows_its_words
ui::tests::phase1_contract::cold_read::second_read::third_read::a_full_narrow_note_rail_leaves_room_for_the_selected_ninth_hand
ui::tests::phase1_contract::cold_read::second_read::third_read::cycling_to_an_early_hand_over_a_live_pane_shows_its_words
ui::tests::phase1_contract::hand_invariant::semicolon_leaves_the_cursor_and_only_the_rail_selects_the_other_ask
ui::tests::phase1_contract::hand_invariant::the_key_sheet_lists_the_hand_keys_the_footer_offers
ui::tests::phase1_contract::hand_invariant::x_in_a_long_conversation_lowers_only_a_marked_hand
ui::tests::phase1_contract::hand_invariant::x_only_lowers_the_hand_the_drawn_frame_marks
ui::tests::phase1_contract::hand_rail::arrows_walk_from_sessions_through_each_hand_into_notes_and_back
ui::tests::phase1_contract::hand_rail::lower_by_id_keeps_cursor_rows_and_reading_position
ui::tests::phase1_contract::hand_rail::lowered_rows_last_the_visit_and_reentry_reclaims_the_space
ui::tests::phase1_contract::hand_rail::lowering_while_reading_further_down_keeps_the_same_lines_on_screen
ui::tests::phase1_contract::hand_rail::narrow_selection_reveals_the_matching_agy_raise
ui::tests::phase1_contract::hand_rail::session_focus_returns_to_its_row_and_lower_and_sleep_have_distinct_targets
ui::tests::phase1_contract::hand_rail::wide_selection_reveals_the_matching_agy_raise
ui::tests::phase1_contract::last_read::after_switching_sessions_x_lowers_a_visibly_selected_hand
ui::tests::phase1_contract::last_read::an_empty_session_rail_shows_the_open_hand_after_earlier_closures
ui::tests::phase1_contract::last_read::cycling_hands_in_a_long_conversation_shows_the_selected_question
ui::tests::phase1_contract::lower_names_the_selected_id_even_when_two_askers_used_the_same_words
ui::tests::phase1_contract::page_narrow
ui::tests::phase1_contract::page_person_lowered_and_asker_withdrew
ui::tests::phase1_contract::page_second_selected
```

## Departures from main's tests

These are the existing expectations the behavior decision displaces. The fixture and test additions on this branch leave main's assertions and goldens intact. Numbers refer to the specific test even where several tests share a file.

| No. | Test on main | Ruling and change to its expectation |
| ---: | --- | --- |
| 1 | core `mcp::exactly_twenty_two_tools` | R4/5. Its literal list currently has 25. Insert `lower_hand` and count 26. |
| 2 | core `mcp::the_tier_table_covers_every_tool_once` | R4/5. Include the new tool and command on Annotate, inherited by Full. |
| 3 | core `mcp::the_crown_is_told_a_hand_is_its_road_to_the_person` | R1/5/7. Replace its required “One hand stands per ticket” clause. Preserve the non-directive road and ordinary-turn assertions. |
| 4 | tools `mcp_e2e::agent_board_tools_tier_and_collisions` | R4/5. The advertised Annotate registry gains the withdrawal tool. |
| 5 | crown `crown_e2e::the_crown_lets_one_agent_edit_the_others` | R4/5. Update its hard-coded Full catalog count. The keyed edit authority stays as tested. |
| 6 | tools `raise_hand_e2e::a_raised_hand_outlives_the_turn_and_is_lowered_by_the_person_or_the_next_turn` | R1–5/12. Change the single-slot disk/board expectations, replacement and idless clear. Ordinary prompts and subsequent turns preserve the hands. Agents may withdraw their own id and remain barred from invoking the person's command. Preserve scrub, feed privacy, Stop, archive refusal and train checks. |
| 7 | tools `raise_hand_e2e::a_raised_hand_comes_down_with_the_dialog_it_stood_for` | R3. Answer, refusal and subsequent work keep the ask open. Preserve the dialog and turn-state checks. |
| 8 | tools `raise_hand_e2e::a_raised_hand_comes_down_when_the_person_steps_in_or_parks_the_agent` | R3. Focus enter/leave and deliberate park preserve every person hand. |
| 9 | agents `hook_e2e::a_task_notification_leaves_a_raised_hand_up` | R3. Its final person prompt also leaves the hand up. |
| 10 | agents `provider_e2e::a_steer_goes_into_a_running_codex_turn_and_is_acked_by_the_runtime` | R3. Accepted steer preserves the hand; still one submit, same turn. |
| 11 | crown `crown_e2e::the_board_wakes_the_crown_when_a_started_worker_delivers` | R3/7. A person prompt no longer lowers the crown's **own** hand. Leave the worker's wake and its delivery assertions alone. |
| 12 | crown `crown_e2e::a_codex_crown_s_wake_waits_for_a_person_and_never_sends_their_words` | R3/7. Change the three down assertions for the crown's own hand; preserve draft protection, wake receipt and input attribution. |
| 13 | daemon `notified::a_notification_inside_a_turn_is_nobody_s_prompt` | R3. Its later real prompt also preserves the mark. |
| 14 | `notified::a_notification_waking_an_idle_seat_begins_a_turn_nobody_asked_for` | R3. A person prompt on the idle seat preserves it. |
| 15 | `notified::a_person_s_shell_line_from_the_board_answers_the_hand` | R3. Acknowledging the line keeps the ask. |
| 16 | `notified::each_template_follows_its_authors_hand_rule` | R3. All author classes keep person hands; retain the separate delivery/attribution assertions. |
| 17 | `notified::a_person_can_answer_before_the_board_prompt_is_heard` | R3. A real prompt preceding a board receipt also leaves the original hand up. |
| 18 | `notified::a_dialog_leave_started_by_board_news_keeps_its_origin_while_it_settles` | R3. A person's later settled edge retains the ask. |
| 19 | `notified::a_crowns_released_ask_answers_the_workers_hand` | R3/7. Sending words alone cannot close this fixture's person hand. An actual crown telling keeps its separate acknowledgement. |
| 20 | `notified::board_work_before_the_prompt_or_without_a_prompt_keeps_the_hand` | R3. The following person-authored prompt keeps it too. |
| 21 | `notified::a_persons_whitespace_and_a_missing_hook_cannot_spend_another_receipt` | R3. Both old clearing expectations become persistence checks. Preserve receipt matching. |
| 22 | `notified::a_prompt_from_a_pane_the_seat_never_had_answers_its_hand` | R3. That prompt has no lowering authority. |
| 23 | `notified::a_codex_board_enter_cannot_claim_the_second_turn_in_a_gap` | R3. The second turn still belongs to the person and keeps the ask. |
| 24 | `notified::receipts_expire_and_an_untaken_frame_or_a_midturn_steer_leaves_none` | R3. Keep receipt expiry and steer classification; retain the open hand. |
| 25 | TUI `app::a_raised_hand_survives_the_board_and_is_lowered_by_leaving_its_page` | R3/9. Page exit preserves both hands and the header count. Use an explicit id to exercise last-close fading. |
| 26 | TUI `app::acknowledgement_waits_do_not_block_navigation_or_each_typed_character` | R3/9. Initiate a hand acknowledgement with the new explicit action. Preserve background I/O, key coalescing and woke acknowledgement. |
| 27 | TUI `ui::golden_ticket_raised_120` | R9. Its required `agent asked` on the state row moves to a conversation row. |
| 28 | TUI `ui::golden_ticket_live_hand_120` | R9. Drop the hand from the state row, place it by raise time, retain the attributed quiet row after closure. |
| 29 | TUI `ui::golden_transcript_dialog_hand_120` | R9. A board-only person hand's row remains after closure. Preserve the original raised-hand typography. |
| 30 | TUI `transcript::a_raised_hand_is_new_and_a_lowered_one_is_gone` | R9. Exercise a native row at its raise time and a durable closed row rather than removal. |
| 31 | TUI `transcript::the_files_hands_stay_and_the_newest_with_the_boards_words_is_up` | R9. Keep its legacy transcript fallback. For native rows identity and original position govern a match, including a reworded hand and multiple simultaneous hands. |
| 32 | core `board::a_raised_hand_roundtrips_and_counts` | R8/12. Preserve the v7 scalar fixture and unique ticket count; project the original reason from the migrated hand for the new reader. |
| 33 | daemon `store::a_raised_hand_serializes_with_the_tables` | R12. Its literal table-order check is still a v7 fixture. Native writes with open or retained closed hands use the v8 shape. |

**Compatibility fixtures.** `mcp::raise_hand_parses_and_refuses` still admits the original no-id form and still refuses blank or malformed reasons. The phone's scalar round-trip, `a_raised_hand_rides_the_agent_that_raised_it`, the existing `state.test.js` single-hand case, its browser flow and the tool-only faded transcript golden remain legacy compatibility tests. A scalar input can still exercise them. `old_mcp_receipts_remain_readable_and_incompatible_writes_do_not_happen` continues to protect the old raise response. The crown's `told_hand_e2e` assertions about lowering its own acknowledged worker mark remain in force.

## Verification and limits

Run the following commands **sequentially**. Use an elevated test supervisor for process-owning checks. No test needs a person's live board.

```sh
python3 -B ci/test-run.py -- cargo test -p mesimon-core -p mesimon-daemon -p mesimon-tui --lib --no-fail-fast phase1_contract -- --ignored
python3 -B ci/test-run.py -- cargo test -p mesimon --test tools phase1_contract_e2e -- --ignored
MESIMON_PHASE1_CONTRACT=1 python3 -B ci/test-run.py -- node --test web/mesophon/person-hands.test.js
```

| Gated surface | Failed on the pre-build branch | Passed |
| --- | ---: | ---: |
| Core transitions, tools, notifications and authorization | 17 | 0 |
| Writer, persistence, projections and paired channel | 43 | 7 |
| Terminal frames, keys and conversation chronology | 8 | 0 |
| MCP, local wire and real daemon fixtures | 5 | 0 |
| Phone shared card, transcript and touch control | 3 | 0 |
| **Total** | **76** | **7** |

The seven green controls cover existing behavior on legacy input: Stop with automove, automatic park, inactivity park, harness notice, opening a ticket, snoozing and restoring it, and the old empty ticket. The red tests compiled and executed. They reached the intentional core/writer stubs, main's single-hand clearing and storage, its old receipt/catalog, and the actual renderers. In the wire suite four tests stop at the first missing hand id and the prompt script observes the lost needs-you ticket. A stopped script does not establish the outcome of its later assertions.

```sh
python3 -B ci/test-run.py -- cargo ut
python3 -B ci/test-run.py -- python3 -B -m unittest discover -s ci -p '*rig*test.py'
python3 -B ci/rig.py --check --only PH1,PH2
node --test web/mesophon/person-hands.test.js web/mesophon/state.test.js web/mesophon/assets.test.js
(cd web/mesophon && MESOPHON_UX_FLOW=chat MESOPHON_UX_ENGINE=chromium MESOPHON_UX_SIZES=phone node ux.test.js)
```

Both providers have two separate cases. Claude PH1 and Codex `hand-keep` give the same seated agent an unrelated arithmetic turn with a hand already open. The judge requires the answer, the same open id, owner, words and raise time, and zero hand calls during that turn. PH2 and `hand-withdraw` cancel the original label review. The judge requires the second-turn answer, a withdrawal attempt, the original id closed by its asker, and zero open hands. Four synthetic native histories and the negative judge tests distinguish a duplicate call suppressed by the board, a replaced hand, a missing turn and a person's close. The offline rig suite passed 153 tests, including the six new judge tests. Both Claude cases passed preflight. The ordinary Node run passed 73 checks and skipped the three gated phone tests. The existing Chromium phone conversation flow passed. The final fast Rust run passed 3,489 tests. Ten existing MCP, raise-hand and told-hand transport tests also passed on the hooks road. The folded suites include the authenticated phone channel and Chromium touch fixture. On the pre-build branch the new command and phone control are absent.

**Unproven until built.** No product caller reaches the new stubs. Neither provider ran live for this ticket. Run PH1/PH2 and `hand-keep,hand-withdraw` at the board's actual Claude and Codex tiers after implementation. The grader inspects native tool evidence and persisted state; it cannot infer an agent's private reasoning. Actual downgrade execution with a second installed binary, physical phone interaction, operating-system banner/sound delivery and live terminal use were outside this pre-build run. The narrow and wide frames are proposals for the person to confirm. The next four phases remain open.

**Earlier work.** Consulted the parked Rust writer and parked conversation frames for form. No route, answer, promise of delivery, or inert reducer from `mesimon-core/src/hand.rs` is needed for this contract. The new product surface contains data types and three stubbed functions. Storage, transport, rendering and existing policy bodies are the builder's work.
