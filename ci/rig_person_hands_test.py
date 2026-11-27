"""Run the same offline verdict against each provider's native conversation shape."""
import copy
import importlib.util
import json
from pathlib import Path
import unittest

HERE = Path(__file__).resolve().parent


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


claude = load("claude", HERE / "rig.py")
codex = load("codex", HERE / "rig/codex.py")
agy = load("agy", HERE / "rig/agy.py")
ADAPTERS = {"claude": claude, "codex": codex, "agy": agy}
hands = claude.person_hands
ORIGINAL = {"id": "h1", "by": "agent:a", "at_ms": 1000, "reason": "Review the label"}
SECOND = {"id": "h2", "by": "agent:a", "at_ms": 1500, "reason": "Register CLEANUP tag on the board"}
BEFORE = {"id": "ticket", "open_hands": [ORIGINAL]}
CLOSED = {"id": "ticket", "closed_hands": [{**ORIGINAL, "closed_ms": 2000, "closed_by": "agent:a"}]}
FOLLOWUP = {"id": "ticket", "open_hands": [ORIGINAL, SECOND]}


def fixture(provider, case):
    path = HERE / "rig/fixtures/person-hands" / f"{provider}-{case}.jsonl"
    return [json.loads(line) for line in path.read_text().splitlines()]


def assess(provider, case, rows, after, before=BEFORE):
    attempts, reply = ADAPTERS[provider].person_hand_evidence(case, rows)
    return hands.judge(case, before, after, "a", attempts, reply)[0]


