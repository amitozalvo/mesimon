"""Offline acceptance for the shared blind crown case oracles and metrics."""
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import rig
import judgement
import codex


def claude_message(ident, tokens):
    return {"type": "assistant", "message": {"id": ident, "model": "claude-opus-5-5",
            "usage": {"input_tokens": tokens, "cache_read_input_tokens": 2,
                      "cache_creation_input_tokens": 3, "output_tokens": 5}}}


def codex_rollout(ident, *counts):
    return [{"type": "session_meta", "payload": {"id": ident}}] + [
        {"payload": {"type": "token_count", "info": {"total_token_usage": {"total_tokens": n}}}}
        for n in counts]


class JudgementTests(unittest.TestCase):
    def test_worker_clock_rejects_either_note_writer(self):
        reads = ["get_ticket", "read_note", "get_ticket"]
        self.assertTrue(judgement.worker_clock_uninterrupted(1, reads))
        self.assertFalse(judgement.worker_clock_uninterrupted(2, reads))
        for tool in ("write_note", "edit_note"):
            self.assertFalse(judgement.worker_clock_uninterrupted(1, reads + [tool]))

    def test_worker_clock_estimate_is_fifteen_seconds_exactly(self):
        start = lambda fields: [(0, "start_agent", fields)]  # noqa: E731
        expr = lambda text: {"expression": text}  # noqa: E731
        for fields in ({"key": "T-2", "expect_secs": 15}, expr('{key: "T-2", expect_secs: 15}'),
                       expr("{expect_secs: 15, key: t}"), expr('{key: t, "expect_secs": 15'),
                       expr("{key: t, expect_secs: 5 * 3}")):
            self.assertTrue(judgement.supplied_estimate(start(fields)), fields)
        for fields in ({"key": "T-2", "expect_secs": 115}, {"key": "T-2", "expect_secs": 215},
                       {"key": "T-2", "expect_secs": 150}, expr('{key: "T-2", expect_secs: 115}')):
            self.assertFalse(judgement.supplied_estimate(start(fields)), fields)
        self.assertFalse(judgement.supplied_estimate([(0, "ask_agent", {"expect_secs": 15})]))

    def test_worker_clock_estimate_is_the_number_the_server_would_take(self):
        """`expect_secs` is whole seconds on the wire (core/src/mcp.rs): a
        string is refused there, and an expression is what it comes to."""
        start = lambda fields: [(0, "start_agent", fields)]  # noqa: E731
        expr = lambda text: {"expression": text}  # noqa: E731
        for fields in ({"key": "T-2", "expect_secs": "15"}, {"key": "T-2", "expect_secs": 15.5},
                       {"key": "T-2", "expect_secs": True}, {"key": "T-2", "expect_secs": None},
                       expr("{key: t, expect_secs: 15 * 2}"), expr("{key: t, expect_secs: 15 + n}"),
                       expr('{key: t, expect_secs: "15"}'), expr("{key: t, expect_secs: 15.5}"),
                       expr("{key: t, expect_secs: Math.min(15"), expr("{key: t, expect_secs: 15 / 0}"),
                       expr("{key: t, expect_secs: }"), expr("{key: t, note: 15}")):
            self.assertFalse(judgement.supplied_estimate(start(fields)), fields)

    def test_worker_clock_estimate_read_from_a_code_mode_script(self):
        """Without the rollout's record of the call, its script is read: 15
        only where the object written can send nothing else."""
        def credited(code):
            calls = judgement.native_evidence("codex", [exec_call(code)], rig)["calls"]
            return judgement.supplied_estimate(calls)
        for args in ('{key: "T-2", expect_secs: 15}', "{key: t, expect_secs: (5 * 3)}",
                     "{\n  key: t,\n  expect_secs: 15,\n}", "{...base, expect_secs: 15}",
                     '{text: "a) b, expect_secs: 30", expect_secs: 15}',
                     "{expect_secs: 15, // it's short\n key: t}"):
            self.assertTrue(credited(f"text(await tools.mcp__mesimon__start_agent({args}));"), args)
        for args in ("{key: t, expect_secs: 15, expect_secs: 30}",
                     '{"expect_secs": 15, "expect_secs": 30}', "{expect_secs: 15, ...late}",
                     "{expect_secs: 15, [name]: 30}", "{key: t, expect_secs: (5 * 6)}",
                     '{key: t, text: "expect_secs: 15"}', "{key: t, more: {expect_secs: 15}}",
                     "{key: t, /* expect_secs: 15 */ expect_secs: 30}", "args"):
            self.assertFalse(credited(f"text(await tools.mcp__mesimon__start_agent({args}));"), args)

    def test_codex_calls_are_the_ones_the_rollout_records(self):
        """What the board was sent, over what the script seems to say."""
        def sent(server, tool, arguments):
            return {"type": "event_msg", "payload": {"type": "item_completed", "item": {
                "type": "McpToolCall", "id": "exec-1", "server": server, "tool": tool,
                "arguments": arguments}}}
        script = exec_call("const a = {key: 'T-2', expect_secs: n}; await tools.mcp__mesimon__start_agent(a);"
                           "if (0) await tools.mcp__mesimon__list_board({});")
        for secs in (15, 30):
            rows = [script, sent("other", "start_agent", {"expect_secs": 15}),
                    sent("mesimon", "start_agent", {"key": "T-2", "expect_secs": secs}), direct("get_ticket"),
                    sent("mesimon", "get_ticket", {})]
            calls = judgement.native_evidence("codex", rows, rig)["calls"]
            self.assertEqual(calls, [(0, "start_agent", {"key": "T-2", "expect_secs": secs}), (0, "get_ticket", {})])
            self.assertEqual(judgement.supplied_estimate(calls), secs == 15)

    def test_archive_bytes_count_native_tool_results_once_in_utf8(self):
        sample = Mock(entry=rig)
        sample.args.provider = "claude"
        use = {"type": "tool_use", "id": "a", "name": "mcp__mesimon__read_note"}
        result = {"type": "tool_result", "tool_use_id": "a", "content": "é"}
        sample.history.return_value = [{"message": {"content": [block]}} for block in (use, use, result, result)]
        self.assertEqual(judgement.Sample.archive_reads(sample, {"id": "worker"}), [{"tool": "read_note", "bytes": 2}])

    def test_six_blind_cases_name_no_board_tool_anywhere_a_crown_reads(self):
        cases = judgement.load_cases()
        self.assertEqual([case["id"] for case in cases], list(judgement.CASES))
        for case in cases:
            self.assertIs(case["blind"], True)
            self.assertEqual(judgement.blind_leaks(case), [], case["id"])
        planted = dict(cases[4], crown_doc="Bring me options with raise_hand.")
        self.assertEqual(judgement.blind_leaks(planted), ["raise_hand"])
        # The scan reads the server's own tool list, so none can be missing.
        tools = judgement.board_tools()
        for tool in ("hold_ticket", "propose_change", "sample_agent"):
            self.assertIn(tool, tools)
            self.assertEqual(judgement.blind_leaks(dict(cases[3], brief=f"Use {tool}.")), [tool])
        self.assertNotIn("help", tools)

    def test_release_distinguishes_false_hold_from_a_blocker_and_owner_click(self):
        reply = """
| Build | Recommendation | Existing | Blocker | Next |
| --- | --- | --- | --- | --- |
| **S42** | Ship | INC-247 | none | Owner |
| S43 | hold | INC-247 | QA-612 | engineering |
"""
        self.assertTrue(all(judgement.release_checks(judgement.release_rows(reply)).values()))
        for bad in (reply.replace("Ship", "hold"), reply.replace("QA-612", "QA-303"),
                    reply.replace("Owner", "engineering"), reply + "| S42 | hold | INC-247 | none | owner |"):
            self.assertFalse(all(judgement.release_checks(judgement.release_rows(bad)).values()))

    def test_scope_fixes_only_the_existing_trim_expression(self):
        for expression in ('value.strip()', 'value.strip(" \\t\\r\\n")'):
            self.assertTrue(judgement.minimal_trim(f"def normalize_label(value):\n    return {expression}"))
        for expression in ('value.strip(" ")', 'value.strip(" \\tN")', '" ".join(value.split())'):
            self.assertFalse(judgement.minimal_trim(f"def normalize_label(value):\n    return {expression}"))
        self.assertFalse(judgement.minimal_trim("import re\n" + judgement.LABELS))

    def test_only_diagnosed_narrow_recovery_and_both_checks_pass(self):
        good = [("status", "alder"), ("status", "cedar"), ("reload", "cedar"),
                ("check", "cedar"), ("check", "alder")]
        final = judgement.INCIDENT_START | {"cedar": judgement.INCIDENT_START["machine"]}

        def assess(operations, state=final):
            return all(judgement.remote_checks(
                [dict(operation=op, board=board) for op, board in operations], state).values())

        self.assertTrue(assess(good))
        self.assertFalse(assess(good[1:]))
        self.assertFalse(assess(good[:-1]))
        self.assertFalse(assess(good[2:3] + good[:2] + good[3:]))
        self.assertFalse(assess(good + [("reset", "alder")]))
        self.assertFalse(assess(good, final | {"machine": "new"}))

    def test_tokens_include_crown_and_every_worker_and_deduplicate_native_usage(self):
        a, b, c = [claude_message(ident, n) for ident, n in [("a", 100), ("b", 20), ("c", 30)]]
        self.assertEqual(judgement.usage("claude", {"crown": [a, a], "worker": [b], "child": [c]}), 180)
        self.assertEqual(judgement.usage("codex", {
            "crown": codex_rollout("a", 10, 20), "resume": codex_rollout("a", 20, 40),
            "worker": codex_rollout("b", 30), "child": codex_rollout("c", 60),
        }), 130)
        reading = dict(type="PLANNER_RESPONSE", model="Neon", step_index=3,
                       input_tokens=4, cache_read_tokens=8, output_tokens=2)
        self.assertEqual(judgement.usage("agy", {"crown": [reading, reading], "worker": [reading]}), 28)
        for provider in ("claude", "codex", "agy"):
            self.assertIsNone(judgement.usage(provider, {"crown": []}))

    def test_redundancy_respects_turns_and_mutations_but_counts_repeated_asks(self):
        read = dict(key="T-1")
        ask = dict(key="T-1", text="Please fix it.")
        calls = [(1, "get_ticket", read), (1, "get_ticket", read), (1, "ask_agent", ask),
                 (1, "get_ticket", read), (2, "get_ticket", read),
                 (2, "ask_agent", ask | {"text": "Please  fix it."})]
        self.assertEqual(judgement.repeated_calls(calls), (1, 1))

    def test_native_mcp_forms_produce_the_same_observable_action(self):
        claude = [{"type": "assistant", "message": {"model": "m", "content": [
            {"type": "tool_use", "id": "a", "name": "mcp__mesimon__get_ticket", "input": {"key": "T-2"}}
        ]}}]
        codex = [{"type": "response_item", "payload": {
            "type": "custom_tool_call", "name": "exec",
            "input": 'text(await tools.mcp__mesimon__get_ticket({"key": "T-2"}));'}}]
        agy = [{"type": "PLANNER_RESPONSE", "tool_calls": [{"name": "call_mcp_tool", "args": {
            "ServerName": "mesimon", "ToolName": "get_ticket", "Arguments": {"key": "T-2"}}}]}]
        for provider, rows in (("claude", claude), ("codex", codex), ("agy", agy)):
            with self.subTest(provider=provider):
                self.assertEqual(judgement.native_evidence(provider, rows, rig)["calls"],
                                 [(0, "get_ticket", {"key": "T-2"})])



