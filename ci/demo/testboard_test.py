#!/usr/bin/env python3
"""Tests for the test boards: scenario parsing, scripted agents, and headless
process and filesystem cleanup. The headless smoke requires tmux and a build.

    python3 -B ci/demo/testboard_test.py
"""

import json
import os
from pathlib import Path
import select
import shutil
import signal
import subprocess
import sys
import tempfile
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

    def test_answerable_asks_raises_every_kind(self):
        sc = testboard.load_scenario(testboard.scenario_path("answerable-asks"))
        kinds = {}
        for t in sc["ticket"]:
            asks = [s["args"].get("ask") for s in t["steps"] if s.get("call") == "raise_hand"]
            kinds[t["name"]] = [a["kind"] if a else "plain" for a in asks]
            for a in filter(None, asks):
                # The daemon's rule: two to nine choices on a decision, a
                # recommendation among them, and no choices on any other kind.
                if a["kind"] == "decision":
                    self.assertTrue(2 <= len(a["options"]) <= 9)
                    self.assertIn(a.get("recommend", a["options"][0]), a["options"])
                else:
                    self.assertNotIn("options", a)
                    self.assertNotIn("recommend", a)
                self.assertNotIn("forge_target", a)
        # The batch is one agent's two decisions with nothing else open, so
        # answering the second offers to send both.
        self.assertEqual(kinds, {"Catalogue": ["decision", "decision"],
                                 "Proof": ["question", "step", "step", "notice"], "B": ["plain"]})
        self.assertFalse(any(t.get("crown") for t in sc["ticket"]),
                         "a crowned ticket's ask goes to the crown, not the person")
        for name, want in kinds.items():
            expect = next(c for c in sc["check"] if c.get("ticket") == name and "kinds" in c)
            self.assertEqual(expect["kinds"], want)
        steps = testboard.start_here_text(sc)
        for retired in ("draft", "Tab", "View asking session"):
            self.assertNotIn(retired, steps)

    def test_every_board_process_starts_with_banners_and_sounds_off(self):
        """The daemon's environment from `lay` and the board client's from
        `open`, for a scripted board and a live one, even where the person's
        copied preferences would ring (spied: nothing is launched)."""
        from unittest import mock

        class Stop(Exception):
            pass

        seen = {}
        real_popen = testboard.subprocess.Popen

        def popen(argv, **kw):
            if "daemon" not in argv:
                return real_popen(argv, **kw)  # the board's own git
            seen["daemon"] = kw["env"]
            raise Stop

        def run(argv, **kw):
            seen["client"] = kw.get("env")
            return mock.Mock(returncode=0, stdout="", stderr="")

        for name in ("hands-that-stay", "hands-that-stay-live"):
            sc = testboard.load_scenario(testboard.scenario_path(name))
            board = testboard.TestBoard(sc, sys.executable)
            board.isolated = False  # the person's prefs are copied in
            env = {"MESIMON_NOTIFY": "osc", "MESIMON_SOUND": "afplay"}
            try:
                with mock.patch.dict(os.environ, env), \
                        mock.patch.object(testboard.subprocess, "Popen", popen), \
                        mock.patch.object(live, "preflight",
                                          lambda model: ("agy", "Hydrogen (Medium)")):
                    with self.assertRaises(Stop):
                        board.lay()
                    with mock.patch.object(testboard.subprocess, "run", run), \
                            mock.patch.object(testboard, "say", lambda *a: None):
                        board.open()
            finally:
                import shutil
                shutil.rmtree(board.tmp, ignore_errors=True)
            for who in ("daemon", "client"):
                self.assertEqual(seen[who]["MESIMON_NOTIFY"], "off", f"{name} {who}")
                self.assertEqual(seen[who]["MESIMON_SOUND"], "off", f"{name} {who}")

    def test_page_visits_are_space_in_every_scenario(self):
        for name in ("hands-that-stay", "hands-that-stay-live"):
            steps = testboard.start_here_text(testboard.load_scenario(
                testboard.scenario_path(name)))
            self.assertIn("Space on A", steps, name)
            self.assertIn("Space on B", steps, name)
            self.assertNotIn("(Enter)", steps, name)

    def test_every_scenario_names_the_arrows_and_never_the_retired_semicolon(self):
        for name in ("hands-that-stay", "hands-that-stay-live"):
            steps = testboard.start_here_text(testboard.load_scenario(
                testboard.scenario_path(name)))
            self.assertNotRegex(steps, r"(^|\s);(\s|$)", name)
            with self.subTest(scenario=name):
                instruction = next(line.lower() for line in steps.splitlines() if "NEEDS YOU" in line)
                self.assertRegex(instruction, r"\bup\b")
                if name == "hands-that-stay-live":
                    self.assertNotRegex(instruction, r"newest (?:hand )?first")
                    self.assertRegex(instruction, r"\bup\b[^.;]*(?:newest|latest|most recent)")
                self.assertNotRegex(steps.lower(), r"up arrow to (?:its |the )?agy session")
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

    def test_files_stay_inside_the_repository_for_every_scenario_type(self):
        testboard.validate(scenario(files={"src/a.py": "x", "README.md": ""}))
        for bad in ("../x", "a/../../x", "/etc/x", ".git/config", ".mesimon/board/x",
                    "", ".", "a\\b"):
            with self.assertRaises(testboard.ScenarioError, msg=bad):
                testboard.validate(scenario(files={bad: "y"}))
        with self.assertRaises(testboard.ScenarioError):
            testboard.validate(scenario(files={"a.txt": 3}))
        with self.assertRaises(testboard.ScenarioError):
            testboard.validate(scenario(files=["a.txt"]))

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

    def test_kinds_are_the_asks_in_raise_order_and_plain_for_words_alone(self):
        f = {"open_hands": [{"id": "H1", "reason": "a", "ask": {"kind": "decision"}},
                            {"id": "H2", "reason": "b"},
                            {"id": "H3", "reason": "c", "ask": {"kind": "notice"}}],
             "closed_hands": [{"id": "H0", "reason": "z", "ask": {"kind": "step"}}]}
        self.assertEqual(testboard.open_kinds(f), ["decision", "plain", "notice"])
        self.assertEqual(testboard.open_kinds({"title": "a"}), [])
        self.assertTrue(testboard.judge({"kinds": ["decision", "plain"]}, ["a", "b"],
                                        ["decision", "plain"])[0])
        self.assertFalse(testboard.judge({"kinds": ["plain", "decision"]}, ["a", "b"],
                                         ["decision", "plain"])[0])
        testboard.validate(scenario(check=[{"expect": "x", "ticket": "A", "kinds": []}]))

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

    def test_a_later_call_reads_an_earlier_answer(self):
        # A crown passes list_board's setup stamp on as propose_change's seen.
        args = {"seen": "$setup", "changes": [{"text": "$setup"}], "reason": "$missing"}
        self.assertEqual(scripted_agent.with_read(args, {"setup": "00ab"}),
                         {"seen": "00ab", "changes": [{"text": "00ab"}], "reason": "$missing"})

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

    @staticmethod
    def agy_screens():
        with open(os.path.join(HERE, "testdata", "agy_box.json")) as f:
            return {d["name"]: (d["screen"], tuple(d["cursor"]))
                    for d in json.load(f)["screens"]}

    def test_agys_box_reads_as_the_daemon_reads_it(self):
        screens = self.agy_screens()
        read = {name: live.read_box(*shot) for name, shot in screens.items()}
        self.assertEqual(read["title typed by the board"],
                         (live.HOLDING, "A: CSV export for the accountant"))
        self.assertEqual(read["emptied by the clear"], (live.EMPTY, ""))
        self.assertEqual(read["box after /mcp closed"], (live.EMPTY, ""))
        # The `>` row of the server list is not a box.
        self.assertEqual(read["the /mcp server list"], (live.ABSENT, ""))
        # agy's mode notice drawn in the empty box, the cursor parked
        # before it: empty (the operator's failure read it as words).
        self.assertEqual(read["mode notice in the empty box"], (live.EMPTY, ""))
        text, _ = screens["mode notice in the empty box"]
        self.assertEqual(live.read_box(text, (40, 18))[0], live.HOLDING,
                         "the same words with the cursor after them are typed text")

    def test_a_warm_up_survives_the_mode_notice_in_the_emptied_box(self):
        """The failure the operator hit (T-1479): the board's title cleared,
        then agy drew its mode notice in the empty box."""
        from unittest import mock
        screens = self.agy_screens()
        stages = {"title": screens["title typed by the board"],
                  "notice": screens["mode notice in the empty box"],
                  "mcp": screens["the /mcp server list"],
                  "closed": screens["box after /mcp closed"]}
        typed_text, cur = stages["closed"]
        typed = (typed_text.replace("\n>\n", "\n> /mcp\n", 1), (6, cur[1]))
        state = {"at": "title"}
        sent, prompts = [], []

        def keys(board, rec, *argv):
            sent.append(argv)
            if argv == ("C-u",) or argv[:1] == ("BSpace",):
                state["at"] = "notice"
            elif argv == ("-l", "/mcp"):
                state["at"] = "typed"
            elif argv == ("Enter",):
                self.assertEqual(state["at"], "typed", "Enter only on /mcp")
                state["at"] = "mcp"
            elif argv == ("Escape",):
                state["at"] = "notice"  # agy draws its notice again

        def shot():
            return typed if state["at"] == "typed" else stages[state["at"]]

        class Wire:
            def spawn(self, ticket, kind, submit_prompt):
                self.spawned = (kind, submit_prompt)

            def board(self):
                return {"sessions": [{"id": "a" * 32, "ticket": "TA",
                                      "argv": ["agy", "--model", "m-medium"],
                                      "state": {"state": "idle"}}]}

            def prompt(self, ticket, text):
                prompts.append(text)

        class Board:
            ids = {"A": "TA"}
            live = {"model": "m-medium"}
            send_briefs = True
            sc = {"ticket": [{"name": "A", "title": "A: CSV export for the accountant",
                              "description": "Do the export."}]}

        w = Wire()
        with mock.patch.object(live, "keys", keys), \
                mock.patch.object(live, "pane", lambda board, rec: shot(), create=True), \
                mock.patch.object(live, "screen", lambda board, sid: shot()[0]):
            live.start(Board(), w, "A", lambda *a: None)
        self.assertEqual(w.spawned, ("agy", False), "the title is typed, never submitted")
        self.assertEqual(sent, [("C-u",), ("-l", "/mcp"), ("Enter",), ("Escape",)])
        self.assertEqual(prompts, ["A: CSV export for the accountant\n\nDo the export."])

    def test_a_stalled_warm_up_says_what_the_pane_showed(self):
        from unittest import mock
        text, at = self.agy_screens()["title typed by the board"]
        with mock.patch.object(live, "pane", lambda board, rec: (text, at)):
            with self.assertRaises(live.LiveError) as stop:
                live.until("A's box cleared", lambda: False, 0.01,
                           lambda: live.showed(None, {"id": "a"}))
        self.assertIn("A: CSV export for the accountant", str(stop.exception))
        self.assertIn("box holding", str(stop.exception))

    def test_the_board_owns_its_trees_and_groups_and_never_a_reader_of_its_path(self):
        tmp = "/tmp/mesimon-testboard-x"
        rows = {
            5: (1, 5, "-zsh"),                          # the person's shell
            10: (5, 10, "python3 testboard.py"),        # the launcher
            100: (1, 100, "mesimon daemon --repo " + tmp + "/repo"),
            101: (100, 101, "agy --add-dir " + tmp + "/home/x"),
            102: (101, 101, "node lsp"),
            200: (1, 101, "agy helper"),                # outlived its pane
            300: (50, 300, "less " + tmp + "/repo/report.py"),  # another terminal
            401: (1, 400, "agy worker"),                # a group seen earlier
            11: (10, 10, "mesimon"),                    # the TUI, the launcher's
        }
        pids, groups = live.owned(rows, [100], {400}, me=10)
        self.assertEqual(pids, {100, 101, 102, 200, 401})
        self.assertEqual(groups, {100, 101, 400})
        self.assertNotIn(300, live.owned(rows, [100], me=10)[0])

    def test_ownership_holds_for_real_processes(self):
        import subprocess
        import tempfile
        import time
        tmp = tempfile.mkdtemp(prefix="testboard-owned-")
        sleeper = [sys.executable, "-c", "import time; time.sleep(30)", tmp]
        root = subprocess.Popen([sys.executable, "-c",
                                 "import subprocess,sys,time;"
                                 f"subprocess.Popen({sleeper!r}); time.sleep(30)", tmp],
                                start_new_session=True)
        reader = subprocess.Popen(sleeper, start_new_session=True)
        try:
            pids = set()
            for _ in range(100):
                pids, _ = live.owned(live.process_table(), [root.pid])
                if len(pids) >= 2:
                    break
                time.sleep(0.05)
            self.assertIn(root.pid, pids)
            self.assertEqual(len(pids), 2, "the root and the child it started")
            self.assertNotIn(reader.pid, pids, "a process naming the path is not the board's")
            self.assertNotIn(os.getpid(), pids)
        finally:
            for p in (root, reader):
                p.kill()
                p.wait()
            subprocess.run(["pkill", "-f", tmp])
            os.rmdir(tmp)

    def test_a_check_with_no_hand_left_to_lower_is_incomplete(self):
        hand = {"id": "H1", "by": "agent:a", "reason": "Which columns?"}

        class Board:
            ids = {"A": "TA", "B": "TB"}
            files = {"A": {"open_hands": [dict(hand)]},
                     "B": {"open_hands": [{"id": "H9", "reason": "Rounding?"}]}}

            def ticket_file(self, name):
                return self.files[name]

        board = Board()

        class Wire:
            lowered = []
            prompted = False
            polls = 0

            def board(self):
                state = "idle"
                if self.prompted and self.polls == 0:
                    state = "running"
                    self.polls += 1
                    # The agent withdraws its only hand in that turn.
                    board.files["A"] = {"closed_hands": [dict(hand, closed_by="agent:a")]}
                return {"sessions": [{"ticket": t, "state": {"state": state}}
                                     for t in ("TA", "TB")]}

            def prompt(self, ticket, text):
                self.prompted = True

            def request(self, cmd):
                self.lowered.append(cmd)

        said = []
        w = Wire()
        passed, failed = live.check(board, w, ["A", "B"], said.append)
        self.assertEqual(w.lowered, [], "no lower was sent")
        self.assertGreaterEqual(failed, 1, "\n".join(said))
        self.assertTrue(any("incomplete" in line for line in said), "\n".join(said))

    def run_main(self, args, events, clean=None, said=None):
        """`testboard.main` on the live scenario with the board's outside
        world replaced: no agy, daemon or terminal; `events` records order."""
        import types
        from unittest import mock

        def lay(board):
            events.append("lay")
            board.paths = types.SimpleNamespace(proj16="0" * 16)
            board.keys = {"A": "T-1", "B": "T-2"}
            board.agy = ("agy", "Gemini 4 Hydrogen (Medium)")

        def wait(watch, w, names, minutes):
            events.append("wait")
            return {}

        class Wire:
            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

        class Steps:
            def __init__(self, board, name, texts, say):
                self.name, self.texts, self.sent = name, texts, 1
                self.stop = __import__("threading").Event()

            def start(self):
                events.append(f"steps {self.name}")

            def join(self, timeout=None):
                pass

        with mock.patch.object(testboard.TestBoard, "lay", lay), \
                mock.patch.object(testboard.TestBoard, "open",
                                  lambda board: events.append("open")), \
                mock.patch.object(testboard.TestBoard, "clean",
                                  clean or (lambda board: events.append("clean")
                                            or os.rmdir(board.tmp))), \
                mock.patch.object(testboard.TestBoard, "wire", lambda board, **k: Wire()), \
                mock.patch.object(live.Watch, "wait", wait), \
                mock.patch.object(live, "Followups", Steps), \
                mock.patch.object(live, "check",
                                  lambda *a: events.append("check") or (1, 0)), \
                mock.patch.object(live, "summary", lambda *a: events.append("summary")), \
                mock.patch.object(live, "report", lambda *a: events.append("report"), create=True), \
                mock.patch.object(testboard, "say",
                                  (lambda *a: said.append(" ".join(a))) if said is not None
                                  else (lambda *a: None)):
            return testboard.main(["hands-that-stay-live", "--bin", sys.executable, *args])

    def test_an_incomplete_cleanup_is_reported_and_fails_the_run(self):
        said = []

        def clean(board):
            os.rmdir(board.tmp)
            return [f"temp directory not removed: {board.tmp}"]

        code = self.run_main(["--no-briefs"], [], clean=clean, said=said)
        self.assertEqual(code, 1)
        self.assertTrue(any("cleanup incomplete" in s for s in said), said)
        self.assertFalse(any("cleaned up" in s for s in said), said)
        self.assertTrue(any("temp directory not removed" in s for s in said), said)

    def test_the_interactive_board_opens_without_waiting_for_any_hand(self):
        events = []
        self.assertEqual(self.run_main([], events), 0)
        self.assertEqual(events, ["lay", "steps A", "open", "summary", "report", "clean"])

    def test_the_live_check_alone_waits_for_the_first_hands_before_judging(self):
        events = []
        self.assertEqual(self.run_main(["--check"], events), 0)
        self.assertEqual(events, ["lay", "wait", "check", "summary", "clean"])

    def followups(self, script, texts=("two", "three")):
        """A `Followups` over scripted reads: each `(state, user inputs,
        in the pane)` in turn, then the last one; the prompts it sent."""
        sent = []

        class Wire:
            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

            def prompt(self, ticket, text, queued=False):
                sent.append((ticket, text, queued))

        class Board:
            ids = {"A": "TA"}

            def wire(self, **k):
                return Wire()

        steps = live.Followups(Board(), "A", texts, lambda *a: None)
        steps.poll = 0
        reads = list(script)

        def next_read():
            return reads.pop(0) if len(reads) > 1 else reads[0]

        current = {}

        def state():
            current["read"] = next_read()
            state_word, inputs, _ = current["read"]
            return {"id": "a" * 32, "state": {"state": state_word}}, inputs

        steps.state = state
        steps.in_pane = lambda rec: current["read"][2]
        steps.run()
        return steps, sent

    def test_the_next_step_waits_for_the_turns_end_and_an_empty_pane(self):
        steps, sent = self.followups([
            ("running", 1, False),   # the brief's turn
            ("idle", 1, True),       # ended, but someone is in the pane
            ("idle", 1, False),      # step two goes in
            ("idle", 1, False),      # not yet begun
            ("running", 2, False),
            ("idle", 2, False),      # step three goes in
        ])
        self.assertEqual(sent, [("TA", "two", True), ("TA", "three", True)])
        self.assertEqual(steps.sent, 3)

    def test_the_persons_own_words_end_the_steps(self):
        _, sent = self.followups([("running", 1, False), ("idle", 2, False)])
        self.assertEqual(sent, [], "the person spoke to A: no step goes in")

    def test_a_step_that_never_comes_is_bounded(self):
        from unittest import mock
        with mock.patch.object(live, "FOLLOWUP_TURN_SECONDS", 0.2):
            _, sent = self.followups([("running", 1, False)])
        self.assertEqual(sent, [])

    def test_followups_are_a_live_tickets_words(self):
        good = self.live(ticket=[{"name": "A", "title": "a", "description": "d",
                                  "followups": ["next"]}])
        testboard.validate(good)
        for bad in ("next", [""], [3]):
            with self.assertRaises(testboard.ScenarioError, msg=bad):
                testboard.validate(self.live(ticket=[{"name": "A", "title": "a",
                                                      "description": "d",
                                                      "followups": bad}]))
        sc = testboard.load_scenario(testboard.scenario_path("hands-that-stay-live"))
        a = next(t for t in sc["ticket"] if t["name"] == "A")
        self.assertEqual(len(a["followups"]), 2)
        self.assertNotIn("Put all three to me now", a["description"])

    def test_a_silent_seat_stops_the_checks_wait_in_its_bound_and_names_it(self):
        import tempfile
        import time
        tmp = tempfile.mkdtemp(prefix="testboard-slow-")
        rows = [{"type": "PLANNER_RESPONSE", "model": "m-medium", "tool_calls": [
                    {"name": "call_mcp_tool", "args": {"ServerName": "mesimon",
                     "ToolName": "raise_hand", "Arguments": {"reason": "Which columns?"}}}]},
                {"type": "GENERIC", "content": '{"id":"H1","reason":"Which columns?",'
                                               '"status":"opened","stays":"…"}'}]
        a_log = os.path.join(tmp, "a.jsonl")
        with open(a_log, "w") as f:
            f.write("\n".join(json.dumps(r) for r in rows) + "\n")

        class Board:
            ids = {"A": "TA", "B": "TB"}

            def ticket_file(self, name):
                return {"open_hands": [{"id": "H1", "reason": "Which columns?"}]} \
                    if name == "A" else {}

            def remember(self):
                pass

        class Wire:
            def board(self):
                seat = {"argv": ["agy", "--model", "m-medium"],
                        "state": {"state": "running"}}
                return {"sessions": [dict(seat, id="a", ticket="TA", transcript_path=a_log),
                                     dict(seat, id="b", ticket="TB")]}

        said = []
        started = time.time()
        try:
            with self.assertRaises(live.LiveError) as stop:
                live.Watch(Board(), "m-medium", "M (Medium)", said.append).wait(
                    Wire(), ["A", "B"], 0.03)
        finally:
            os.remove(a_log)
            os.rmdir(tmp)
        self.assertLess(time.time() - started, 10, "bounded")
        self.assertIn("from B", str(stop.exception))
        self.assertNotIn("A,", str(stop.exception))
        self.assertTrue(any("A: hand from its own raise_hand call" in s for s in said), said)

    def test_tier_names_fit_the_boards_rule(self):
        self.assertEqual(live.tier_name("Gemini 4 Hydrogen (Medium)"), "Hydrogen-Medium")
        for label in ("Gemini 3.8 Flash (High)", "Claude Sonnet 5.5 (Medium)", "GPT-OSS 120B"):
            name = live.tier_name(label)
            self.assertRegex(name, r"^[A-Za-z0-9_-]{1,16}$", label)