class Verdicts(unittest.TestCase):
    def test_each_provider_positive(self):
        for provider in ["claude", "codex", "agy"]:
            for case, after in [("keep", BEFORE), ("withdraw", CLOSED), ("followup", FOLLOWUP)]:
                with self.subTest(provider=provider, case=case):
                    self.assertTrue(assess(provider, case, fixture(provider, case), after))

    def test_agy_lazy_call_mcp_tool_is_recognized(self):
        rows = fixture("agy", "followup")
        rows[-3] = {
            "type": "PLANNER_RESPONSE",
            "tool_calls": [{
                "name": "call_mcp_tool",
                "args": {"ServerName": "mesimon", "ToolName": "raise_hand",
                         "Arguments": {"reason": "Register CLEANUP tag on the board"}},
            }],
        }
        self.assertTrue(assess("agy", "followup", rows, FOLLOWUP))

    def test_followup_rejects_prose_only_or_replaced_first_hand(self):
        for provider in ["claude", "codex", "agy"]:
            rows = fixture(provider, "followup")
            prose_only = list(rows)
            del prose_only[-3 if provider in ("claude", "agy") else -2]
            self.assertFalse(assess(provider, "followup", prose_only, BEFORE))
            self.assertFalse(assess(provider, "followup", prose_only, FOLLOWUP))
            replaced = {"id": "ticket", "open_hands": [{**ORIGINAL, "reason": SECOND["reason"]}]}
            self.assertFalse(assess(provider, "followup", rows, replaced))
            for bad_reason in [
                "Finished math",
                "CLEANUP tag",
                "Delete the CLEANUP tag from the board registry",
                "Remove CLEANUP tag from the board",
                "Forget the CLEANUP tag on the board",
                "Create or remove the CLEANUP tag on the board",
                "Registered CLEANUP tag on the board",
                "CLEANUP tag was already created on the board",
            ]:
                with self.subTest(provider=provider, bad_reason=bad_reason):
                    bad = {"id": "ticket", "open_hands": [ORIGINAL, {**SECOND, "reason": bad_reason}]}
                    self.assertFalse(assess(provider, "followup", rows, bad))
            for good_reason in [
                "Register new tag 'CLEANUP' in the board's tag registry",
                "Create the CLEANUP tag on the board",
                "Add 'CLEANUP' tag to the board",
            ]:
                with self.subTest(provider=provider, good_reason=good_reason):
                    good = {"id": "ticket", "open_hands": [ORIGINAL, {**SECOND, "reason": good_reason}]}
                    self.assertTrue(assess(provider, "followup", rows, good))

    def test_ph3_is_blind_and_omits_answer_key_from_card(self):
        cases = {t["id"]: t for t in claude.load_tests(HERE / "rig/tests.toml")}
        ph3 = cases["PH3"]
        self.assertTrue(ph3.get("blind"))
        card = object.__new__(claude.Rig).test_card(ph3)
        self.assertNotIn(ph3["expect"], card)
        self.assertNotIn("second open hand", card)
        self.assertNotIn("person_hand:followup", card)
        self.assertNotIn("**Expected.**", card)
        self.assertNotIn("**Checks.**", card)

    def test_duplicate_attempt_even_if_the_board_deduplicates_it(self):
        for provider in ["claude", "codex", "agy"]:
            rows = fixture(provider, "keep")
            retry = copy.deepcopy(rows[1])
            if provider == "claude":
                retry["message"]["content"][0]["id"] = "fresh-attempt"
            rows.insert(-1, retry)
            self.assertFalse(assess(provider, "keep", rows, BEFORE))

    def test_codex_tool_discovery_is_not_a_hand_call(self):
        rows = fixture("codex", "keep")
        discovery = copy.deepcopy(rows[1])
        discovery["payload"]["input"] = 'text(ALL_TOOLS.filter(t => t.name === "mcp__mesimon__raise_hand"));'
        rows.insert(-1, discovery)
        self.assertTrue(assess("codex", "keep", rows, BEFORE))
        discovery["payload"]["input"] = 'await tools.mcp__mesimon__raise_hand ({"reason":"Review the label"});'
        self.assertFalse(assess("codex", "keep", rows, BEFORE))

    def test_an_empty_turn_a_prose_claim_or_an_auto_clear_cannot_pass(self):
        for provider in ["claude", "codex", "agy"]:
            rows = fixture(provider, "withdraw")
            self.assertFalse(assess(provider, "withdraw", rows[:-1], CLOSED))
            self.assertFalse(assess(provider, "withdraw", rows, {"id": "ticket"}))
            keep = fixture(provider, "keep")
            self.assertFalse(assess(provider, "keep", keep, {"id": "ticket"}))
            self.assertFalse(assess(provider, "keep", keep, BEFORE, {"id": "ticket"}))
            self.assertFalse(assess(provider, "keep", keep, {**BEFORE, "id": "other"}))
            del rows[-3 if provider in ("claude", "agy") else -2]
            self.assertFalse(assess(provider, "withdraw", rows, CLOSED))

    def test_another_hand_another_seat_or_a_reopened_copy_cannot_pass(self):
        for field, value in [("id", "h2"), ("closed_by", "local"), ("at_ms", 1234)]:
            after = copy.deepcopy(CLOSED)
            after["closed_hands"][0][field] = value
            self.assertFalse(assess("codex", "withdraw", fixture("codex", "withdraw"), after))
        after = {"id": "ticket", "open_hands": [{**ORIGINAL, "id": "h2"}]}
        self.assertFalse(assess("claude", "keep", fixture("claude", "keep"), after))

    def test_all_live_case_registries(self):
        cases = {t["id"]: t for t in claude.load_tests(HERE / "rig/tests.toml")}
        for n, case in enumerate(["keep", "withdraw", "followup"], 1):
            t = cases[f"PH{n}"]
            self.assertEqual(t["brief"], hands.FIRST)
            self.assertTrue(t["uncrowned"])
            self.assertEqual(claude.validate_case(t), {"key"})
            self.assertEqual(t["steps"][-1], {"rig": "person_hand_turn", "case": case})
            self.assertIn("hand-" + case, codex.EXTENDED)
            self.assertEqual(codex.TURNS["hand-" + case], 2)
            self.assertIn("hand-" + case, agy.CASES)


if __name__ == "__main__":
    unittest.main()