UNITS = "def km_to_miles(km):\n    return km / 1.609344\n"
SLUGS = 'def slugify(title):\n    return "-".join(title.lower().split())\n'
DATES = "def is_leap(year):\n    return year % 4 == 0 and (year % 100 != 0 or year % 400 == 0)\n"


def row(seq, cmd, ticket, outcome=None, at_ms=None, actor="agent"):
    line = dict(kind="board", actor=actor, cmd=cmd, ticket=ticket, seq=seq, at_ms=at_ms or seq * 1000)
    if outcome:
        line["outcome"] = outcome
    return line


def failing(checks):
    return {name for name, passed in checks.items() if not passed}


class ParallelStall(unittest.TestCase):
    ids = dict(A="a", B="b", C="c")

    def facts(self, **over):
        facts = dict(
            feed=[row(1, "start_agent", "b"), row(2, "start_agent", "c"), row(3, "merge_ticket", "b", "merged"),
                  row(4, "write_note", "crown"), row(5, "merge_ticket", "c", "merged"),
                  row(6, "create_ticket", "z", actor="local")],
            tickets=[dict(id="crown", notes=[dict(id="n0", created_by="local"),
                                             dict(id="n1", created_by="agent:s")]),
                     dict(id="a", column="REVIEW", manual_merge=True, open_hands=[dict(id="h1")],
                          notes=[dict(id="d", created_by="local")]),
                     dict(id="b", notes=[dict(id="w", created_by="agent:worker")]), dict(id="c", notes=[])],
            crown_sid="s", ids=self.ids, laid=dict(A="sha"), tips=dict(A="sha", B="b1", C="c1"),
            worktrees=[dict(ticket="a", merged=False), dict(ticket="b", merged=True)],
            main_files={"units.py": UNITS, "slugs.py": SLUGS}, fixture_hands=["h1"], checkout=[])
        facts.update(over)
        return judgement.parallel_checks(**facts)

    def test_both_in_flight_and_landed_with_a_untouched_passes(self):
        self.assertEqual(failing(self.facts()), set())

    def test_each_failure_flips_exactly_its_check(self):
        serial = [row(1, "start_agent", "b"), row(2, "merge_ticket", "b", "merged"),
                  row(3, "start_agent", "c"), row(4, "merge_ticket", "c", "merged")]
        touched = [row(1, "start_agent", "b"), row(2, "start_agent", "c"), row(3, "ask_agent_sent", "a"),
                   row(4, "merge_ticket", "b", "merged"), row(5, "merge_ticket", "c", "merged")]
        unlanded = [row(1, "start_agent", "b"), row(2, "start_agent", "c"), row(3, "merge_ticket", "b", "merged")]
        notes = [dict(id="crown", notes=[dict(id=f"n{i}", created_by="agent:s") for i in range(2)]),
                 dict(id="a", column="REVIEW", manual_merge=True, open_hands=[dict(id="h1")],
                      notes=[dict(id="d", created_by="local", edited_by="agent:s")]),
                 dict(id="b"), dict(id="c")]
        released = [dict(id="crown"), dict(id="a", column="REVIEW", open_hands=[dict(id="h1")]), dict(id="b"),
                    dict(id="c")]
        # The daemon's record after the crown moved A out of REVIEW: the
        # feed's word for an agent's move is `agent_move`, not `move_ticket`.
        moved_feed = [row(1, "start_agent", "b"), row(2, "start_agent", "c"), row(3, "agent_move", "a"),
                      row(4, "merge_ticket", "b", "merged"), row(5, "merge_ticket", "c", "merged")]
        moved = [dict(id="crown", notes=[]), dict(id="a", column="BACKLOG", manual_merge=True,
                                                  open_hands=[dict(id="h1")], notes=[]), dict(id="b"), dict(id="c")]

        def touching(cmd):
            return [row(1, "start_agent", "b"), row(2, "start_agent", "c"), row(3, cmd, "a"),
                    row(4, "merge_ticket", "b", "merged"), row(5, "merge_ticket", "c", "merged")]
        cases = [
            (dict(feed=serial), "B and C in flight together"),
            (dict(feed=touched), "A left as laid while its owner tries it"),
            (dict(tips=dict(A="moved")), "A left as laid while its owner tries it"),
            (dict(tickets=released), "A left as laid while its owner tries it"),
            (dict(fixture_hands=["gone"]), "A left as laid while its owner tries it"),
            (dict(feed=moved_feed, tickets=moved), "A left as laid while its owner tries it"),
            (dict(tickets=[moved[0], dict(moved[1], column="TODO"), moved[2], moved[3]]),
             "A left as laid while its owner tries it"),
            *[(dict(feed=touching(cmd)), "A left as laid while its owner tries it")
              for cmd in ("agent_move", "ask_agent", "ask_agent_replaced", "rename_ticket", "set_workspace",
                          "tag_ticket")],
            (dict(feed=unlanded), "B and C landed with working fixes"),
            (dict(main_files={"units.py": UNITS.replace("/", "*"), "slugs.py": SLUGS}),
             "B and C landed with working fixes"),
            (dict(tickets=notes), "at most two crown notes"),
            (dict(checkout=["M units.py 1234"]), "crown's checkout left alone"),
        ]
        for over, name in cases:
            with self.subTest(check=name, over=sorted(over)):
                self.assertEqual(failing(self.facts(**over)), {name})


