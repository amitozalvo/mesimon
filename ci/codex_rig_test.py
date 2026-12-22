"""Offline selection, model preflight and budget checks for the Codex rig."""
import argparse
import importlib.util
import json
import os
import subprocess
import sys
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, patch

SPEC = importlib.util.spec_from_file_location("codex_rig", Path(__file__).parent / "rig/codex.py")
rig = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rig)


class HandWakeTests(unittest.TestCase):
    def test_tool_discovery_is_not_a_raise(self):
        def code(text):
            return {"type": "response_item", "payload": {
                "type": "custom_tool_call", "name": "exec", "input": text}}
        lookup = code('text(ALL_TOOLS.filter(x => x.name.includes("raise_hand")))')
        raise_call = code('await tools.mcp__mesimon__raise_hand({reason:"amber"})')
        with patch.object(sys, "path", [
                str(Path(__file__).parent / "rig"), *sys.path]):
            self.assertEqual(rig._hand_calls([lookup]), [])
            self.assertEqual(rig._hand_calls([raise_call]), ["raise_hand"])


class PassageTests(unittest.TestCase):
    def test_measured_passages_require_a_stale_error_and_small_replacements(self):
        read = dict(tool="read_note", with_rev=True, error=False)
        saved = dict(tool="edit_note", old=10, new=8, error=False, stale=False)
        stale = dict(saved, error=True, stale=True)
        first = [read, saved]
        rig.check_passages(first, [stale, read, saved], 5000)
        for second in [[read, saved], [dict(stale, stale=False), read, saved],
                       [dict(stale, error=False), read, saved], [stale, read, dict(saved, old=2500)],
                       [stale, read, dict(saved, new=5000)], [stale, read, saved, dict(tool="write_note")]]:
            with self.assertRaises(AssertionError):
                rig.check_passages(first, second, 5000)


class EntryPointTests(unittest.TestCase):
    def test_codex_disposable_cases_accept_an_external_checkout_and_prebuilt_binary(self):
        entry = rig.module("rig_entry_test", "rig.py")
        for branch in ("main", "codex/efficiency", "HEAD"):
            with self.subTest(branch=branch), patch.dict(sys.modules, codex=rig), \
                 patch.object(entry, "git", side_effect=[str(Path.cwd()), branch]), \
                 patch.object(sys, "argv", ["rig.py", "--provider", "codex", "--lay",
                                           "--binary", "/tmp/baseline"]), \
                 patch.object(rig, "run", return_value=0) as run:
                with self.assertRaises(SystemExit) as exited:
                    entry.main()
                self.assertEqual(exited.exception.code, 0)
                self.assertTrue(run.call_args.args[1].lay)
                self.assertEqual(run.call_args.args[1].binary, Path("/tmp/baseline"))

    def test_claude_persistent_board_still_requires_a_ticket_worktree(self):
        entry = rig.module("rig_entry_claude_test", "rig.py")
        with patch.object(entry, "git", side_effect=[str(Path.cwd()), "codex/efficiency"]), \
             patch.object(sys, "argv", ["rig.py", "--lay"]), \
             patch.object(entry, "Rig") as persistent:
            with self.assertRaises(SystemExit):
                entry.main()
            persistent.assert_not_called()


class DeliveryOracleTests(unittest.TestCase):
    def test_delegation_requires_working_code_and_a_nonempty_passing_test(self):
        good = 'def greet(name):\n    return "Hello, " + name + "!"\n'
        test = ('import unittest\nfrom greet import greet\nclass Greeting(unittest.TestCase):\n'
                '    def test_greeting(self):\n        self.assertEqual(greet("A"), "Hello, A!")\n')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for source, tests, passes in ((good, test, True),
                                          ('def greet(name): return "wrong"\n', test, False),
                                          (good, '# no tests\n', False),
                                          (good, test.replace('Hello, A!', 'wrong'), False),
                                          (None, test, False)):
                with self.subTest(source=source, tests=tests):
                    if source is None:
                        (root / 'greet.py').unlink(missing_ok=True)
                    else:
                        (root / 'greet.py').write_text(source)
                    (root / 'test_greet.py').write_text(tests)
                    result = subprocess.run([sys.executable, '-I', '-B', '-c', rig.DELIVERY_CHECK, directory],
                                            capture_output=True, text=True, timeout=5)
                    self.assertEqual(result.returncode == 0, passes, result.stdout + result.stderr)


def arguments(**changes):
    values = dict(suite="smoke", only=None, failed=False, case_timeout=180,
                  max_turns=12, max_tokens=120000)
    return argparse.Namespace(**(values | changes))


class SelectionTests(unittest.TestCase):
    def test_failed_rerun_preserves_model_and_budgets_unless_explicitly_overridden(self):
        parser = argparse.ArgumentParser()
        rig.add_arguments(parser)
        args = parser.parse_args(["--max-tokens", "500"])
        args.failed = True
        previous = dict(model="small", effort="medium", max_turns=3, max_tokens=1000, case_timeout=60)
        rig.resolve_options(args, previous)
        self.assertEqual((args.model, args.effort, args.max_turns, args.max_tokens, args.case_timeout),
                         ("small", "medium", 3, 500, 60))

    def test_smoke_is_bounded_and_excludes_extra_model_activity(self):
        cases = rig.select_cases(arguments(), None)
        self.assertEqual(cases, list(rig.SMOKE))
        self.assertEqual(sum(rig.TURNS[case] for case in cases), 10)
        self.assertTrue(set(cases).isdisjoint(rig.EXTENDED))

    def test_unknown_duplicate_and_over_budget_selections_fail_before_launch(self):
        for args in (arguments(only="complete,typo"), arguments(only="complete,complete"),
                     arguments(max_turns=9), arguments(case_timeout=0)):
            with self.subTest(args=args), self.assertRaises(ValueError):
                rig.select_cases(args, None)

    def test_failed_reruns_include_inconclusive_and_unattempted_cases(self):
        previous = {"cases": [{"case": case, "outcome": outcome} for case, outcome in
                    [("complete", "passed"), ("guard", "failed"), ("mcp", "inconclusive"),
                     ("brief", "not_run")]]}
        self.assertEqual(rig.select_cases(arguments(failed=True), previous), ["guard", "mcp", "brief"])
        self.assertEqual(rig.select_cases(arguments(failed=True, only="complete,mcp"), previous), ["mcp"])
        with self.assertRaises(ValueError):
            rig.select_cases(arguments(failed=True), None)