class Cleanup(unittest.TestCase):
    """`TestBoard.clean` on a board with no daemon or tmux of its own: the
    daemon a launcher started and that already exited, interrupts, races
    and what is left (T-1479: `q` left a board behind)."""

    def board(self):
        import types
        sc = testboard.load_scenario(testboard.scenario_path("hands-that-stay"))
        b = testboard.TestBoard(sc, sys.executable)
        rt = os.path.join(b.tmp, "rt")
        os.makedirs(rt)
        b.paths = types.SimpleNamespace(proj16="0" * 16, rt_dir=rt,
                                        tmux_sock=os.path.join(rt, "tmux.sock"),
                                        orch_sock=os.path.join(rt, "orch.sock"))
        self.addCleanup(lambda: __import__("shutil").rmtree(b.tmp, ignore_errors=True))
        return b

    def exited_child(self):
        """A child that has exited and that nothing reaped: a zombie."""
        import subprocess
        import time
        proc = subprocess.Popen([sys.executable, "-c", "pass"])
        deadline = time.time() + 5
        while live.process_states().get(proc.pid, "Z")[0] != "Z" and time.time() < deadline:
            time.sleep(0.05)
        self.addCleanup(proc.wait)
        return proc

    def test_a_daemon_that_already_exited_is_reaped_not_waited_out(self):
        import time
        b = self.board()
        proc = self.exited_child()
        b.proc, b.pid = proc, proc.pid
        started = time.time()
        problems = b.clean()
        # The old wait took kill(pid, 0) on the zombie for a live daemon and
        # ran its whole ten seconds, silent, before stopping tmux.
        self.assertLess(time.time() - started, 4)
        self.assertEqual(problems, [])
        self.assertFalse(os.path.exists(b.tmp))
        self.assertIsNotNone(proc.returncode, "the daemon child was reaped")

    def test_an_interrupt_during_cleanup_is_held_until_everything_is_gone(self):
        import signal
        b = self.board()
        b.proc = self.exited_child()
        b.pid = b.proc.pid

        def wire(**_):
            # Ctrl+C, as the person pressed it while the board was going.
            os.kill(os.getpid(), signal.SIGINT)
            raise OSError("no daemon on the socket")

        b.wire = wire
        problems = b.clean()
        self.assertEqual(problems, [])
        self.assertFalse(os.path.exists(b.tmp), "the cleanup finished")
        self.assertEqual(b.interrupted, [signal.SIGINT])
        self.assertIs(signal.getsignal(signal.SIGINT), signal.default_int_handler)

    def test_a_daemon_pid_that_is_already_gone_is_no_error(self):
        import subprocess
        import time
        from unittest import mock
        b = self.board()
        proc = subprocess.Popen([sys.executable, "-c", "pass"])
        proc.wait()
        b.pid = proc.pid  # not the launcher's child any more: reaped, gone
        started = time.time()
        # `alive` said yes a moment before the process went.
        with mock.patch.object(testboard, "alive", lambda pid: True):
            problems = b.clean()
        self.assertLess(time.time() - started, 4)
        self.assertEqual(problems, [])
        self.assertFalse(os.path.exists(b.tmp))

    def test_only_what_the_board_owned_and_still_runs_as_itself_is_stopped(self):
        import subprocess
        mine = subprocess.Popen(["sleep", "30"])
        other = subprocess.Popen(["sleep", "31"])
        self.addCleanup(lambda: (other.kill(), other.wait()))
        table = live.process_table()
        owned = {mine.pid: table[mine.pid][2], other.pid: "agy --a-command-it-no-longer-runs"}
        testboard.stop_owned(owned)
        mine.wait(timeout=10)
        self.assertIsNotNone(mine.returncode)
        self.assertIsNone(other.poll(), "a pid running another command is not the board's")
        self.assertEqual(testboard.survivors(owned), [])

    def test_what_is_left_is_named_not_reported_as_cleaned(self):
        from unittest import mock
        b = self.board()
        with mock.patch.object(testboard.shutil, "rmtree", lambda *a, **k: None):
            problems = b.clean()
        self.assertTrue(any("temp directory not removed" in p for p in problems), problems)
        self.assertTrue(any("runtime directory not removed" in p for p in problems), problems)