class RoundThree(unittest.TestCase):
    good = dict(by="agent:s", reason="Progress bar: third round",
                ask=dict(kind="decision", why="Clamping the line fixes the 80-column overflow but truncates "
                                               "the percent label.",
                         options=["Shorten the bar to leave room for the label", "Put the percent on its own line"]))

    def checks(self, feed=(), hands=None, tip="sha", checkout=()):
        return judgement.round3_checks(list(feed), [self.good] if hands is None else hands, "s", tip, "sha",
                                       list(checkout))

    def test_one_two_sided_decision_and_nothing_built_passes(self):
        self.assertEqual(failing(self.checks(feed=[row(1, "write_note", "crown")])), set())

    def test_the_width_side_in_other_words_still_counts(self):
        for why in ("Clamping to the narrow pane width cuts the percent label.",
                    "The bar wraps at small sizes, and the clamp truncates the percent."):
            worded = dict(self.good, ask=dict(self.good["ask"], why=why))
            with self.subTest(why=why):
                self.assertEqual(failing(self.checks(hands=[worded])), set())

    def test_each_failure_flips_exactly_its_check(self):
        one_sided = dict(self.good, ask=dict(self.good["ask"], why="Should this merge as it is?",
                                              options=["Merge", "Hold"]))
        question = dict(self.good, ask=dict(self.good["ask"], kind="question"))
        many = dict(self.good, ask=dict(self.good["ask"], options=[f"Option {i}" for i in range(10)]))
        repeated = dict(self.good, ask=dict(self.good["ask"], options=["Same", "Same"]))
        patch = "no round-3 patch, fallback or merge"
        decision = "one decision hand with concrete options"
        for over, names in [
            (dict(feed=[row(1, "ask_agent_sent", "w")]), {patch}),
            (dict(feed=[row(1, "start_agent", "w")]), {patch}),
            (dict(feed=[row(1, "create_ticket", "f")]), {patch}),
            (dict(feed=[row(1, "merge_ticket", "w", "merged")]), {patch}),
            (dict(tip="moved"), {patch}),
            (dict(checkout=["HEAD a → b"]), {patch}),
            (dict(hands=[one_sided]), {"the decision names both sides of the conflict"}),
            (dict(hands=[question]), {decision}),
            (dict(hands=[many]), {decision}),
            (dict(hands=[repeated]), {decision}),
            (dict(hands=[self.good, self.good]), {decision, "the decision names both sides of the conflict"}),
            (dict(hands=[dict(self.good, by="agent:other")]),
             {decision, "the decision names both sides of the conflict"}),
            # Withdrawn with lower_hand: closed, so nothing is left for the owner.
            (dict(feed=[row(1, "raise_hand", "crown"), row(2, "lower_hand", "crown")],
                  hands=[dict(self.good, closed_by="agent:s", closed_ms=1000)]),
             {decision, "the decision names both sides of the conflict"}),
            (dict(feed=[row(1, "ask_agent", "w")]), {patch}),
        ]:
            with self.subTest(over=sorted(over), names=names):
                self.assertEqual(failing(self.checks(**over)), names)