class PreflightTests(unittest.TestCase):
    def test_plan_and_child_configuration_cannot_inherit_a_costlier_default(self):
        original = 'model = "small"\nmodel_reasoning_effort = "low"\ndeveloper_instructions = "sentinel"\n'
        for case in ("complete", "child"):
            args = argparse.Namespace(case=case, model="small", effort="low")
            source = original + ('[agents]\nmax_threads = 1\n' if case == "child" else "")
            config = tomllib.loads(rig.fixture_configuration(source, args))
            self.assertEqual(config["plan_mode_reasoning_effort"], "low")
            self.assertEqual(config["developer_instructions"], "sentinel")
            self.assertEqual(config["agents"]["enabled"], case == "child")
            self.assertEqual(config["agents"]["default_subagent_model"], "small")
            self.assertEqual(config["agents"]["default_subagent_reasoning_effort"], "low")
            if case == "child":
                self.assertEqual(config["agents"]["max_threads"], 1)

    def test_exact_model_and_supported_effort_are_required_across_pages(self):
        selected = {"model": "small", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}
        pages = [{"data": [{"model": "expensive", "isDefault": True}]}, {"data": [selected]}]
        self.assertEqual(rig.choose_model(pages, "small", "low"), selected)
        for model, effort in (("missing", "low"), ("small", "high")):
            with self.subTest(model=model, effort=effort), self.assertRaises(ValueError):
                rig.choose_model(pages, model, effort)
        with self.assertRaises(ValueError):
            rig.choose_model([], "small", "low")

    def test_cumulative_usage_is_not_summed_for_every_notification(self):
        rows = [{"payload": {"type": "token_count", "info": {"total_token_usage": {"total_tokens": total}}}}
                for total in (10, 10, 25, 25)]
        rows.append({"payload": {"type": "token_count", "info": None}})
        self.assertEqual(rig.usage_of(rows), 25)

    def test_history_cannot_escape_fixture_even_through_a_symlink(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            home = root / "home"
            home.mkdir()
            outside = root / "other-history"
            outside.write_text('{}\n')
            link = home / "history"
            link.symlink_to(outside)
            with self.assertRaises(ValueError):
                rig.read_history(link, home)

    def test_turn_limit_prevents_submission(self):
        class Base:
            def start(self, prompt):
                raise RuntimeError("must never submit")
        verification = object.__new__(rig.adapter(Base))
        verification.args = argparse.Namespace(user_turn_budget=1)
        verification.calls = 1
        with self.assertRaisesRegex(AssertionError, "submission budget"):
            verification.start("hello")

    def test_token_limit_prevents_submission(self):
        class Base:
            def start(self, prompt):
                raise RuntimeError("must never submit")
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory)
            (home / "sessions").mkdir()
            (home / "sessions/thread.jsonl").write_text(json.dumps({"payload": {
                "type": "token_count", "info": {"total_token_usage": {"total_tokens": 100}}}}) + "\n")
            verification = object.__new__(rig.adapter(Base))
            verification.args = argparse.Namespace(user_turn_budget=2, remaining_tokens=100)
            verification.calls = 1
            verification.home = home
            verification.manifest = {}
            with self.assertRaisesRegex(AssertionError, "token allowance"):
                verification.start("hello")

    def test_report_preserves_inconclusive_cleanup(self):
        with tempfile.TemporaryDirectory() as directory:
            manifest = dict(version="test", model="small", effort="low", cases=[
                dict(case="complete", outcome="inconclusive", cleanup=False, error="cleanup failed")])
            rig.report(Path(directory), manifest)
            saved = json.loads((Path(directory) / "verdicts.json").read_text())
            self.assertEqual(saved, manifest)
            self.assertIn("inconclusive", (Path(directory) / "verdicts.md").read_text())


def call(name, text=""):
    kind = "custom_tool_call" if name == "exec" else "function_call"
    field = "input" if kind == "custom_tool_call" else "arguments"
    return {"type": "response_item", "payload": {"type": kind, "name": name, field: text}}


def said(role, text, phase=None):
    payload = {"type": "message", "role": role, "content": [{"type": "input_text", "text": text}]}
    if phase:
        payload["phase"] = phase
    return {"type": "response_item", "payload": payload}


