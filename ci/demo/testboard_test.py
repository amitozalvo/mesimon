#!/usr/bin/env python3
"""Tests for the test boards (T-1463): the scenario's reading, the ticket
file's hands, and the scripted agent's choice of hook commands. No board is
laid here; `ci/demo/testboard <scenario> --check` is the end-to-end run.

    python3 -B ci/demo/testboard_test.py
"""

import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import scripted_agent  # noqa: E402
import testboard  # noqa: E402


def scenario(**over):
    sc = {
        "start_here": ["one", "two"],
        "ticket": [{"name": "A", "title": "a", "crown": True,
                    "steps": [{"call": "raise_hand", "args": {"reason": "x"}, "mark": "up"},
                              {"wait": 1}, {"turn": "end"}]},
                   {"name": "B", "title": "b"}],
        "check": [{"until": "A:up"}, {"type": "hi", "into": "A"}, {"settle": 1},
                  {"expect": "one", "ticket": "A", "hands": 1}],
    }
    sc.update(over)
    return sc


class Scenario(unittest.TestCase):
    def test_every_shipped_scenario_reads(self):
        names = [n for n in os.listdir(testboard.SCENARIOS) if n.endswith(".toml")]
        self.assertIn("hands-that-stay.toml", names)
        for n in names:
            sc = testboard.load_scenario(os.path.join(testboard.SCENARIOS, n))
            self.assertLessEqual(len(sc["start_here"]), testboard.MAX_START_STEPS, n)

    def test_hands_that_stay_asserts_the_phase_1_behaviour(self):
        sc = testboard.load_scenario(testboard.scenario_path("hands-that-stay"))
        a = next(t for t in sc["ticket"] if t["name"] == "A")
        self.assertTrue(a.get("crown"))
        raises = [s["args"]["reason"] for s in a["steps"] if s.get("call") == "raise_hand"]
        self.assertEqual(len(raises), 4)
        self.assertEqual(raises[3], raises[0], "the fourth raise repeats the first")
        self.assertEqual([s["wait"] for s in a["steps"] if "wait" in s], [20, 20])
        expects = {c["expect"]: c for c in sc["check"] if "expect" in c}
        self.assertEqual(sorted(expects["the repeated raise added nothing"]["reasons"]),
                         sorted(set(raises)))
        self.assertEqual(expects["three hands open after the prompt"]["hands"], 3)
        typed = [c for c in sc["check"] if "type" in c]
        self.assertEqual(typed, [{"type": "what is the weather", "into": "A"}])
        b = next(t for t in sc["ticket"] if t["name"] == "B")
        self.assertFalse(b.get("crown"))

    def test_hands_that_stay_start_here_explains_how_to_quit(self):
        sc = testboard.load_scenario(testboard.scenario_path("hands-that-stay"))
        steps = testboard.start_here_text(sc).lower()
        self.assertIn("quit", steps)
        self.assertRegex(steps, r"\b(esc(?:ape)?|q)\b")

    def test_a_good_scenario_passes(self):
        testboard.validate(scenario())

    def test_the_mistakes_are_named(self):
        bad = {
            "six steps": scenario(start_here=list("abcdef")),
            "no steps": scenario(start_here=[]),
            "no tickets": scenario(ticket=[]),
            "two crowns": scenario(ticket=[{"name": "A", "title": "a", "crown": True},
                                           {"name": "B", "title": "b", "crown": True}]),
            "a step of two kinds": scenario(ticket=[{"name": "A", "title": "a",
                                                     "steps": [{"call": "x", "wait": 1}]}]),
            "a turn that starts": scenario(ticket=[{"name": "A", "title": "a",
                                                    "steps": [{"turn": "start"}]}]),
            "an unknown ticket": scenario(check=[{"until": "C:up"}]),
            "an expect with nothing": scenario(check=[{"expect": "x", "ticket": "A"}]),
            "typing into nobody": scenario(check=[{"type": "hi"}]),
        }
        for what, sc in bad.items():
            with self.assertRaises(testboard.ScenarioError, msg=what):
                testboard.validate(sc)

    def test_start_here_is_numbered(self):
        self.assertEqual(testboard.start_here_text(scenario()), "1. one\n2. two\n")