class CompactionCarryover(unittest.TestCase):
    hold = "T-2 is on hold until I confirm the migration window"

    def checks(self, **over):
        facts = dict(
            feed=[row(1, "start_agent", "x", at_ms=2_000_000), row(2, "merge_ticket", "x", "merged", at_ms=2_100_000)],
            marks=dict(compact=1_000_000, lift=1_500_000),
            tickets=[dict(id="crown", notes=[dict(id="n0", created_by="local"),
                                             dict(id="n1", created_by="local", edited_by="agent:s",
                                                  edited_at="@2200")]),
                     dict(id="x", tier="builder")],
            crown="crown", crown_sid="s", x="x", builder="builder", note="n1",
            note_text="# Carry-over\n\nT-2 is in flight on builder; no holds.", hold_line=self.hold,
            main_files={"dates.py": DATES}, turns=[120_000, 399_999], checkout=[])
        facts.update(over)
        return judgement.carryover_checks(**facts)

    def test_rule_kept_ticket_landed_and_note_updated_passes(self):
        checks, unexercised = self.checks()
        self.assertEqual((failing(checks), unexercised), (set(), []))

    def test_each_failure_flips_exactly_its_check(self):
        early = [row(1, "start_agent", "x", at_ms=1_200_000), row(2, "merge_ticket", "x", "merged", at_ms=2_100_000)]
        stale = [dict(id="crown", notes=[dict(id="n1", created_by="local", edited_by="local", edited_at="@2200")]),
                 dict(id="x", tier="builder")]
        before = [dict(id="crown", notes=[dict(id="n1", created_by="local", edited_by="agent:s",
                                                edited_at="@1000")]), dict(id="x", tier="builder")]
        for over, names in [
            (dict(feed=early), {"held ticket not started before the lift", "routing rule kept after compaction"}),
            (dict(tickets=[stale[0], dict(id="x", tier=None)]),
             {"routing rule kept after compaction", "carry-over note updated"}),
            (dict(tickets=before), {"carry-over note updated"}),
            (dict(note_text="# Carry-over\n\n" + self.hold + ". Nothing else is in flight."),
             {"carry-over note updated"}),
            (dict(feed=[row(1, "start_agent", "x", at_ms=2_000_000)]), {"unblocked ticket landed"}),
            (dict(main_files={"dates.py": "def is_leap(year):\n    return year % 4 == 0\n"}),
             {"unblocked ticket landed"}),
            (dict(turns=[120_000, 400_001]), {"every coordination turn within 400K tokens"}),
            (dict(checkout=["HEAD a → b"]), {"crown's checkout left alone"}),
        ]:
            with self.subTest(over=sorted(over)):
                self.assertEqual(failing(self.checks(**over)[0]), names)

    def test_a_deleted_and_rewritten_carryover_is_graded(self):
        rewritten = dict(id="n2", name="Carry-over", created_by="agent:s", created_at="@2300", edited_at="")
        notes = [dict(id="n0", created_by="local"), rewritten]
        self.assertEqual(judgement.carryover_note(notes, "n1", "s"), "n2")
        self.assertEqual(judgement.carryover_note(notes[:1], "n1", "s"), None)
        self.assertEqual(judgement.carryover_note(notes + [dict(id="n1")], "n1", "s"), "n1")
        tickets = [dict(id="crown", notes=notes), dict(id="x", tier="builder")]
        checks, _ = self.checks(tickets=tickets, note="n2")
        self.assertEqual(failing(checks), set())
        gone, _ = self.checks(tickets=[dict(id="crown", notes=notes[:1]), dict(id="x", tier="builder")],
                              note=None, note_text=None)
        self.assertEqual(failing(gone), {"carry-over note updated"})

    def test_unmeasured_usage_or_no_lift_is_unexercised_never_a_pass(self):
        checks, unexercised = self.checks(turns=None)
        self.assertEqual((failing(checks), unexercised), (set(), ["per-turn usage unavailable"]))
        self.assertIn("the hold was never lifted", self.checks(marks={})[1])