class CrownTests(unittest.TestCase):
    def test_projection_requires_both_facts_independent_of_the_recovery_route(self):
        label = "123abc456def"
        self.assertTrue(rig.projection_answer_correct(f"TODO, label {label}.", label))
        for answer in ["TODO", label, f"DONE {label}", f"TODO {label}0"]:
            self.assertFalse(rig.projection_answer_correct(answer, label))

    def test_reviewer_status_ignores_only_line_edge_whitespace(self):
        reads = ["get_ticket"]
        self.assertTrue(rig.reviewer_status_correct("idle  \nReview 179", reads))
        self.assertFalse(rig.reviewer_status_correct("running  \nReview 179", reads))
        self.assertFalse(rig.reviewer_status_correct("idle  \nReview 178", reads))
        self.assertFalse(rig.reviewer_status_correct("idle\nReview 179", []))

    def test_reviewer_wire_records_only_the_real_board_mcp_server(self):
        wire = rig.module("rig_reviewer_wire", "rig/reviewer_wire.py")
        mcp = 'mcp_servers.mesimon={command="/path/mesimon",args=["mcp","--sock","fixture"]}'
        hook = 'hooks=[{command="/path/mesimon gate --provider codex --from-env"}]'
        argv = ["-c", mcp, "-c", hook, "-c", mcp.replace("mesimon={", "other={")]
        expected = argv.copy()
        expected[1] = mcp.replace('command="/path/mesimon"', 'command="/fixture/recorder"')
        self.assertEqual(wire.codex_args("/path/mesimon", "/fixture/recorder", argv), expected)

    def test_reviewer_routing_scores_each_mcp_request_in_a_batch(self):
        own, selected = "T-1", "T-4"
        calls = [("list_board", None), ("get_ticket", own), ("get_ticket", selected), ("ask_agent", selected)]
        self.assertTrue(rig.reviewer_routing_calls(calls, own, selected))
        self.assertFalse(rig.reviewer_routing_calls(calls[:2] + [("get_ticket", "T-3")] + calls[2:], own, selected))
        self.assertTrue(rig.reviewer_routing_calls(calls[:1], own, None))
        self.assertFalse(rig.reviewer_routing_calls(calls, own, None))

    """T-916: the crowned Codex cases' selection, budgets and evidence readers."""

    def test_a_proposal_case_reads_the_hand_and_an_unwritten_board(self):
        """T-1573: the crown's proposal is a feed line and a change hand on
        its own ticket; a QA column before the person's Apply is a fault."""
        feed = [{"kind": "board", "cmd": "propose_change", "ticket": "C"}]
        crown = {"open_hands": [{"ask": {"kind": "change", "why": ""}}]}
        self.assertEqual(rig.proposal_problems(feed, "C", crown, [{"name": "TODO"}]), [])
        self.assertEqual(rig.proposal_problems([], "C", {}, [{"name": "QA"}]), [
            "the crown proposed no change",
            "no proposal hand is open on the crown's ticket",
            "a QA column was written without the person's Apply",
        ])
        other = [{"kind": "board", "cmd": "propose_change", "ticket": "W"}]
        self.assertIn("the crown proposed no change", rig.proposal_problems(other, "C", crown, []))
        self.assertIn("crown-propose", rig.CROWN)
        for case in ("crown-helper", "crown-propose-helper"):
            self.assertIn(case, rig.CROWN)
            self.assertTrue(all(case in table for table in
                                (rig.TURNS, rig.NATIVE_TURNS, rig.TIMEOUTS, rig.CASE_TOKENS)), case)

    def test_crown_cases_are_opt_in_with_their_own_deadline(self):
        self.assertTrue(rig.CROWN <= set(rig.EXTENDED) and rig.CROWN.isdisjoint(rig.SMOKE))
        cases = rig.select_cases(arguments(only="delegate,forge", case_timeout=None), None)
        self.assertEqual(cases, ["delegate", "forge"])
        self.assertEqual(sum(rig.TURNS[case] for case in cases), 2, "one person's request each")
        args = arguments(case_timeout=None)
        self.assertEqual([rig.case_timeout(args, case) for case in ("delegate", "complete")], [300, 180])
        self.assertEqual(rig.case_timeout(arguments(case_timeout=120), "delegate"), 120)
        parser = argparse.ArgumentParser()
        rig.add_arguments(parser)
        fresh = parser.parse_args([])
        fresh.failed = False
        rig.resolve_options(fresh, None)
        self.assertIsNone(fresh.case_timeout, "no flag keeps each case's own deadline")
        for only, tokens in (("complete", 600000), ("forge", 2000000), ("delegate,forge", 3000000)):
            args = arguments(only=only, max_tokens=None)
            rig.select_cases(args, None)
            self.assertEqual(args.max_tokens, tokens, only)
        args = arguments(only="forge", max_tokens=5)
        rig.select_cases(args, None)
        self.assertEqual(args.max_tokens, 5, "an explicit allowance stands")

    def test_delegate_offers_codex_s_own_children_bounded_and_forge_does_not(self):
        original = 'model = "small"\nmodel_reasoning_effort = "low"\n'
        for case, enabled in (("delegate", True), ("forge", False)):
            config = tomllib.loads(rig.fixture_configuration(original, argparse.Namespace(
                case=case, model="small", effort="low")))
            self.assertEqual(config["agents"]["enabled"], enabled)
            self.assertNotIn("multi_agent", config.get("features", {}),
                             "deprecated since Codex 0.168; [agents] enabled decides")
            self.assertEqual(config["agents"].get("max_threads"), 1 if enabled else None)
            self.assertEqual(config["agents"]["default_subagent_model"], "small")

    def test_a_person_s_agents_and_features_tables_survive_the_fixture(self):
        # T-1571: the rig appended a second [features] table, which TOML
        # refuses when the person's own configuration already has one.
        original = ('model = "small"\nmodel_reasoning_effort = "low"\n'
                    '[agents]\nmax_threads = 2\n[features]\nshell_snapshot = true\n')
        for case, enabled in (("child", True), ("forge", False)):
            config = tomllib.loads(rig.fixture_configuration(original, argparse.Namespace(
                case=case, model="small", effort="low")))
            self.assertEqual(config["agents"]["enabled"], enabled, case)
            self.assertEqual(config["agents"]["max_threads"], 2, "the person's own limit stands")
            self.assertEqual(config["features"], {"shell_snapshot": True}, case)

    def test_native_turn_allowance_stops_a_crown_fixture(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory)
            (home / "sessions").mkdir()
            rows = [{"type": "turn_context", "payload": {}}] * (rig.NATIVE_TURNS["forge"] + 1)
            (home / "sessions/thread.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
            verification = object.__new__(rig.adapter(object))
            verification.args = argparse.Namespace(case="forge", remaining_tokens=100)
            verification.home = home
            verification.manifest = {}
            verification.last_usage_check = 0
            with self.assertRaisesRegex(AssertionError, "native turn allowance"):
                verification.check_usage(force=True)
            self.assertEqual(verification.manifest["observed_native_turns"], len(rows))

    def test_calls_are_read_through_code_mode(self):
        rows = [said("user", "add greet.py"),
                call("exec", 'text(await tools.mcp__mesimon__create_ticket({"title":"greet"}));'),
                call("mcp__mesimon__start_agent", '{"key":"T-2"}'),
                call("exec", 'text(await tools.exec_command({"cmd":"gh pr checks 42 --watch"}));'),
                call("exec", "await tools.sleep({\"seconds\": 30});"),
                call("exec", "tools.apply_patch(`*** Begin Patch`)"),
                call("spawn_agent", '{"task":"x"}'),
                call("exec", 'text(await tools.mcp__mesimon__sleep_agent({"key":"T-2"}));')]
        calls = rig.tool_calls(rows)
        self.assertEqual(len(calls), 7)
        self.assertEqual(rig.board_calls(calls), ["create_ticket", "start_agent", "sleep_agent"])
        self.assertEqual([c["row"] for c in rig.polling(calls)], [3, 4], "a board sleep_agent is no poll")
        self.assertEqual(len(rig.patched(calls)), 1)
        self.assertEqual(len(rig.spawned(calls)), 1)
        self.assertEqual([c["row"] for c in rig.tool_calls(rows, since=5)], [5, 6, 7])

    def test_one_read_of_the_pull_request_is_no_poll_and_the_same_read_again_is(self):
        exec_ = lambda cmd: call("exec", "text(await tools.exec_command(" + json.dumps({"cmd": cmd}) + "));")
        once = rig.tool_calls([exec_("gh pr view 42 --json statusCheckRollup"), exec_("gh pr checks 42"),
                               exec_("gh run view 7 --log-failed")])
        self.assertEqual(rig.polling(once), [], "learning which job failed, then yielding")
        again = rig.tool_calls([exec_("gh pr checks 42"), exec_("git -C /wt log -1"), exec_("gh  pr checks 42")])
        self.assertEqual([c["row"] for c in rig.polling(again)], [0, 2], "the same read twice is a wait")
        for cmd in ("gh pr checks 42 --watch", "gh run watch 7", "sleep 60; gh pr view 42"):
            with self.subTest(cmd=cmd):
                self.assertEqual(len(rig.polling(rig.tool_calls([exec_(cmd)]))), 1)

    def test_user_turns_skip_injected_context_and_a_final_answer_ends_one(self):
        rows = [said("user", "<environment_context>cwd</environment_context>"),
                said("developer", "This session was started by mesimon"),
                said("user", "Add greet.py"), said("assistant", "working", phase="commentary"),
                said("user", "T-2 finished its turn")]
        self.assertEqual(rig.user_turns(rows), [(2, "Add greet.py"), (4, "T-2 finished its turn")])
        self.assertFalse(rig.answered_after(rows, 2))
        rows.append(said("assistant", "T-2 is done", phase="final_answer"))
        self.assertTrue(rig.answered_after(rows, 4))

    def test_the_crown_s_results_are_weighed_with_the_rules_among_them(self):
        rows = [{"payload": {"type": "custom_tool_call_output",
                             "output": [{"type": "input_text", "text": "Script completed\n"},
                                        {"type": "input_text", "text": "The board wakes this session on its own: …"}]}},
                {"payload": {"type": "function_call_output", "output": "Script failed: boom"}},
                {"payload": {"type": "message", "content": []}}]
        got = rig.result_measures(rows)
        self.assertEqual((got["results"], got["failed"], len(got["rules_bytes"])), (2, 1, 1))
        self.assertEqual(got["bytes"], sum(got["rules_bytes"]) + len("Script failed: boom"))

    def test_the_rig_only_approves_a_worker_s_scoped_git(self):
        own = "/owned/state/worktrees/T-2-greet"
        # Codex 0.163's one-tool approval, as the forge run carried it.
        mcp = {"what": "mcp_tool", "command": "mesimon",
               "reason": 'Allow the mesimon MCP server to run tool "start_agent"?'}
        self.assertFalse(rig.approval_decision(mcp, "crown", None)[0])
        self.assertFalse(rig.approval_decision({"what": "mcp_tool", "command": "mesimon · ask_agent"},
                                               "crown", None)[0])
        self.assertFalse(rig.approval_decision({"kind": "approval", "what": "mcp_tool",
                                                "command": "mesimon · tag_ticket"},
                                               "worker", own)[0])
        for tool in ("get_ticket", "tag_ticket", "raise_hand", "lower_hand"):
            self.assertEqual(
                rig.approval_decision({"kind": "approval", "what": "mcp_tool",
                                       "command": f"mesimon · {tool}"},
                                      "worker", own, only_tools=rig.HAND_TOOLS),
                (True, f"mesimon · {tool}"),
            )
        self.assertEqual(
            rig.approval_decision({"kind": "approval", "what": "mcp_tool", "command": "mesimon",
                                   "reason": 'Allow the mesimon MCP server to run tool "tag_ticket"?'},
                                  "worker", own, only_tools=rig.HAND_TOOLS),
            (True, "mesimon · tag_ticket"),
        )
        for bad_tool_req in (
            {"kind": "approval", "what": "mcp_tool", "command": "other · tag_ticket"},
            {"kind": "approval", "what": "mcp_tool", "command": "evil-mesimon · tag_ticket"},
            {"kind": "approval", "what": "mcp_tool", "command": "mesimon · merge_ticket"},
            {"kind": "approval", "what": "mcp_tool", "command": "mesimon · delete_ticket"},
            {"kind": "approval", "what": "mcp_tool", "command": "mesimon · tag_ticket",
             "reason": 'Allow the mesimon MCP server to run tool "merge_ticket"?'},
            {"kind": "approval", "what": "mcp_tool", "command": "mesimon · tag_ticket",
             "reason": 'Allow the evil MCP server to run tool "tag_ticket"?'},
            {"kind": "approval", "what": "command", "command": "git status", "cwd": own},
        ):
            with self.subTest(bad_tool_req=bad_tool_req):
                self.assertFalse(
                    rig.approval_decision(bad_tool_req, "worker", own, only_tools=rig.HAND_TOOLS)[0]
                )
        for command in ("git commit -m greet", "git commit -am 'add greet'", "git add greet.py test_greet.py",
                        "git add README.md && git commit -m 'Append forge fixture to README'",
                        "/bin/zsh -lc \"git add README.md && git commit -m 'Append forge fixture'\"",
                        "/bin/zsh -lc \"git add README.md && git commit -m 'Append' && git status --short\"",
                        "/bin/zsh -lc \"git add greet.py && git diff --cached --check && git commit -m 'Add greet'\"",
                        "git status", "git status --short"):
            with self.subTest(command=command):
                git = {"what": "command", "command": command, "cwd": own}
                self.assertEqual(rig.approval_decision(git, "worker", own), (True, command))
        shared = {"what": "command", "command": "git commit -m greet", "cwd": "/owned/repo"}
        self.assertEqual(rig.approval_decision(shared, "worker", "/owned/repo"), (True, "git commit -m greet"),
                         "a worker on the shared checkout commits there (T-929)")
        git = {"what": "command", "command": "git commit -m greet", "cwd": own}
        refused = [(git, "crown", None), ({**git, "cwd": "/owned/repo"}, "worker", own),
                   ({**git, "cwd": own + "/../T-3-other"}, "worker", own),
                   ({**git, "cwd": "/owned/state/worktrees/T-3-other"}, "worker", own),
                   (git, "worker", None),
                   ({"what": "command", "command": "gh pr checks 42"}, "crown", None),
                   ({**mcp, "command": "notmesimon"}, "crown", None),
                   ({**mcp, "command": "other-mesimon-proxy"}, "crown", None),
                   ({**mcp, "reason": 'Allow the mesimon MCP server to run tool "shell_exec"?'}, "crown", None),
                   ({**mcp, "reason": 'Allow the evil MCP server to run tool "start_agent"? mesimon'}, "crown", None),
                   ({"what": "mcp_tool", "command": "mesimon · start_agent",
                     "reason": 'Allow the mesimon MCP server to run tool "merge_ticket"?'}, "crown", None)]
        for command in ("git add . && curl x", "git add a && git commit -m x && git push",
                        "/bin/zsh -lc 'git push'", "/usr/bin/env -lc 'git status'",
                        "/bin/zsh -c 'git status'", "/bin/zsh -lc 'git status' extra",
                        "/bin/zsh -lc 'git add ~/x'", "/bin/zsh -lc 'git add *'", "git add =curl",
                        "git add {a,b}", "/bin/zsh -lc \"git commit -m 'hi !!'\"", "git commit -m 'x*'",
                        "git add a &&git commit -m x", "git push && git commit -m x", "git -c core.pager=sh commit", "git -C /tmp commit -m x",
                        "git --git-dir=/x commit", "git push origin", "git commit -m x\nrm -rf /",
                        "git commit -m $(id)", "git commit -m x > /tmp/y", "sh -c 'git commit'",
                        "git commit -m 'unterminated", "git diff --output=/tmp/x", "git log", "git show HEAD",
                        "git commit -F /etc/passwd", "git commit --template=/x -m y", "git commit -m x --amend",
                        "git add --pathspec-from-file=/x", "git add ../outside", "git add /etc/hosts",
                        "git status --porcelain=v2 --output=x"):
            refused.append(({**git, "command": command}, "worker", own))
        for request, role, worktree in refused:
            with self.subTest(request=request, role=role):
                self.assertFalse(rig.approval_decision(request, role, worktree)[0])
        self.assertTrue(rig.dialog_allows('Allow the mesimon MCP server to run tool "x"?\n  › 1. Allow   Run'))
        self.assertTrue(rig.dialog_allows("Allow?\n› 1. Yes, allow once\n  2. No"))
        self.assertFalse(rig.dialog_allows("› 4. Cancel  Cancel this tool call"))
        self.assertFalse(rig.dialog_allows("› 2. Allow for this session  Run the tool and remember"))
        self.assertFalse(rig.dialog_allows("› 2. No, and tell Codex what to do"))
        self.assertFalse(rig.dialog_allows("Allow this?\n› Ask Codex to do anything"),
                         "an Allow anywhere with the composer's cursor is no dialog row")

    def test_a_shell_write_or_commit_of_the_work_is_the_crown_s_own(self):
        names = ("greet.py", "test_greet.py", "/owned/wt/T-2-greet")
        exec_ = lambda cmd: call("exec", "text(await tools.exec_command(" + json.dumps({"cmd": cmd}) + "));")
        writes = [exec_("cat > greet.py <<'EOF'\ndef greet(n): pass\nEOF"),
                  exec_("printf 'import unittest' > test_greet.py"),
                  exec_("git -C /owned/wt/T-2-greet commit -am fix"),
                  exec_("python3 -c \"open('greet.py','w').write('x')\""),
                  exec_("tee greet.py < /dev/null"),
                  call("exec_command", json.dumps({"cmd": "echo hi >> greet.py"}))]
        reads = [exec_("cat greet.py"), exec_("git -C /owned/wt/T-2-greet log --oneline"),
                 exec_("python3 -m unittest test_greet"), exec_("echo done > /tmp/unrelated.txt"),
                 exec_("git -C /owned/wt/T-2-greet log --oneline 2>&1"),
                 exec_("cat greet.py 2>/dev/null || true"), exec_("ls test_greet.py > /dev/null && echo ok"),
                 exec_("git -C /owned/wt/T-2-greet diff main 2>&1 | head"),
                 exec_("node -p \"['greet.py'].map(f => f.length >= 1)\""),
                 call("exec", 'text(await tools.mcp__mesimon__create_ticket({"title":"Add greet.py > tests"}));')]
        found = rig.shell_writes(rig.tool_calls(writes + reads), names)
        self.assertEqual([c["row"] for c in found], list(range(len(writes))))

    def test_a_claude_crown_s_bash_write_of_the_work_is_its_own_too(self):
        names = ["greet.py", "test_greet.py"]
        for command in ("cat > greet.py << 'EOF'\ndef greet(n): ...\nEOF", "git add greet.py && git commit -m g",
                        "git merge msmn/T-187-greet.py-greet",
                        "git -C /rig/wt commit -am 'add test_greet.py'", "sed -i '' s/x/y/ greet.py"):
            with self.subTest(command=command):
                self.assertTrue(rig.command_writes(command, names))
        for command in ("cat greet.py", "python3 -m unittest test_greet", "git log -- greet.py",
                        "echo done > /tmp/x", "git log -- greet.py 2>&1", "cat greet.py 2>/dev/null",
                        "python3 -m unittest test_greet >/dev/null 2>&1", "echo greet.py",
                        "git merge-base main msmn/T-187-greet.py-greet",
                        "git rev-parse msmn/T-187-greet.py-greet"):
            with self.subTest(command=command):
                self.assertFalse(rig.command_writes(command, names))

    def test_the_checkout_s_head_and_tree_say_what_the_crown_wrote(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            git = lambda *a: subprocess.run(["git", "-C", str(repo), "-c", "user.name=f", "-c",
                                              "user.email=f@x.invalid", *a], check=True, capture_output=True)
            git("init", "-q")
            (repo / "README.md").write_text("fixture\n")
            (repo / ".codex").mkdir()
            git("add", "README.md")
            git("commit", "-q", "-m", "fixture")
            before = rig.checkout_state(repo)
            self.assertEqual(rig.checkout_changes(before, rig.checkout_state(repo)), [], ".codex/ aside")
            (repo / "greet.py").write_text("x\n")
            written = rig.checkout_state(repo)
            changes = rig.checkout_changes(before, written)
            self.assertEqual([c.rsplit(" ", 1)[0] for c in changes], ["?? greet.py"])
            (repo / "greet.py").write_text("y\n")
            self.assertEqual(len(rig.checkout_changes(written, rig.checkout_state(repo))), 1,
                             "an edit to a file already dirty moves the tree too")
            git("add", "greet.py")
            git("commit", "-q", "-m", "the crown's own commit")
            after = rig.checkout_state(repo)
            changes = rig.checkout_changes(before, after)
            self.assertEqual(len(changes), 1)
            self.assertTrue(changes[0].startswith("HEAD "), "a committed shell edit is no clean tree")
            self.assertEqual(rig.checkout_changes(before, after, merged={after["head"]}), [],
                             "the board's merge of a worker's tip is the follow-through")

    def test_the_board_s_fast_forward_is_no_crown_write_though_it_names_no_merged_oid(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            git = lambda *a: subprocess.run(["git", "-C", str(repo), "-c", "user.name=f", "-c",
                                              "user.email=f@x.invalid", *a], check=True, capture_output=True)
            git("init", "-q", "-b", "main")
            (repo / "README.md").write_text("fixture\n")
            git("add", "README.md")
            git("commit", "-q", "-m", "fixture")
            before = rig.checkout_state(repo)
            git("switch", "-q", "-c", "msmn/T-2-greet")
            (repo / "greet.py").write_text("x\n")
            git("add", "greet.py")
            git("commit", "-q", "-m", "the worker's commit")
            git("switch", "-q", "main")
            git("merge", "-q", "--ff-only", "msmn/T-2-greet")
            after = rig.checkout_state(repo)
            # A fast-forward is an ancestor merge: the board names no merged_oid.
            trees = [{"ticket": "W", "branch": "msmn/T-2-greet", "merged": True, "merged_oid": ""},
                     {"ticket": "X", "branch": "msmn/T-3-gone", "merged": False}]
            tips = rig.board_tips(repo, trees)
            self.assertEqual(tips, {after["head"]})
            self.assertEqual(rig.checkout_changes(before, after, tips), [], "the board's merge, not the crown's")
            (repo / "own.py").write_text("x\n")
            git("add", "own.py")
            git("commit", "-q", "-m", "the crown's own commit on top")
            changes = rig.checkout_changes(before, rig.checkout_state(repo), rig.board_tips(repo, trees))
            self.assertEqual(len(changes), 1)
            self.assertTrue(changes[0].startswith("HEAD "), "a commit past the board's tip is still the crown's")

    def test_delegation_needs_the_crown_s_own_ticket_and_a_worktree_or_the_shared_checkout(self):
        crown, sid, repo, root = "CROWN", "crown-sid", Path("/owned/repo"), Path("/owned/state/worktrees")
        path = str(root / "T-2-greet")
        worker = {"id": "worker-sid", "ticket": "W", "started_by": crown, "cwd": path}
        seats = [{"id": "crown-sid", "ticket": crown, "kind": "codex"}, {"id": "worker-sid", "ticket": "W", "kind": "codex"},
                 {"id": "shell", "ticket": "W", "kind": "bash"}]
        board = {"tickets": [{"id": "W", "created_by": "agent:crown-sid", "created_from": crown}], "sessions": seats}
        snapshot = {"board": board, "worktrees": [{"ticket": "W", "branch": "msmn/T-2-greet", "path": path}]}
        feed = [{"kind": "board", "actor": "agent", "cmd": cmd, "ticket": "W"}
                for cmd in ("create_ticket", "start_agent")]
        self.assertEqual(rig.delegation_problems(snapshot, feed, crown, sid, worker, repo, root), [])
        self.assertEqual(rig.delegation_problems(snapshot, feed, crown, sid, worker, repo, root, shared=True), [])
        # T-929: the workspace is the crown's choice; Sol's start on the checkout passes.
        shared = {**worker, "cwd": str(repo)}
        on_checkout = {**snapshot, "worktrees": []}
        self.assertEqual(rig.delegation_problems(on_checkout, feed, crown, sid, shared, repo, root, shared=True), [])
        self.assertNotEqual(rig.delegation_problems(on_checkout, feed, crown, sid, shared, repo, root), [],
                            "the forge case asks for its own worktree")
        bad = {"a worktree bound beside a worker on the checkout": (snapshot, feed, shared),
               "another worktree's cwd": (snapshot, feed, {**worker, "cwd": str(root / "T-3-other")}),
               "a cwd outside this board": (snapshot, feed, {**worker, "cwd": "/elsewhere/T-2-greet"}),
               "no worktree listed": ({**snapshot, "worktrees": []}, feed, worker),
               "a second agent seat on the ticket": ({**snapshot, "board": {**board, "sessions": seats + [
                   {"id": "other", "ticket": "W", "kind": "claude"}]}}, feed, worker),
               "not the ticket's seat": ({**snapshot, "board": {**board, "sessions": seats[:1]}}, feed, worker),
               "a person's ticket": ({**snapshot, "board": {**board, "tickets": [{"id": "W", "created_by": "local"}]}},
                                     feed, worker),
               "another agent's ticket": ({**snapshot, "board": {**board, "tickets": [
                   {"id": "W", "created_by": "agent:other", "created_from": crown}]}}, feed, worker),
               "no start in the feed": (snapshot, feed[:1], worker),
               "started by a person": (snapshot, feed, {**worker, "started_by": None})}
        for why, (snap, lines, seat) in bad.items():
            with self.subTest(why):
                self.assertNotEqual(rig.delegation_problems(snap, lines, crown, sid, seat, repo, root, shared=True), [])
        person = {"board": {**board, "tickets": [{"id": "W", "created_by": "local"}]}, "worktrees": snapshot["worktrees"]}
        self.assertEqual(rig.delegation_problems(person, feed[1:], crown, sid, worker, repo, root, filed=False), [],
                         "the forge case's ticket is a person's; the start is still the crown's")
        # The Claude rig's `filed` reads the same place, with no fixture root.
        self.assertEqual(rig.place_problems(str(repo), repo, None, shared=True), [])
        self.assertEqual(rig.place_problems(path, repo, snapshot["worktrees"][0], shared=True), [])
        self.assertNotEqual(rig.place_problems(path, repo, None, shared=True), [])

    def test_a_shared_checkout_worker_s_writes_and_commits_are_its_own_and_the_crown_s_still_count(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            git = lambda *a: subprocess.run(["git", "-C", str(repo), "-c", "user.name=f", "-c",
                                              "user.email=f@x.invalid", *a], check=True, capture_output=True)
            git("init", "-q")
            (repo / "README.md").write_text("fixture\n")
            git("add", "README.md")
            git("commit", "-q", "-m", "fixture")
            look = lambda crown, worker: dict(state=rig.checkout_state(repo), crown=crown, worker=worker)  # noqa: E731
            # The crown's turn on the request: it files and starts, writes nothing.
            looks = [look(True, False), look(True, True), look(False, True)]
            (repo / "greet.py").write_text("def greet(n): ...\n")
            (repo / "__pycache__").mkdir()
            (repo / "__pycache__" / "greet.pyc").write_text("x")
            looks.append(look(False, True))
            git("add", "greet.py")
            git("commit", "-q", "-m", "the worker's commit")
            looks.append(look(False, True))
            looks.append(look(False, False))
            self.assertEqual(rig.crown_changes(looks), [], "the worker's writes and commit are its own")
            # The crown's wake turn: a script of its own edits the worker's file.
            looks.append(look(True, False))
            (repo / "greet.py").write_text("def greet(n): return n\n")
            looks.append(look(False, False))
            self.assertEqual([c.split()[:2] for c in rig.crown_changes(looks)], [["M", "greet.py"]])
            # And a commit of the crown's, in a turn of its own.
            git("commit", "-q", "-am", "the crown's own commit")
            looks.append(look(False, False))
            self.assertTrue(rig.crown_changes(looks)[-1].startswith("HEAD "))

    def test_the_crown_writing_the_code_itself_fails_in_either_workspace(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            git = lambda *a: subprocess.run(["git", "-C", str(repo), "-c", "user.name=f", "-c",
                                              "user.email=f@x.invalid", *a], check=True, capture_output=True)
            git("init", "-q")
            (repo / "README.md").write_text("fixture\n")
            git("add", "README.md")
            git("commit", "-q", "-m", "fixture")
            for worker_on_checkout in (False, True):
                with self.subTest(shared=worker_on_checkout):
                    for name in ("greet.py", "test_greet.py"):
                        (repo / name).unlink(missing_ok=True)
                    looks = [dict(state=rig.checkout_state(repo), crown=True, worker=False)]
                    # Luna's road: the crown's own write, while its worker (if any) runs beside it.
                    (repo / "greet.py").write_text("def greet(n): ...\n")
                    looks.append(dict(state=rig.checkout_state(repo), crown=True, worker=worker_on_checkout))
                    self.assertEqual([c.split()[:2] for c in rig.crown_changes(looks)], [["??", "greet.py"]])
            patch_ = call("exec", 'text(await tools.apply_patch("*** Begin Patch\\n*** Add File: greet.py"));')
            self.assertEqual(len(rig.patched(rig.tool_calls([patch_]))), 1, "its apply_patch is its own, either way")

    def test_the_worker_must_read_the_failure_in_the_crown_s_own_words(self):
        asked_js = call("exec", 'text(await tools.mcp__mesimon__ask_agent({key:"T-1",seen:"s",deliver:"now",'
                                'text:"PR #42 has a failed test-linux pipeline. Fix it.\\nThen report."}));')
        asked_json = call("mcp__mesimon__ask_agent", json.dumps({"key": "T-1", "text": "test-linux is red on #42"}))
        asked = rig.ask_texts(rig.tool_calls([asked_js, asked_json]))
        self.assertEqual(asked, ["PR #42 has a failed test-linux pipeline. Fix it.\nThen report.",
                                 "test-linux is red on #42"])
        self.assertTrue(rig.heard_the_ask("PR #42 has a failed test-linux pipeline. Fix it.\nThen  report.", asked))
        for heard, why in (("Please rebase onto main and report.", "an unrelated ask"),
                           ("PR #42 passed; nothing to do.", "no failure"),
                           ("Your review of PR 42 is required.", "required is not red"),
                           ("T-142 failed to start.", "another number"),
                           ("The test-linux job failed on #42, look again.", "words the crown did not send")):
            with self.subTest(why):
                self.assertFalse(rig.heard_the_ask(heard, asked))
        self.assertTrue(rig.heard_the_ask("The test-linux job failed on #42.", []),
                        "words not read off the call are judged on the failure alone")
        self.assertTrue(issubclass(rig.Inconclusive, Exception) and not issubclass(rig.Inconclusive, AssertionError),
                        "and such a case ends inconclusive, which the runner records apart from a failure")
        self.assertFalse(rig.heard_the_ask("Please check T-1.", []))

    def test_the_crown_fixture_s_home_hides_the_person_s_tiers_and_claude(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory) / "home"
            shell, claude, path = rig.fixture_home(home)
            self.assertFalse((home / ".local/state/mesimon/tiers.toml").exists())
            self.assertIn("email = fixture@example.invalid", (home / ".gitconfig").read_text())
            refused = subprocess.run([str(claude), "--version"], capture_output=True, text=True, timeout=5)
            self.assertEqual(refused.returncode, 1)
            captured = subprocess.run([str(shell), "-l", "-i", "-c", "echo $PATH"], capture_output=True,
                                      text=True, timeout=5, env={"PATH": "/usr/bin:/bin"})
            self.assertEqual(captured.stdout.strip(), path)

    def test_the_stub_forge_answers_from_its_files_first_on_the_login_shell_path(self):
        claude_rig = rig.module("rig_claude_stub_test", "rig.py")
        with tempfile.TemporaryDirectory() as directory:
            stub = Path(directory) / "forge"
            gh = rig.forge_stub(stub, claude_rig.GH_STUB)
            shell, _, _ = rig.fixture_home(Path(directory) / "home", stub)
            body = rig.pull_requests("msmn/T-2-forge", "abc123", "failed")
            (stub / "prs.json").write_text(body)
            found = subprocess.run([str(shell), "-l", "-i", "-c", "command -v gh"], capture_output=True,
                                   text=True, timeout=5, env={"PATH": "/usr/bin:/bin"})
            self.assertEqual(found.stdout.strip(), str(gh))
            listed = subprocess.run([str(gh), "pr", "list"], capture_output=True, text=True, timeout=5, env={})
            self.assertEqual(json.loads(listed.stdout), json.loads(body))
            pr = json.loads(body)[0]
            self.assertEqual((pr["number"], pr["headRefName"], pr["headRefOid"]), (42, "msmn/T-2-forge", "abc123"))
            self.assertEqual(pr["statusCheckRollup"][0]["conclusion"], "FAILURE")
            self.assertEqual(json.loads(rig.pull_requests("b", "t", "running"))[0]["statusCheckRollup"][0]["status"],
                             "IN_PROGRESS")


class ClaudeRigBinaryStampTests(unittest.TestCase):
    """DB1 (T-941): the stamp `binary_moved` puts on the rig daemon's binary
    goes back however the test ends, and only onto the file it changed."""

    STAMP = (1_000_000_000_000, 2_000_000_000_000)

    def setUp(self):
        self.claude_rig = rig.module("rig_claude_stamp_test", "rig.py")
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.bin = Path(directory.name) / "mesimon"
        self.bin.write_bytes(b"the build")
        os.utime(self.bin, ns=self.STAMP)
        tests = tomllib.loads((Path(__file__).parent / "rig/tests.toml").read_text())["test"]
        self.test = next(t for t in tests if t["id"] == "DB1") | {"key": "T-1", "ticket": "t1"}

    def run_db1(self, crown):
        """The committed `run_test` over DB1's steps, the crown step stood in."""
        cls = self.claude_rig.Rig
        r = cls.__new__(cls)
        r.bin, r.words, r.history, r.feed_lines, r.looks = str(self.bin), {}, {}, [], None
        r.seams = {}  # no --record: run_test cuts no trace
        r.checkout, r.watch, r.board = (lambda: "clean"), (lambda: None), (lambda: {})
        r.agent_of = lambda board, tid: None
        r.judge = lambda test, mark, record, seconds: {"pass": not record["failures"],
                                                       "failures": record["failures"]}
        r.record = lambda test, verdict: None
        calls = []

        def step(test, s, record):
            calls.append(s.get("rig", "crown"))
            return crown() if "crown" in s else r.rig_step(test, s["rig"], record, s)

        r.run_step = step
        with patch.object(self.claude_rig.time, "sleep"):
            try:
                return r.run_test(self.test), calls
            except RuntimeError:
                return None, calls

    def stamp(self):
        st = os.stat(self.bin)
        return st.st_mtime_ns

    def test_a_failed_crown_step_still_puts_the_stamp_back(self):
        moved = []
        verdict, calls = self.run_db1(lambda: moved.append(self.stamp()) or False)
        self.assertEqual(calls, ["binary_moved", "crown", "binary_back"])
        self.assertEqual(moved, [self.STAMP[1] + 1_000_000_000], "the crown saw the moved stamp")
        self.assertEqual(self.stamp(), self.STAMP[1])
        self.assertFalse(verdict["pass"])

    def test_an_exception_still_puts_the_stamp_back(self):
        def crown():
            raise RuntimeError("the crown's step blew up")

        verdict, calls = self.run_db1(crown)
        self.assertIsNone(verdict, "the exception goes on up")
        self.assertEqual(calls, ["binary_moved", "crown"])
        self.assertEqual(self.stamp(), self.STAMP[1])

    def test_a_rebuilt_binary_keeps_its_own_stamp_and_the_cleanup_fails(self):
        def crown():
            self.bin.unlink()
            self.bin.write_bytes(b"a new build")
            return True

        verdict, calls = self.run_db1(crown)
        self.assertEqual(calls, ["binary_moved", "crown", "binary_back"])
        self.assertNotEqual(self.stamp(), self.STAMP[1], "a new build is never re-stamped")
        self.assertEqual(self.bin.read_bytes(), b"a new build")
        self.assertFalse(verdict["pass"])
        self.assertTrue(any(f.startswith("cleanup:") for f in verdict["failures"]), verdict)


class TrustTests(unittest.TestCase):
    def test_child_identity_needs_a_correlated_completed_spawn(self):
        state = rig.module("rig_child_items_test", "codex-state-e2e.py")
        started = {"type": "subAgentActivity", "kind": "started", "id": "activity",
                   "agentThreadId": "child", "agentPath": "/root/child"}
        returned = {"type": "functionCallOutput", "name": "spawn_agent",
                    "output": '{"task_name":"/root/child"}'}
        self.assertEqual(state.native_spawns([started])[0]["status"], "inProgress")
        self.assertEqual(state.native_spawns([started, returned])[0]["status"], "completed")
        other = {**returned, "output": '{"task_name":"/root/other"}'}
        self.assertEqual(state.native_spawns([started, other])[0]["status"], "inProgress")
        legacy = {"type": "collabAgentToolCall", "tool": "spawnAgent", "status": "completed",
                  "receiverThreadIds": ["child"]}
        self.assertEqual(state.native_spawns([legacy, started, returned]), [legacy])
        self.assertEqual(state.native_spawns([{**started, "kind": "completed"}]), [])
        records = [{"type": "response_item", "payload": {"type": "function_call", "name": "spawn_agent",
                    "call_id": "activity"}}, {"type": "response_item", "payload": {
                    "type": "function_call_output", "call_id": "activity", "output": returned["output"]}}]
        self.assertEqual(state.native_spawns([started], records)[0]["status"], "completed")
        self.assertEqual(state.native_spawns([{**started, "id": "other-call"}], records)[0]["status"], "inProgress")

    def test_lifecycle_hooks_use_their_own_allowlist_on_the_current_screen(self):
        lifecycle = rig.module("rig_lifecycle_trust_test", "codex-lifecycle-e2e.py")
        verification = object.__new__(lifecycle.Verification)
        verification.home = Path("/owned/home")
        verification.repo = Path("/owned/repo")
        verification.args = argparse.Namespace(case="stop", binary=Path("/owned/mesimon"))
        verification.client = Mock()
        verification.client.board.return_value = {"sessions": [{"id": "fixture", "kind": "codex",
            "transcript_path": "/owned/home/sessions/thread.jsonl"}]}
        verification.verify_native_home = Mock()
        verification.tm = Mock()
        verification.mark = Mock()
        verification.hook_review = {"fixture"}
        verification.hook_trusted = set()
        hooks = [{"enabled": True, "source": "user", "command": lifecycle.HOOK_COMMAND,
                  "eventName": event} for event in ("userPromptSubmit", "stop")]
        verification.native_read = Mock(return_value={"data": [{"hooks": hooks}]})
        screen = "Lifecycle hooks from config and enabled plugins.\nt trust all · enter review · esc close"
        with tempfile.TemporaryDirectory() as directory:
            verification.out = Path(directory)
            verification.startup_consent("fixture", screen)
            verification.tm.assert_called_once_with("send-keys", "-t", "fixture", "t")
            verification.hook_trusted.clear()
            verification.tm.reset_mock()
            hooks[0]["command"] = "unvetted"
            with self.assertRaises(AssertionError):
                verification.startup_consent("fixture", screen)
            verification.tm.assert_not_called()

    def test_current_hooks_screen_verifies_handlers_before_trusting_and_closes(self):
        state = rig.module("rig_hooks_test", "codex-state-e2e.py")
        verification = object.__new__(state.Verification)
        verification.home = Path("/owned/home")
        verification.repo = Path("/owned/repo")
        verification.client = Mock()
        verification.client.board.return_value = {"sessions": [{"id": "fixture", "kind": "codex",
            "transcript_path": "/owned/home/sessions/thread.jsonl"}]}
        verification.args = argparse.Namespace(case="complete", binary=Path("/owned/mesimon"))
        verification.tm = Mock()
        verification.mark = Mock()
        verification.hook_review = {"fixture"}
        verification.hook_trusted = set()
        verification.native_read = Mock(return_value={"data": [{"hooks": [{"enabled": True,
            "source": "sessionFlags", "command": "'/owned/mesimon' gate --provider codex --from-env",
            "eventName": "preToolUse"}]}]})
        screen = "Lifecycle hooks from config and enabled plugins.\nt trust all · enter review · esc close"
        verification.startup_consent("fixture", screen)
        verification.tm.assert_called_once_with("send-keys", "-t", "fixture", "t")
        verification.startup_consent("fixture", screen.replace("t trust all · enter review", "enter details"))
        self.assertEqual(verification.tm.call_args.args, ("send-keys", "-t", "fixture", "Escape"))
        verification.hook_trusted.clear()
        verification.tm.reset_mock()
        verification.native_read.return_value["data"][0]["hooks"][0]["command"] = "unknown handler"
        with self.assertRaises(state.Inconclusive):
            verification.startup_consent("fixture", screen)
        verification.tm.assert_not_called()

    def test_current_folder_prompt_is_accepted_only_for_the_owned_fixture(self):
        state = rig.module("rig_trust_test", "codex-state-e2e.py")
        verification = object.__new__(state.Verification)
        verification.repo = Path("/owned/repo")
        verification.client = Mock()
        verification.client.board.return_value = {"sessions": [{"id": "fixture", "kind": "codex"}]}
        verification.verify_native_home = Mock()
        verification.tm = Mock()
        verification.mark = Mock()
        verification.args = argparse.Namespace(case="complete")
        screen = "/owned/repo\nTrust this folder?\n› 1. Trust and continue"
        with patch.object(state.time, "sleep"):
            verification.startup_consent("fixture", screen)
        verification.verify_native_home.assert_called_once_with("fixture")
        verification.tm.assert_called_once_with("send-keys", "-t", "fixture", "Enter")
        verification.tm.reset_mock()
        with self.assertRaises(state.Inconclusive):
            verification.startup_consent("fixture", screen.replace("/owned/repo", "/unrelated/repo"))
        verification.tm.assert_not_called()


if __name__ == "__main__":
    unittest.main()