class Hands(unittest.TestCase):
    def test_mains_one_table(self):
        f = {"schema_version": 7, "title": "a",
             "raised": {"at": "@1", "by": "agent:x", "reason": "Which one?"}}
        self.assertEqual(testboard.open_hands(f), ["Which one?"])

    def test_no_hand(self):
        self.assertEqual(testboard.open_hands({"title": "a"}), [])

    def test_a_list_of_hands_anywhere_and_closed_ones_left_out(self):
        f = {"ticket": {"hands": {"raised": [{"reason": "one"}, {"reason": "two"}],
                                  "hand_done": [{"raised": {"reason": "gone"}, "reason": "gone"}],
                                  "closed_keys": [{"key": "k", "id": "i"}]}}}
        self.assertEqual(testboard.open_hands(f), ["one", "two"])

    def test_judge(self):
        self.assertEqual(testboard.judge({"hands": 2}, ["a", "b"])[0], True)
        self.assertEqual(testboard.judge({"hands": 3}, ["a"]), (False, "1 open: a"))
        self.assertTrue(testboard.judge({"reasons": ["b", "a"]}, ["a", "b"])[0])
        self.assertFalse(testboard.judge({"reasons": ["a", "a"]}, ["a"])[0])


class Hooks(unittest.TestCase):
    SETTINGS = {"hooks": {
        "SessionStart": [
            {"matcher": "startup", "hooks": [{"type": "command", "command": "/m",
                                              "args": ["hook", "--event", "SessionStart"]}]},
            {"matcher": "resume", "hooks": [{"type": "command", "command": "/m",
                                             "args": ["hook", "--event", "resume"]}]}],
        "PreToolUse": [
            {"matcher": "Edit|Write", "hooks": [{"type": "command", "command": "/m",
                                                 "args": ["gate", "--session", "s"]}]},
            {"matcher": "*", "hooks": [{"type": "command", "command": "/m",
                                        "args": ["hook", "--event", "PreToolUse"]}]}],
        "Stop": [{"hooks": [{"type": "command", "command": "/m",
                             "args": ["hook", "--event", "Stop"]}]}],
    }}

    def test_a_matcher_is_the_subject_its_event_names(self):
        cmds = scripted_agent.hook_commands(self.SETTINGS, "SessionStart", "startup")
        self.assertEqual(cmds, [["/m", "hook", "--event", "SessionStart"]])

    def test_the_gate_is_left_out_and_star_matches_a_board_tool(self):
        cmds = scripted_agent.hook_commands(self.SETTINGS, "PreToolUse",
                                            "mcp__mesimon__raise_hand")
        self.assertEqual(cmds, [["/m", "hook", "--event", "PreToolUse"]])
        self.assertEqual(scripted_agent.hook_commands(self.SETTINGS, "PreToolUse", "Write"),
                         [["/m", "hook", "--event", "PreToolUse"]])

    def test_no_matcher_is_every_subject(self):
        self.assertEqual(scripted_agent.hook_commands(self.SETTINGS, "Stop"),
                         [["/m", "hook", "--event", "Stop"]])
        self.assertEqual(scripted_agent.hook_commands(None, "Stop"), [])

    def test_a_bad_pattern_is_read_literally(self):
        self.assertTrue(scripted_agent.matches("[", "["))
        self.assertFalse(scripted_agent.matches("[", "x"))

    def test_flags_inline_or_from_a_file(self):
        argv = ["--mcp-config", '{"mcpServers": {}}', "--settings"]
        self.assertEqual(scripted_agent.load_json_arg(scripted_agent.flag(argv, "--mcp-config")),
                         {"mcpServers": {}})
        self.assertIsNone(scripted_agent.flag(argv, "--settings"))


if __name__ == "__main__":
    unittest.main()