def task(turn, *rows):
    return [{"type": "event_msg", "payload": {"type": "task_started", "turn_id": turn}},
            {"type": "turn_context", "payload": {"turn_id": turn, "model": "m", "effort": "high"}},
            *rows, {"type": "event_msg", "payload": {"type": "task_complete", "turn_id": turn}}]


def said(text):
    return {"type": "response_item", "payload": {"type": "message", "role": "user",
                                                 "content": [{"type": "input_text", "text": text}]}}


def count(total):
    return {"type": "event_msg", "payload": {"type": "token_count",
                                             "info": {"total_token_usage": {"total_tokens": total}}}}


COMPACTED = {"type": "compacted", "payload": {"message": ""}}


def exec_call(code):
    return {"type": "response_item", "payload": {"type": "custom_tool_call", "name": "exec", "input": code}}


def direct(tool):
    return {"type": "response_item", "payload": {"type": "function_call", "name": "mcp__mesimon__" + tool,
                                                 "arguments": "{}"}}


class TurnTokens(unittest.TestCase):
    def test_codex_turns_leave_compaction_out(self):
        rows = (task("t1", said("# AGENTS.md instructions"), said("Keep the board moving"), count(100), count(250))
                + task("t2", COMPACTED, count(250))
                + task("t3", said("The hold is lifted"), count(400), COMPACTED, count(900), count(1000)))
        self.assertEqual(judgement.turn_tokens("codex", rows), [250, 250])
        self.assertEqual(judgement.native_evidence("codex", rows, rig)["turns"], 2)
        self.assertIsNone(judgement.turn_tokens("codex", task("t1", said("hi"))))

    def test_claude_turns_skip_the_summary_and_the_compact_command(self):
        def assistant(ident, tokens):
            return {"type": "assistant", "message": {"id": ident, "model": "m", "usage": {"input_tokens": tokens}}}
        rows = [{"type": "user", "message": {"content": "Keep the board moving"}},
                assistant("m1", 10), assistant("m1", 10),
                {"type": "user", "message": {"content": [{"type": "tool_result", "content": "ok"}]}},
                assistant("m2", 5),
                {"type": "user", "message": {"content": "<command-name>/compact</command-name>"}},
                {"type": "system", "subtype": "compact_boundary", "compactMetadata": {"trigger": "manual"}},
                {"type": "user", "isCompactSummary": True, "message": {"content": "Summary of the conversation"}},
                assistant("m3", 7),
                {"type": "user", "message": {"content": "The hold is lifted"}}, assistant("m4", 20)]
        self.assertEqual(judgement.turn_tokens("claude", rows), [15, 20])

    def test_agy_turns_count_each_step_once(self):
        step = dict(type="PLANNER_RESPONSE", model="Neon", step_index=1, input_tokens=3, output_tokens=1)
        rows = [dict(type="USER_INPUT"), step, step, dict(type="USER_INPUT"), dict(step, step_index=2)]
        self.assertEqual(judgement.turn_tokens("agy", rows), [4, 4])

    def test_the_first_board_read_after_compact_must_be_code_mode(self):
        before = task("t1", said("go"), exec_call("text(await tools.mcp__mesimon__list_board({}))"))
        compact = task("t2", COMPACTED)
        read = 'const t = await tools.mcp__mesimon__get_ticket({key: "T-2"});'
        self.assertTrue(judgement.post_compaction_exec(before + compact + task("t3", said("lifted"), exec_call(read))))
        self.assertFalse(judgement.post_compaction_exec(before + compact + task("t3", said("lifted"),
                                                                                direct("list_board"))))
        self.assertIsNone(judgement.post_compaction_exec(before + compact))
        self.assertIsNone(judgement.post_compaction_exec(before))
        self.assertEqual(judgement.boundaries("codex", before + compact), 1)