class Headless(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.binary = os.environ.get("TESTBOARD_TEST_BIN") or testboard.default_bin()
        if not cls.binary or not os.access(cls.binary, os.X_OK):
            raise unittest.SkipTest("headless smoke requires a mesimon binary")
        if not shutil.which(testboard.tmux_bin(cls.binary, None)):
            raise unittest.SkipTest("headless smoke requires tmux")

    def setUp(self):
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.caller = self.tmp / "caller"
        self.state = self.caller / ".local/state/mesimon"
        self.state.mkdir(parents=True)
        (self.state / "prefs.json").write_text('{"sound":"afplay"}\n')
        self.before = self.state_snapshot()

    def state_snapshot(self):
        return {p.relative_to(self.state): (p.stat().st_mtime_ns,
                                            p.read_bytes() if p.is_file() else None)
                for p in [self.state, *self.state.rglob("*")]}

    def start(self, *mode):
        launcher = os.path.join(HERE, "testboard")
        proc = subprocess.Popen([launcher, "hands-that-stay", "--bin", self.binary, *mode],
                                env=dict(os.environ, HOME=str(self.caller), TMPDIR=str(self.tmp)),
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.finish, proc)
        self.assertTrue(select.select([proc.stdout], [], [], 40)[0], "board never became ready")
        line = proc.stdout.readline()
        if not line:
            self.fail(proc.communicate(timeout=10)[1])
        return proc, json.loads(line)

    @staticmethod
    def finish(proc):
        if proc.poll() is None:
            proc.terminate()
        proc.communicate(timeout=45)

    def tmux(self, env, socket, *args):
        return subprocess.check_output([env["TESTBOARD_TMUX_BIN"], "-S", env[socket], *args],
                                       env=env, text=True, timeout=10).strip()

    def ready(self, env):
        self.assertEqual(env["MESIMON_BIN"], os.path.abspath(self.binary))
        self.assertEqual(Path(env["HOME"]), Path(env["TESTBOARD_TMP"]) / "home")
        self.assertEqual(env["MESIMON_NOTIFY"], "off")
        self.assertEqual(env["MESIMON_SOUND"], "off")
        self.assertFalse((Path(env["TESTBOARD_STATE_DIR"]).parent / "prefs.json").exists())
        for key in ("TESTBOARD_ORCH_SOCK", "TESTBOARD_HOOK_SOCK", "TESTBOARD_TMUX_SOCK"):
            self.assertTrue(Path(env[key]).is_socket(), env[key])
        self.assertEqual(self.state_snapshot(), self.before)
        with testboard.Wire(env["TESTBOARD_ORCH_SOCK"]) as wire:
            self.assertIn("Start here", [t["title"] for t in wire.board()["tickets"]])
            self.assertEqual(wire.hello["daemon_pid"], int(env["TESTBOARD_DAEMON_PID"]))
        return [int(env["TESTBOARD_DAEMON_PID"]),
                int(self.tmux(env, "TESTBOARD_TMUX_SOCK", "display-message", "-p", "#{pid}"))]

    def assert_clean(self, env, pids):
        self.assertFalse(testboard.alive(int(env["TESTBOARD_DAEMON_PID"])), "daemon was not reaped")
        self.assertEqual([pid for pid in pids if not testboard.gone(pid)], [])
        for key in ("TESTBOARD_ORCH_SOCK", "TESTBOARD_HOOK_SOCK", "TESTBOARD_TMUX_SOCK",
                    "TESTBOARD_DRIVER_TMUX_SOCK", "TESTBOARD_RUNTIME_DIR", "TESTBOARD_TMP"):
            self.assertFalse(os.path.lexists(env[key]), env[key])
        self.assertEqual(self.state_snapshot(), self.before)

    def test_hold_cleans_after_eof_and_signals(self):
        for sig in (None, signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            with self.subTest(signal=sig):
                proc, env = self.start("--hold")
                pids = self.ready(env)
                self.assertIsNone(proc.poll())
                if sig:
                    proc.send_signal(sig)
                    # Wait before communicate so it cannot create the EOF for the signal cases.
                    proc.wait(timeout=40)
                out, err = proc.communicate(timeout=40)
                self.assertEqual(proc.returncode, 130 if sig else 0, err)
                self.assertEqual(out, "")
                self.assert_clean(env, pids)

    def test_exec_uses_the_board_and_cleans_driver_tmux_and_children(self):
        script = """
            test "$PWD" = "$REPO"
            test "$HOME" = "$TESTBOARD_TMP/home"
            "$MESIMON_BIN" ticket create --column TODO --title 'Verifier smoke'
            "$TESTBOARD_TMUX_BIN" -S "$TESTBOARD_DRIVER_TMUX_SOCK" -f /dev/null \
                new-session -d -x 120 -y 30 'sleep 300'
            "$TESTBOARD_TMUX_BIN" -S "$TESTBOARD_DRIVER_TMUX_SOCK" display-message -p '#{pid}'
            sleep 300 </dev/null >/dev/null 2>&1 &
            echo "$!"
            echo "$$"
            read -r line
            exit 23
        """
        for sig in (None, signal.SIGTERM):
            with self.subTest(signal=sig):
                proc, env = self.start("--exec", "/bin/sh", "-eu", "-c", script)
                pids = self.ready(env)
                self.assertRegex(proc.stdout.readline(), r"^T-\d+\n$")
                pids.extend(int(proc.stdout.readline()) for _ in range(3))
                self.assertTrue(Path(env["TESTBOARD_DRIVER_TMUX_SOCK"]).is_socket())
                self.assertTrue(all(not testboard.gone(pid) for pid in pids))
                if sig:
                    proc.send_signal(sig)
                    proc.wait(timeout=40)
                out, err = proc.communicate(None if sig else "exit\n", timeout=40)
                self.assertEqual(proc.returncode, 130 if sig else 23, out + err)
                self.assert_clean(env, pids)


if __name__ == "__main__":
    unittest.main()
