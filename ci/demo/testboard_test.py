#!/usr/bin/env python3
"""Tests for the test boards (T-1463): the scenario's reading, the ticket
file's hands, and the scripted agent's choice of hook commands. No board is
laid here; `ci/demo/testboard <scenario> --check` is the end-to-end run.

    python3 -B ci/demo/testboard_test.py
"""

import json
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import scripted_agent  # noqa: E402
import testboard  # noqa: E402
import live  # noqa: E402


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

    def test_every_scenario_names_the_arrows_and_never_the_retired_semicolon(self):
        for name in ("hands-that-stay", "hands-that-stay-live"):
            steps = testboard.start_here_text(testboard.load_scenario(
                testboard.scenario_path(name)))
            self.assertNotRegex(steps, r"(^|\s);(\s|$)", name)
            self.assertIn("arrow", steps, name)
            self.assertIn("NEEDS YOU", steps, name)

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


class Live(unittest.TestCase):
    """The live board's reading (T-1479). Offline: no agy is called here;
    `ci/demo/testboard hands-that-stay-live --check` is the paid run."""

    def live(self, **over):
        sc = {"start_here": ["one"], "live": {"provider": "agy", "model": "m-medium"},
              "ticket": [{"name": "A", "title": "a", "description": "do a"},
                         {"name": "B", "title": "b", "description": "do b"}]}
        sc.update(over)
        return sc

    def test_the_shipped_live_scenario_runs_hydrogen_medium_with_two_tickets(self):
        sc = testboard.load_scenario(testboard.scenario_path("hands-that-stay-live"))
        self.assertEqual(sc["live"], {"provider": "agy", "model": "gemini-4-hydrogen-medium",
                                      "first_hand_minutes": 10})
        self.assertEqual([t["name"] for t in sc["ticket"]], ["A", "B"])
        for t in sc["ticket"]:
            self.assertNotIn("steps", t)
            self.assertNotIn("raise_hand", t["description"], "the brief names no tool")
        for rel in ("report.py", "tax.py", "sales.csv"):
            self.assertIn(rel, sc["files"])

    def test_a_live_scenario_scripts_nothing(self):
        testboard.validate(self.live())
        bad = {
            "a scripted step": self.live(ticket=[{"name": "A", "title": "a", "description": "d",
                                                  "steps": [{"wait": 1}]}]),
            "a crown": self.live(ticket=[{"name": "A", "title": "a", "description": "d",
                                          "crown": True}]),
            "no brief": self.live(ticket=[{"name": "A", "title": "a"}]),
            "a scripted check": self.live(check=[{"settle": 1}]),
            "another provider": self.live(live={"provider": "claude", "model": "m"}),
            "no model": self.live(live={"provider": "agy"}),
            "a file outside": self.live(files={"../x": "y"}),
        }
        for what, sc in bad.items():
            with self.assertRaises(testboard.ScenarioError, msg=what):
                testboard.validate(sc)

    def test_raise_calls_read_the_direct_tool_and_agys_lazy_call(self):
        rows = [
            {"type": "PLANNER_RESPONSE", "tool_calls": [
                {"name": "mcp_mesimon_get_ticket", "args": {}},
                {"name": "mcp_mesimon_raise_hand", "args": {"reason": "Which columns?"}}]},
            {"type": "PLANNER_RESPONSE", "tool_calls": json.dumps([
                {"name": "call_mcp_tool", "args": json.dumps(
                    {"server_name": "mesimon", "tool_name": "raise_hand",
                     "arguments": json.dumps({"reason": "Cents or decimals?"})})}])},
            {"type": "PLANNER_RESPONSE", "tool_calls": [
                {"name": "call_mcp_tool", "args": {"tool_name": "write_note",
                                                   "arguments": {"reason": "not a hand"}}}]},
            {"type": "PLANNER_RESPONSE", "tool_calls": [
                {"name": "call_mcp_tool", "args": {
                    "Arguments": {"reason": "Keep --xls?"}, "ServerName": "mesimon",
                    "ToolName": "raise_hand"}}]},
            {"type": "USER_INPUT", "content": "raise_hand reason: typed words"},
        ]
        self.assertEqual(live.raise_calls(rows),
                         ["Which columns?", "Cents or decimals?", "Keep --xls?"])

    def test_a_hand_is_genuine_by_its_receipt_and_its_call(self):
        call = {"type": "PLANNER_RESPONSE", "tool_calls": [
            {"name": "call_mcp_tool", "args": {"Arguments": {"reason": "Keep --xls?"},
                                               "ServerName": "mesimon",
                                               "ToolName": "raise_hand"}}]}
        receipt = {"type": "GENERIC", "content": "Created At: x\nCompleted At: y\n"
                   '{"age_secs":0,"id":"H1","open_count":1,"reason":"Keep --xls?",'
                   '"status":"opened","stays":"This hand stays until the person lowers it."}'}
        hands = [{"id": "H1", "reason": "Keep --xls?"}, {"id": "H2", "reason": "Keep --xls?"},
                 {"id": "H3", "reason": "Injected"}]
        self.assertEqual(live.receipts([call, receipt]), {"H1"})
        self.assertEqual(live.genuine(hands, [call, receipt]), [hands[0]])
        self.assertEqual(live.genuine(hands, [receipt]), [], "a receipt with no call")
        self.assertEqual(live.genuine(hands, [call]), [], "a call the board never answered")

    def test_a_hand_counts_only_where_its_agent_called_it(self):
        calls = ["Which columns\nand headers?"]
        self.assertTrue(live.hand_was_called("Which columns and headers?", calls))
        self.assertFalse(live.hand_was_called("Cents or decimals?", calls))
        self.assertFalse(live.hand_was_called("Which", []))

    def test_the_model_is_the_named_one_or_nothing(self):
        self.assertTrue(live.model_is(["m-medium"], "m-medium", "M (Medium)"))
        self.assertTrue(live.model_is(["M (Medium)"], "m-medium", "M (Medium)"))
        self.assertFalse(live.model_is([], "m-medium", "M (Medium)"))
        self.assertFalse(live.model_is(["m-medium", "m-flash"], "m-medium", "M (Medium)"))

    def test_hands_read_from_phase_1_and_from_an_older_build(self):
        new = {"open_hands": [{"id": "H1", "reason": "a"}],
               "closed_hands": [{"id": "H0", "reason": "z", "closed_by": "local"}]}
        self.assertEqual(live.file_hands(new), (new["open_hands"], new["closed_hands"]))
        old = {"raised": {"at": "@1", "by": "agent:x", "reason": "Which one?"}}
        self.assertEqual(live.file_hands(old),
                         ([{"id": "", "by": "agent:x", "reason": "Which one?"}], []))
        self.assertEqual(live.file_hands({"title": "t"}), ([], []))
        self.assertEqual(live.key({"id": "", "reason": "Which one?"}), "Which one?")
        call = {"tool_calls": [{"name": "mcp_mesimon_raise_hand",
                                "args": {"reason": "Which one?"}}]}
        self.assertEqual(live.genuine(live.file_hands(old)[0], [call]),
                         live.file_hands(old)[0], "an older build's hand has no receipt id")

    def test_the_box_is_the_last_prompt_line(self):
        drawn = "> A: earlier prompt\n  words\n────\n> A: CSV export\n────\n? for shortcuts"
        self.assertEqual(live.box(drawn), "A: CSV export")
        self.assertEqual(live.box("────\n>\n────"), "")
        self.assertIsNone(live.box("Antigravity CLI 1.5.15"))

    def test_the_sweep_spares_the_launcher_and_its_parents(self):
        import subprocess
        import tempfile
        tmp = tempfile.mkdtemp(prefix="testboard-sweep-")
        try:
            # A child naming the path is found; this process and its
            # parents are never in the sweep.
            child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)", tmp])
            try:
                found = []
                for _ in range(50):
                    found = live.own_processes(tmp)
                    if child.pid in found:
                        break
                    import time
                    time.sleep(0.05)
                self.assertIn(child.pid, found)
                self.assertNotIn(os.getpid(), found)
                self.assertNotIn(os.getppid(), found)
            finally:
                child.kill()
                child.wait()
        finally:
            os.rmdir(tmp)

    def test_tier_names_fit_the_boards_rule(self):
        self.assertEqual(live.tier_name("Gemini 4 Hydrogen (Medium)"), "Hydrogen-Medium")
        for label in ("Gemini 3.8 Flash (High)", "Claude Sonnet 5.5 (Medium)", "GPT-OSS 120B"):
            name = live.tier_name(label)
            self.assertRegex(name, r"^[A-Za-z0-9_-]{1,16}$", label)


if __name__ == "__main__":
    unittest.main()