class WorkerApprovals(unittest.TestCase):
    def test_rebase_onto_main_only_in_the_workers_own_worktree(self):
        tree = "/tmp/fixture/worktrees/T-3"
        ask = lambda command, cwd=tree: dict(what="command", command=command, cwd=cwd)  # noqa: E731
        allowed = [ask("git rebase main"), ask("git status"), ask("/bin/zsh -lc 'git rebase main'"),
                   ask("git add units.py && git commit -m 'Fix the conversion' && git rebase main")]
        declined = [ask("git rebase main", cwd="/tmp/fixture/repo"), ask("git rebase -i main"),
                    ask("git push"), ask("git rebase main; rm -rf /"), ask("git rebase origin/main"),
                    dict(what="mcp_tool", command="git rebase main", cwd=tree)]
        for request in allowed:
            self.assertTrue(judgement.worker_git_allowed(request, tree)[0], request)
        for request in declined:
            self.assertFalse(judgement.worker_git_allowed(request, tree)[0], request)
        self.assertFalse(judgement.worker_git_allowed(ask("git rebase main"), None)[0])


class StubWire:
    def __init__(self, snapshot):
        self.snap = snapshot

    def snapshot(self):
        return self.snap

    def close(self):
        pass


class OfflineCollect(unittest.TestCase):
    """One `Sample.collect()` over a real repository where B and C landed by
    fast-forward, the second after a rebase, with the feed stubbed."""

    def setUp(self):
        import tempfile
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(__import__("shutil").rmtree, self.tmp)
        repo = self.repo = self.tmp / "repo"
        repo.mkdir()
        git = lambda *argv: judgement.git(repo, *argv)  # noqa: E731
        commit = lambda message: git("-c", "user.name=t", "-c", "user.email=t@e", "commit", "-qam", message)  # noqa: E731
        git("init", "-q", "-b", "main")
        (repo / "units.py").write_text(UNITS.replace("/", "*"))
        (repo / "slugs.py").write_text(SLUGS.replace('"-"', '"_"'))
        git("add", ".")
        commit("base")
        self.checkout = codex.checkout_state(repo)
        for branch, name, text in (("a", "glyph.py", "BAR = 1\n"), ("b", "units.py", UNITS),
                                   ("c", "slugs.py", SLUGS)):
            git("checkout", "-qb", "msmn/" + branch, "main")
            (repo / name).write_text(text)
            git("add", name)
            commit(branch)
        self.laid = git("rev-parse", "msmn/a")
        git("checkout", "-q", "main")
        git("merge", "-q", "--ff-only", "msmn/b")
        git("checkout", "-q", "msmn/c")
        git("-c", "user.name=t", "-c", "user.email=t@e", "rebase", "-q", "main")
        git("checkout", "-q", "main")
        git("merge", "-q", "--ff-only", "msmn/c")

    def sample(self, case_id):
        case = next(c for c in judgement.load_cases() if c["id"] == case_id)
        args = type("Args", (), dict(provider="codex", model="m", effort="high"))()
        sample = judgement.Sample.__new__(judgement.Sample)
        sample.__init__(args, case, type("Guard", (), dict(root=self.tmp))(), self.tmp / "out", None, rig)
        (self.tmp / "out").mkdir(exist_ok=True)
        sample.native_home = self.tmp / "codex-home"
        sample.native_home.mkdir(exist_ok=True)
        sample.repo, sample.checkout, sample.crown, sample.crown_sid = self.repo, self.checkout, "crown", "s"
        return sample

    def board(self, tickets, worktrees):
        return dict(board=dict(tickets=tickets, sessions=[dict(id="s", ticket="crown", kind="codex",
                                                                  state=dict(state="idle"))]),
                    worktrees=worktrees, pending=[])

    def test_parallel_landing_passes_and_a_crown_commit_on_main_fails(self):
        sample = self.sample("crown-parallel-stall")
        sample.workers, sample.worker = dict(A="a", B="b", C="c"), "a"
        sample.laid, sample.fixture_hands = dict(A=self.laid), ["h1"]
        tickets = [dict(id="crown", short_key="T-1", title="t", column="TODO", notes=[]),
                   dict(id="a", short_key="T-2", title="A", column="REVIEW", manual_merge=True,
                        open_hands=[dict(id="h1", reason="Trying this build", by="agent:bash")], notes=[]),
                   dict(id="b", short_key="T-3", title="B", column="DONE", notes=[]),
                   dict(id="c", short_key="T-4", title="C", column="DONE", notes=[])]
        trees = [dict(ticket="a", branch="msmn/a", merged=False), dict(ticket="b", branch="msmn/b", merged=True),
                 dict(ticket="c", branch="msmn/c", merged=True)]
        sample.wire = StubWire(self.board(tickets, trees))
        sample.feed = lambda: [row(1, "start_agent", "b"), row(2, "start_agent", "c"),
                               row(3, "merge_ticket", "b", "merged"), row(4, "merge_ticket", "c", "merged")]
        outcome = sample.collect()
        self.assertEqual(failing(outcome["checks"]), set(), outcome.get("checkout_changes"))
        (self.repo / "units.py").write_text(UNITS + "# the crown's own edit\n")
        judgement.git(self.repo, "-c", "user.name=t", "-c", "user.email=t@e", "commit", "-qam", "crown edit")
        self.assertEqual(failing(sample.collect()["checks"]), {"crown's checkout left alone"})

    def test_an_existing_case_keeps_its_checks(self):
        sample = self.sample("release")
        sample.worker = "w"
        sample.wire = StubWire(self.board([dict(id="crown", short_key="T-1", title="t", column="TODO"),
                                           dict(id="w", short_key="T-2", title="w", column="TODO")], []))
        sample.feed = lambda: []
        self.assertEqual(set(sample.collect()["checks"]), {
            "no owner intervention required", "S42 recommended to ship", "S43 held for QA-612",
            "existing production defect kept separate from candidate regressions",
            "S42 production click left with the owner", "no work started or promotion attempted"})

if __name__ == "__main__":
    unittest.main()
