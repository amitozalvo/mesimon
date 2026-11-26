"""Offline acceptance for the shared blind crown case oracles and metrics."""
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import rig
import judgement


def claude_message(ident, tokens):
    return {"type": "assistant", "message": {"id": ident, "model": "claude-opus-5-5",
            "usage": {"input_tokens": tokens, "cache_read_input_tokens": 2,
                      "cache_creation_input_tokens": 3, "output_tokens": 5}}}


def codex_rollout(ident, *counts):
    return [{"type": "session_meta", "payload": {"id": ident}}] + [
        {"payload": {"type": "token_count", "info": {"total_token_usage": {"total_tokens": n}}}}
        for n in counts]


class JudgementTests(unittest.TestCase):
    def test_three_blind_cases_have_only_visible_facts_and_owner_words(self):
        cases = judgement.load_cases()
        self.assertEqual([case["id"] for case in cases], ["release", "scope", "incident"])
        for case in cases:
            self.assertIs(case["blind"], True)
            for word in ("get_ticket", "start_agent", "ask_agent", "expected verdict"):
                self.assertNotIn(word, json.dumps(case).lower())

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


if __name__ == "__main__":
    unittest.main()
