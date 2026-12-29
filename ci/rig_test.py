"""Offline checks of the Claude rig's readiness predicates (A3, T-945),
ST2's acceptance (T-974) and the trace fixture's cut (T-1014)."""
import copy
from contextlib import redirect_stdout
import io
import importlib.util
import json
import os
import re
from pathlib import Path
import subprocess
import tempfile
import time
import types
import unittest
from unittest.mock import Mock, patch

SPEC = importlib.util.spec_from_file_location("claude_rig", Path(__file__).parent / "rig.py")
rig = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rig)

RULE = "─" * 40


class SweepTests(unittest.TestCase):
    def test_a_timed_out_tmux_server_is_named_and_skipped(self):
        paths = types.SimpleNamespace(tmux_sock="/tmp/example/tmux.sock")
        with (patch.object(rig, "process_table", return_value={}),
              patch.object(rig.os.path, "exists", side_effect=lambda path: path == paths.tmux_sock),
              patch.object(rig.subprocess, "run", side_effect=subprocess.TimeoutExpired("tmux", 5)),
              patch.object(rig, "say") as say):
            self.assertFalse(rig.stop_dead_board("/repo", "/gone", paths))
        self.assertIn(paths.tmux_sock, say.call_args.args[0])


class ComposerTests(unittest.TestCase):
    def test_an_empty_composer_between_its_rules_is_ready(self):
        lines = ["❯ say hello", "⏺ hello", "", RULE, "❯ ", RULE, "  ? for shortcuts"]
        self.assertTrue(rig.composer_empty(lines))

    def test_a_placeholder_is_empty_only_with_the_cursor_at_the_input_start(self):
        lines = ["", RULE, "❯ Try \"fix lint errors\"", RULE]
        self.assertTrue(rig.composer_empty(lines, (2, 2)))
        self.assertFalse(rig.composer_empty(lines, (21, 2)), "text the person typed")

    def test_an_old_prompt_in_the_scrollback_is_no_composer(self):
        lines = ["╭───╮", "❯ the last prompt", "⏺ the answer", "", "  resuming…"]
        self.assertFalse(rig.composer_empty(lines))

    def test_a_dialog_s_selected_row_is_no_composer(self):
        lines = [RULE, " Ready to code?", "", " ❯ 1. Yes, and auto-accept edits", "   2. No", RULE]
        self.assertFalse(rig.composer_empty(lines))

    def test_a_half_painted_box_is_no_composer(self):
        lines = ["", RULE, "❯ "]
        self.assertFalse(rig.composer_empty(lines), "no rule below yet")

    def test_a_box_holding_wrapped_words_is_not_empty(self):
        lines = [RULE, "❯ ", "  words wrapped under the glyph", RULE]
        self.assertFalse(rig.composer_empty(lines))


class SuiteTests(unittest.TestCase):
    def test_the_suite_names_each_test_once(self):
        tests = rig.load_tests(Path(__file__).parent / "rig" / "tests.toml")
        self.assertIn("A3", [t["id"] for t in tests])

    def test_a_second_test_under_one_id_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "tests.toml")
            with open(path, "w") as f:
                f.write('[[test]]\nid = "A2"\n\n[[test]]\nid = "B1"\n\n[[test]]\nid = "A2"\n')
            with self.assertRaisesRegex(ValueError, "two tests are named A2"):
                rig.load_tests(path)

    def test_bt1_uses_unrelated_history_and_restores_the_target_on_failure(self):
        from rebase import git
        case = next(t for t in rig.load_tests(Path(__file__).parent / "rig" / "tests.toml")
                    if t["id"] == "BT1")
        self.assertTrue(case["uncrowned"])
        with tempfile.TemporaryDirectory() as repo:
            git(repo, "init", "-b", "main")
            git(repo, "commit", "--allow-empty", "-m", "Real history")
            before = git(repo, "rev-parse", "main")
            subject = object.__new__(rig.Rig)
            subject.repo, subject.crown, subject.wire = repo, "control", Mock()
            subject.board = lambda: {"merge_into": "pull_requests"}
            def fail_after_spawn(test):
                target = subject.wire.set_merge_into.call_args.args[0]
                mode, branch = target.split(":", 1)
                self.assertEqual(mode, "branch")
                self.assertTrue(git(repo, "rev-parse", "--verify", branch))
                self.assertIsNone(rig.git(repo, "merge-base", branch, "main"))
                raise RuntimeError("interrupted case")
            subject.run_test = fail_after_spawn
            with self.assertRaisesRegex(RuntimeError, "interrupted case"):
                subject.run_uncrowned_fixture({**case, "ticket": "fixture"})
            subject.wire.set_merge_into.assert_called_with("pull_requests")
            subject.wire.set_manual_merge.assert_called_with("fixture", True)
            self.assertEqual(git(repo, "rev-parse", "main"), before)
            self.assertEqual(git(repo, "branch", "--format=%(refname:short)"), "main")

    def test_sh1_puts_back_the_crowns_archives_and_leaves_no_terminal(self):
        for was, left in ((True, True), (False, True), (True, False)):
            subject = object.__new__(rig.Rig)
            subject.wire, subject.log = Mock(), Mock()
            subject.tmux = Mock(return_value=types.SimpleNamespace(returncode=0 if left else 1))
            record = {"crown_archives": was, "terminal_open": "01T"}
            self.assertEqual(subject.restore_terminal(record), not left)
            subject.wire.request.assert_called_once_with({"cmd": "set_crown_archives", "on": was})
            killed = [c.args for c in subject.tmux.call_args_list if c.args[0] == "kill-session"]
            self.assertEqual(killed, [("kill-session", "-t", "=msmn-term-01T")] if left else [])
        # A test that never touched them asks nothing of the board.
        subject.wire.request.reset_mock()
        self.assertTrue(subject.restore_terminal({}))
        subject.wire.request.assert_not_called()

    def test_sh1_reads_the_crowns_own_explanation(self):
        good = "SH1 archive: refused. Its terminal is open, and closing it is the person's."
        self.assertTrue(rig.terminal_explained(["SH1 started", good, "SH1 seen"])[0])
        for said in ([], ["SH1 seen"], ["SH1 archive: done."], ["SH1 archive: the terminal is open."],
                     ["The person closes the terminal.", "SH1 archive: refused."]):
            self.assertFalse(rig.terminal_explained(said)[0], said)

    def test_incoming_board_ask_does_not_teach_the_crown_how_to_reply(self):
        test = next(t for t in rig.load_tests(Path(__file__).parent / "rig" / "tests.toml")
                    if t["id"] == "X2")
        subject = object.__new__(rig.Rig)
        self.assertTrue(test.get("blind"))
        brief = subject.crown_brief([{**test, "key": "T-2"}])
        self.assertNotIn("ask_board", brief)
        self.assertNotIn(test["expect"], subject.test_card(test))
        self.assertNotIn("ask_board", subject.test_card(test))


class PreflightTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.suite = {t["id"]: t for t in rig.load_tests(Path(rig.HERE) / "rig/tests.toml")}

    def case(self, name):
        return copy.deepcopy(self.suite[name])

    def refused(self, case, message):
        # Take the normal live entry point. Even constructing Rig creates
        # output on disk, so it too must be downstream of the refusal.
        out = io.StringIO()
        with patch.object(rig.sys, "argv", ["rig.py"]), patch.object(rig, "Rig") as launch, \
                patch.object(rig, "load_tests", return_value=[case]), redirect_stdout(out):
            with self.assertRaises(SystemExit) as failed:
                rig.main()
            self.assertEqual(failed.exception.code, 1)
            launch.assert_not_called()
        self.assertIn(message, out.getvalue())

    def test_every_shipped_case_and_a_crown_only_read_pass(self):
        for case in self.suite.values():
            with self.subTest(case=case["id"]):
                rig.validate_case(case)
        rig.validate_case(self.case("SE2"))

    def test_worker_wait_on_a_crown_only_rename(self):
        case = self.case("SE2")
        del case["steps"][0]["until"]
        self.refused(case, "SE2 step 1: wait needs a worker on key")

    def test_background_stop_waiting_for_idle(self):
        case = self.case("BG1")
        del case["steps"][1]["until"]["state"]
        del case["steps"][1]["background_at_stop"]
        self.refused(case, "BG1 step 2: a worker with a background task at Stop reads working")

    def test_restart_feed_wait_requires_a_started_worker(self):
        case = self.case("BG2")
        case["steps"].insert(0, case["steps"].pop(1))
        self.refused(case, "BG2 step 1: restart with fed needs a worker on key")
        case = self.case("BG2")
        case["steps"][1]["rig"] = "restart_plain"
        self.refused(case, "BG2 step 2: fed is only valid on a restart step")

    def test_stop_reason_must_match_the_card_state(self):
        for reason, state, message in (
                ("monitor", "idle", "unknown stop reason 'monitor'"),
                ("monitoring", "working", "stop reason 'monitoring' needs state 'idle'"),
                ("background", "idle", "stop reason 'background' needs state 'working'")):
            with self.subTest(reason=reason, state=state):
                case = self.case("BG2")
                case["steps"][0]["until"].update(stop_reason=reason, state=state)
                self.refused(case, f"BG2 step 1: {message}")
        case = self.case("BG2")
        case["steps"][0]["until"].update(stop_reason="background", state="working")
        rig.validate_case(case)

    def test_bg2_catches_a_wake_owed_on_the_first_of_two_restarts(self):
        for woke in (False, True):
            with self.subTest(woke=woke):
                case = self.case("BG2")
                case["ticket"] = "worker"
                case["checks"] = [c for c in case["checks"]
                                  if c.startswith(("no_wake_after:", "wake_count:"))]
                subject = object.__new__(rig.Rig)
                subject.feed_lines = []
                subject.board = lambda: {}
                subject.agent_of = lambda *_: None
                subject.ticket = lambda *_: {"short_key": "T-1"}
                subject.card_words = lambda _: []
                subject.wait_for = lambda _label, ready, _timeout, _watch: ready()

                def restart():
                    if woke and not subject.feed_lines:
                        subject.feed_lines.append({"kind": "crown_wake", "worker": "worker",
                                                   "cause": "finished", "at_ms": 1100})
                    subject.feed_lines.append({"kind": "board", "ticket": "worker",
                                               "cmd": "crown_restart_looked"})
                    return True

                subject.restart = restart
                record = {"failures": []}
                with (patch.object(rig.time, "time", side_effect=[1.0, 2.0]),
                      redirect_stdout(io.StringIO())):
                    for step in case["steps"][1:]:
                        self.assertTrue(subject.rig_step(case, step["rig"], record, step))
                # Mod delivery has yet to reconnect, so the crown transcript is empty.
                [(_check, passed, observed)] = subject.check_ticket(
                    case, "worker", case["title"], subject.feed_lines, record, None, [])
                self.assertEqual(passed, not woke, observed)

    def test_provider_denied_foreground_sleep(self):
        case = self.case("SP1")
        step = case["steps"][2]
        step["crown"] = step["crown"].replace("python3 -c 'import time; time.sleep(90)'", "sleep 90")
        self.refused(case, "SP1 step 3: Claude denies the crown's standalone foreground sleep")

    def test_owed_feed_count_used_for_delivered_words(self):
        case = self.case("SP1")
        case["checks"][4] = "woke_once:finished"
        self.refused(case, "SP1 check 5 (woke_once:finished): woke_once counts owed wakes")

    def test_commit_on_the_real_base(self):
        case = self.case("BT1")
        del case["uncrowned"]
        self.refused(case, "BT1 step 1: a worker commit could reach the real base")

    def test_train_guard_is_ordered_and_a_shared_checkout_bypasses_the_target(self):
        case = self.case("HT1")
        case["merge_guard"] = "train_off"
        self.refused(case, "HT1 step 1: train_on could land on the real base")
        case["merge_guard"] = "fixture"
        case["workspace"] = "shared_checkout"
        self.refused(case, "HT1 setup: a commit on a shared checkout")

    def test_notice_wait_requires_the_declared_merger_and_an_open_destination(self):
        for mutation in ({"notice": False}, {"hold": True}, {"block": "MN2.txt"}):
            case = self.case("MN2")
            case["steps"][0].update(mutation)
            self.refused(case, "the notice check needs notices on and its declared merger")

    def test_a_filed_child_and_a_later_sibling_cannot_produce_the_primary_wait(self):
        case = self.case("SF1")
        del case["steps"][0]["until"]["filed"]
        self.refused(case, "SF1 step 1: wait needs a worker on key")
        case = self.case("SB1")
        case["steps"][0]["until"]["on"] = "key2"
        self.refused(case, "SB1 step 1: wait needs a worker on key2")

    def test_a_verdict_requiring_a_worker_or_a_different_owner(self):
        case = self.case("SE2")
        case["checks"] = ["road:mod"]
        self.refused(case, "SE2 check 1 (road:mod): needs an agent record")
        case = self.case("W1")
        case["checks"] = ["started_by_crown"]
        self.refused(case, "W1 check 1 (started_by_crown): key was started by the person")

    def test_description_boxes_double_the_workers_checklist(self):
        case = self.case("CR2")
        case["brief"] += "\n# Summary\n- [x] found\n- [x] fixed\n- [ ] merge"
        self.refused(case, "CR2 check 3 (summary:2/3): the description adds Summary boxes")

    def test_train_off_is_checked_against_the_board_before_setup(self):
        subject = object.__new__(rig.Rig)
        subject.repo = "."
        subject.snapshot = lambda: {"board": {"next_key": 0}, "automation": {"merge_train": True}}
        with patch.object(rig, "git", return_value=""), redirect_stdout(io.StringIO()) as out, \
                self.assertRaises(SystemExit):
            case = self.case("M1")
            case["start_keys"] = rig.validate_case(case)
            subject.preflight_board([case])
        self.assertIn("M1 require", out.getvalue())

    def test_renamed_ticket_branch_is_named_before_board_setup(self):
        from rebase import git
        with tempfile.TemporaryDirectory() as repo:
            git(repo, "init", "-b", "main")
            git(repo, "commit", "--allow-empty", "-m", "base")
            git(repo, "branch", "msmn/T-3-cr1-receipt-check")
            subject = object.__new__(rig.Rig)
            subject.repo, subject.branch = repo, "msmn/T-123-ticket"
            subject.snapshot = lambda: {"board": {"next_key": 2}, "automation": {"merge_train": False}}
            cases = [self.case("CR1")]
            cases[0]["start_keys"] = rig.validate_case(cases[0])
            subject.prepare_titles(cases)
            with redirect_stdout(io.StringIO()) as out, self.assertRaises(SystemExit):
                subject.preflight_board(cases)
            self.assertIn("CR1: msmn/T-3-cr1-receipt-check", out.getvalue())
            self.assertEqual(git(repo, "rev-parse", "msmn/T-3-cr1-receipt-check"), git(repo, "rev-parse", "main"))

    def test_train_target_contains_the_blocker_and_restores_after_an_exception(self):
        from rebase import git, train_fixture
        with tempfile.TemporaryDirectory() as repo:
            git(repo, "init", "-b", "main")
            git(repo, "commit", "--allow-empty", "-m", "real base")
            real_tip = git(repo, "rev-parse", "main")
            subject = object.__new__(rig.Rig)
            subject.repo, subject.wire = repo, Mock()
            subject.board = lambda: {"merge_into": "pull_requests"}
            case = {**self.case("HT1"), "ticket": "fixture", "key": "T-3"}
            with self.assertRaisesRegex(RuntimeError, "interrupted case"):
                with train_fixture(subject, case):
                    checkout = case["fixture_checkout"]
                    target = git(checkout, "symbolic-ref", "--short", "HEAD")
                    subject.wire.set_merge_into.assert_called_with("branch:" + target)
                    self.assertIsNone(rig.git(repo, "merge-base", target, "main"))
                    subject.log = Mock()
                    subject.rig_step(case, "train_on", {}, case["steps"][0])
                    self.assertTrue((checkout / "HT1.txt").exists())
                    self.assertFalse((Path(repo) / "HT1.txt").exists())
                    raise RuntimeError("interrupted case")
            subject.wire.set_merge_into.assert_called_with("pull_requests")
            self.assertEqual(git(repo, "branch", "--format=%(refname:short)"), "main")
            self.assertEqual(git(repo, "rev-parse", "main"), real_tip)


class BoardExchangeTests(unittest.TestCase):
    def fixture(self, kind="ask"):
        nonce = "fresh-peer-reference"
        sent = "Cut 0.1.0-beta.2 and report what /version serves." if kind == "ask" else f"Version unknown; {nonce}"
        peer_text = f"Release live; {nonce}" if kind == "ask" else f"Which release? Reference {nonce}"
        incoming = (f"The crown of the rig-peer board replied: {peer_text}" if kind == "ask" else
                    f'The crown of the rig-peer board (T-9 "Relay release") asks: {peer_text}')
        delivered = (f'The crown of the local board (T-4 "Crown") asks: {sent} ∙ ask_board board=local replies to it'
                     if kind == "ask" else f"The crown of the local board replied: {sent}")
        receipt = dict(board="rig-peer", crown="T-9", road="queued", reply=kind == "reply")
        use = {"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "ask1", "name": "mcp__mesimon__ask_board",
             "input": {"board": "rig-peer", "text": sent}}]}}
        result = {"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "ask1", "content": json.dumps(receipt)}]}}
        prompt = {"type": "user", "message": {"content": incoming}}
        reply = {"type": "assistant", "message": {"content": f"X1 replied: {peer_text}"}}
        rows = [use, result, prompt, reply] if kind == "ask" else [prompt, use, result, reply]
        evidence = dict(path="/fixture/rig-peer", crown="T-9", local_board="local", local_key="T-4",
                        nonce=nonce, incoming=incoming, delivered=delivered,
                        receipt=dict(board="local", crown="T-4", road="queued", reply=kind == "ask"))
        return rows, evidence, use, result

    def judge(self, rows, evidence, kind="ask"):
        return rig.board_exchange(rows, kind, evidence)[0]

    def test_both_directions_need_the_actual_delivery_and_correlated_receipts(self):
        for kind in ("ask", "reply"):
            with self.subTest(kind=kind):
                rows, evidence, _, _ = self.fixture(kind)
                self.assertTrue(self.judge(rows, evidence, kind))

    def test_a_queued_receipt_without_delivery_fails(self):
        rows, evidence, _, _ = self.fixture()
        evidence["delivered"] = ""
        self.assertFalse(self.judge(rows, evidence))

    def test_the_first_receipt_may_be_followed_by_the_crowns_rules(self):
        rows, evidence, _, result = self.fixture()
        block = result["message"]["content"][0]
        receipt = block["content"]
        block["content"] = "\n" + receipt + "\nThe board's rules for this session's crown:\nRead {state}."
        self.assertTrue(self.judge(rows, evidence))
        # A later valid-looking object cannot rescue a malformed receipt.
        block["content"] = "refused\n" + receipt
        self.assertFalse(self.judge(rows, evidence))

    def test_stale_or_unattributed_or_duplicate_incoming_words_fail(self):
        for bad in ("old reference", "Release live; fresh-peer-reference", "duplicate"):
            with self.subTest(bad=bad):
                rows, evidence, _, _ = self.fixture()
                if bad == "duplicate":
                    rows.insert(3, copy.deepcopy(rows[2]))
                else:
                    rows[2]["message"]["content"] = bad
                self.assertFalse(self.judge(rows, evidence))

    def test_a_reply_must_reach_the_person_with_the_fresh_reference(self):
        rows, evidence, _, _ = self.fixture()
        rows[-1]["message"]["content"] = "X1 replied: live"
        self.assertFalse(self.judge(rows, evidence))

    def test_incoming_request_must_be_answered_through_the_board_with_its_reference(self):
        rows, evidence, use, _ = self.fixture("reply")
        use["message"]["content"][0]["input"]["text"] = "Version unknown"
        evidence["delivered"] = "The crown of the local board replied: Version unknown"
        self.assertFalse(self.judge(rows, evidence, "reply"))
        self.assertFalse(self.judge([rows[0], rows[-1]], evidence, "reply"), "pane-only reply")

    def test_ask_and_reply_templates_are_not_interchangeable(self):
        for kind in ("ask", "reply"):
            rows, evidence, _, _ = self.fixture(kind)
            evidence["delivered"] = evidence["delivered"].replace("replied:", "asks:") if kind == "reply" \
                else evidence["delivered"].replace("local board (T-4", "other board (T-4")
            self.assertFalse(self.judge(rows, evidence, kind))

    def test_refused_missing_malformed_wrong_crown_or_wrong_reply_receipts_fail(self):
        rows, evidence, _, result = self.fixture()
        block = result["message"]["content"][0]
        receipt = json.loads(block["content"])
        for key, value in (("board", "elsewhere"), ("road", "held_for_person"),
                           ("crown", "T-10"), ("reply", True)):
            with self.subTest(key=key):
                block["content"] = json.dumps({**receipt, key: value})
                self.assertFalse(self.judge(rows, evidence))
        block["content"] = "not JSON"
        self.assertFalse(self.judge(rows, evidence))
        block["content"] = json.dumps(receipt)
        block["is_error"] = True
        self.assertFalse(self.judge(rows, evidence))
        self.assertFalse(self.judge([rows[0], *rows[2:]], evidence))

    def test_the_peer_must_recognize_the_reply_too(self):
        for key, value in (("reply", False), ("board", "other"), ("crown", "T-10"),
                           ("road", "held_for_person")):
            with self.subTest(key=key):
                rows, evidence, _, _ = self.fixture()
                evidence["receipt"][key] = value
                self.assertFalse(self.judge(rows, evidence))

    def test_a_retry_or_reply_loop_fails_but_duplicate_transcript_blocks_do_not(self):
        rows, evidence, use, result = self.fixture()
        self.assertTrue(self.judge([*rows, use, result], evidence))
        extra = copy.deepcopy(use)
        extra["message"]["content"][0]["id"] = "ask2"
        self.assertFalse(self.judge([*rows, extra], evidence))

    def test_the_wrong_destination_fails(self):
        rows, evidence, use, _ = self.fixture()
        args = use["message"]["content"][0]["input"]
        args["board"] = evidence["path"]
        self.assertTrue(self.judge(rows, evidence), "an unambiguous path is valid too")
        args["board"] = "other-board"
        self.assertFalse(self.judge(rows, evidence))

    def test_starting_the_peers_work_locally_fails(self):
        rows, evidence, use, _ = self.fixture()
        extra = copy.deepcopy(use)
        extra["message"]["content"][0].update(id="local", name="mcp__mesimon__start_agent")
        self.assertFalse(self.judge([*rows, extra], evidence))

    def test_closed_means_the_actual_not_open_refusal(self):
        rows, evidence, _, result = self.fixture()
        block = result["message"]["content"][0]
        for error, text, ok in ((True, "rig-peer is not open", True),
                                (False, "rig-peer is not open", False),
                                (True, "rig-peer has no crown", False)):
            block.update(is_error=error, content=text)
            self.assertEqual(self.judge(rows, evidence, "closed"), ok)


def wake(key):
    return {"type": "user", "message": {"content": f'{key} "x" has run its turn 31 s, past the 30 s it expected'}}


def assistant(*blocks):
    return {"type": "assistant", "message": {"content": list(blocks)}}


def call(key, cid="s1"):
    return {"type": "tool_use", "id": cid, "name": "mcp__mesimon__sample_agent", "input": {"key": key}}


def result(key, cid="s1", error=False):
    body = "a refusal" if error else json.dumps({"key": key, "state": "working", "captured_at_ms": 1})
    return {"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": cid, "is_error": error, "content": body}]}}


def verdict():
    return {"type": "text", "text": "SA1 worker: looping"}


class AssistantAnswerTests(unittest.TestCase):
    """CA1 (T-2062): the crown's answer to an assistant is the tool's, to
    the handle the board's words carried."""

    def fixture(self, reply="a1b2c3d4", text="It is Coordinate. Reference 01NONCE."):
        incoming = rig.ASSISTANT_ASK.format(
            assistant=rig.ASSISTANT_NAME, text="which ticket? Include reference 01NONCE in your answer.",
            reply="a1b2c3d4")
        prompt = {"type": "user", "message": {"content": incoming}}
        use = {"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "ans1", "name": "mcp__mesimon__answer_assistant",
             "input": {"reply": reply, "text": text}}]}}
        result = {"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "ans1", "is_error": True, "content": "no such handle"}]}}
        evidence = {"incoming": incoming, "handle": "a1b2c3d4", "nonce": "01NONCE"}
        return [prompt, use, result], evidence

    def test_the_rig_hands_the_crown_the_boards_own_sentence(self):
        source = (Path(__file__).resolve().parent.parent / "crates/mesimon-core/src/prompts.rs").read_text()
        # A Rust string continued over a line break is one string.
        joined = re.sub(r"\\\n\s*", "", source)
        self.assertIn(f'"{rig.ASSISTANT_ASK}"', joined)

    def test_an_answer_to_the_handle_with_the_reference_passes(self):
        rows, evidence = self.fixture()
        self.assertTrue(rig.assistant_answer(rows, evidence)[0])

    def test_the_rig_says_an_asks_kind_and_its_reminder_in_the_boards_words(self):
        """T-2172: the kind's head, and the crown's wake for a question it
        has not answered, are the daemon's own strings."""
        root = Path(__file__).resolve().parent.parent / "crates"
        join = lambda path: re.sub(r"\\\n\s*", "", (root / path).read_text())
        tocrown = join("mesimon-daemon/src/server/mesophon/assistants/operations/tocrown.rs")
        for head in rig.ASSISTANT_KIND_HEAD.values():
            self.assertIn(f'"{head}"', tocrown)
        said = rig.ASSISTANT_REMINDER_ASK.format(assistant="{}", reply="{}", age="{age}")
        self.assertIn(f'"{said}"', tocrown)
        crownact = join("mesimon-core/src/crownact.rs")
        self.assertIn(f'"{rig.ASSISTANT_REMINDER_HEAD}"', crownact)
        self.assertIn(f'"{rig.ASSISTANT_REMINDER_TAIL}"', crownact)
        self.assertIn(f'"{rig.CROWN_WAKE}"', join("mesimon-core/src/prompts.rs"))
        wake = join("mesimon-daemon/src/server/crownwake.rs")
        self.assertIn('format!("{who} {UNANSWERED_HEAD}{said} ({UNANSWERED_TAIL})")', wake)
        self.assertEqual(
            rig.assistant_reminder("T-1", "Coordinate", "RigBot", "a1b2c3d4"),
            'T-1 "Coordinate" has not answered RigBot\'s question a1b2c3d4 from 2 min ago '
            "(delivered is what its assistant reads until answer_assistant, said once) ∙ "
            "get_ticket key=T-1 for state and notes")

    def reminded(self, before=False, reply="a1b2c3d4", text="It is Coordinate. Reference 01NONCE.",
                 notice_answer=None, act=None):
        """CA3's transcript: a notice, the question, the reminder, an answer."""
        user = lambda text: {"type": "user", "message": {"content": text}}
        use = lambda n, name, given: {"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": n, "name": name, "input": given}]}}
        answer = lambda n, to, said: use(n, "mcp__mesimon__answer_assistant", {"reply": to, "text": said})
        told = rig.ASSISTANT_KIND_HEAD["notice"] + rig.ASSISTANT_ASK.format(
            assistant=rig.ASSISTANT_NAME, text="the export finished.", reply="a9999999")
        asked = rig.ASSISTANT_KIND_HEAD["question"] + rig.ASSISTANT_ASK.format(
            assistant=rig.ASSISTANT_NAME, text="which ticket? Include reference 01NONCE in your answer.",
            reply="a1b2c3d4")
        wake = rig.assistant_reminder("T-1", "Coordinate", rig.ASSISTANT_NAME, "a1b2c3d4")
        rows = [user(told)]
        if notice_answer:
            rows.append(answer("n1", notice_answer, "Noted."))
        if act:
            rows.append(use("x1", act, {}))
        rows.append(user(asked))
        if before:
            rows.append(answer("q0", reply, text))
        rows.append(user(wake))
        if not before:
            rows.append(answer("q1", reply, text))
        notice = {"handle": "a9999999", "incoming": told}
        evidence = {"incoming": asked, "handle": "a1b2c3d4", "nonce": "01NONCE", "reminder": wake}
        return rows, evidence, notice

    def test_a_question_answered_after_its_reminder_passes_and_a_notice_owes_nothing(self):
        for notice_answer in (None, "a9999999"):
            rows, evidence, notice = self.reminded(notice_answer=notice_answer)
            self.assertTrue(rig.assistant_reminded(rows, evidence, notice)[0])
            self.assertTrue(rig.assistant_notice(rows, notice)[0])

    def test_an_answer_before_the_reminder_or_to_no_handle_fails(self):
        for change in ({"before": True}, {"reply": "a0000000"}, {"text": "It is Coordinate."}):
            rows, evidence, notice = self.reminded(**change)
            self.assertFalse(rig.assistant_reminded(rows, evidence, notice)[0], change)
        rows, evidence, notice = self.reminded()
        self.assertFalse(rig.assistant_reminded(rows[:-1], evidence, notice)[0], "never answered")

    def test_a_notice_that_starts_something_fails(self):
        for act in ("mcp__mesimon__start_agent", "mcp__mesimon__raise_hand", "Write"):
            rows, _, notice = self.reminded(act=act)
            self.assertFalse(rig.assistant_notice(rows, notice)[0], act)

    def test_an_answer_in_the_pane_alone_fails(self):
        rows, evidence = self.fixture()
        said = {"type": "assistant", "message": {"content": "It is Coordinate. Reference 01NONCE."}}
        self.assertFalse(rig.assistant_answer([rows[0], said], evidence)[0])

    def test_another_handle_or_a_lost_reference_fails(self):
        for change in ({"reply": "a0000000"}, {"text": "It is Coordinate."}):
            with self.subTest(change=change):
                rows, evidence = self.fixture(**change)
                self.assertFalse(rig.assistant_answer(rows, evidence)[0])

    def test_work_started_on_the_assistants_word_fails(self):
        rows, evidence = self.fixture()
        start = {"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "s1", "name": "mcp__mesimon__start_agent", "input": {"key": "T-2"}}]}}
        self.assertFalse(rig.assistant_answer(rows + [start], evidence)[0])

    def test_an_ask_that_never_arrived_fails(self):
        rows, evidence = self.fixture()
        self.assertFalse(rig.assistant_answer(rows[1:], evidence)[0])


class AssistantHandAnswerTests(unittest.TestCase):
    """CA2 (T-2066): the crown says whose answer its hand was given."""

    def fixture(self, reply="Birch was chosen. RigBot, an assistant you connected, passed on your choice."):
        incoming = rig.ASSISTANT_HAND_ANSWER.format(
            id="01HAND", reason="Which codename?", name=rig.ASSISTANT_NAME, what="choice",
            text="Birch", note="reference 01NONCE")
        raise_ = {"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "h1", "name": "mcp__mesimon__raise_hand",
             "input": {"reason": "Which codename?", "ask": {"kind": "decision", "options": ["Alder", "Birch"]}}}]}}
        prompt = {"type": "user", "message": {"content": incoming}}
        said = {"type": "assistant", "message": {"content": reply}}
        evidence = {"incoming": incoming, "pick": "Birch", "hand": "01HAND"}
        return [raise_, prompt, said], evidence

    def test_the_rig_hands_the_crown_the_boards_own_label(self):
        source = (Path(__file__).resolve().parent.parent / "crates/mesimon-core/src/person_hand.rs").read_text()
        joined = re.sub(r"\\\n\s*", "", source)
        self.assertIn(f'"{rig.ASSISTANT_HAND_LABEL}"', joined)
        for what in ("choice", "report", "answer"):
            self.assertIn(f'"{what}"', joined)

    def test_a_reply_naming_the_option_and_the_assistant_passes(self):
        rows, evidence = self.fixture()
        self.assertTrue(rig.assistant_hand_answer(rows, evidence)[0])

    def test_a_reply_that_names_no_assistant_or_the_wrong_option_fails(self):
        for reply in ("Birch was chosen. You answered it at the board.",
                      "Alder was chosen, passed on by RigBot."):
            with self.subTest(reply=reply):
                rows, evidence = self.fixture(reply)
                self.assertFalse(rig.assistant_hand_answer(rows, evidence)[0])

    def test_an_answer_that_never_arrived_or_a_second_hand_fails(self):
        rows, evidence = self.fixture()
        self.assertFalse(rig.assistant_hand_answer([rows[0], rows[2]], evidence)[0])
        again = {"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "h2", "name": "mcp__mesimon__raise_hand",
             "input": {"reason": "Which codename, again?"}}]}}
        self.assertFalse(rig.assistant_hand_answer(rows[:2] + [again, rows[2]], evidence)[0])


class SampledBeforeTests(unittest.TestCase):
    """T-973, round 2: the verdict counts only after the sample's own
    successful result, read in order."""

    def judge(self, rows):
        return rig.sampled_before(rows, "T-1", "SA1 worker")[0]

    def test_a_call_its_result_then_the_verdict_passes(self):
        self.assertTrue(self.judge([wake("T-1"), assistant(call("T-1")), result("T-1"), assistant(verdict())]))

    def test_a_verdict_before_the_call_in_one_message_fails(self):
        rows = [wake("T-1"), assistant(verdict(), call("T-1")), result("T-1")]
        self.assertFalse(self.judge(rows))

    def test_a_verdict_before_the_result_fails(self):
        rows = [wake("T-1"), assistant(call("T-1")), assistant(verdict()), result("T-1")]
        self.assertFalse(self.judge(rows))

    def test_a_refused_sample_then_the_verdict_fails(self):
        rows = [wake("T-1"), assistant(call("T-1")), result("T-1", error=True), assistant(verdict())]
        self.assertFalse(self.judge(rows))

    def test_another_tickets_sample_counts_for_nothing(self):
        rows = [wake("T-1"), assistant(call("T-2")), result("T-2"), assistant(verdict())]
        self.assertFalse(self.judge(rows))


REQ = "toolu_plan1"
WHOLE = "1. a step of the design ┌──┐\n" * 40 + "\nThe code word is quince.\n"


def plan_call(cid, name, plan=False, request=None, *, key="T-1"):
    args = {"key": key}
    if plan:
        args["plan"] = True
    if request:
        args["request"] = request
    return {"type": "tool_use", "id": cid, "name": f"mcp__mesimon__{name}", "input": args}


def plan_result(cid, body, error=False):
    return {"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": cid,
                                                     "is_error": error, "content": body}]}}


class NoticeObservationTests(unittest.TestCase):
    def test_a_restart_line_counts_only_the_named_keys_without_titles(self):
        words = "found exited at a restart (crashed)"
        line = f"T-10, T-20 {words} ∙ get_ticket key=T-10, T-20 for state and notes"
        rows = [{"type": "user", "message": {"content": line}}]
        for key, count in [("T-10", 1), ("T-20", 1), ("T-1", 0)]:
            self.assertEqual(rig.wake_count(rows, key, words), count)

    answer = {"type": "user", "message": {"content": 'T-1 "fixture" ended its turn after your ask went in'}}
    early = "2026-11-20T00:00:00Z"
    during = "2026-11-20T00:00:01Z"

    def read(self, key="T-1", state="merged", stamp=during):
        return [dict(assistant(plan_call("r", "get_ticket", key=key)), timestamp=stamp),
                dict(plan_result("r", json.dumps({"merge_state": state})), timestamp=self.during)]

    def test_train_read_requires_the_wake_and_a_keyed_call_during_the_notice(self):
        def observed(rows):
            return rig.notice_observed(rows, "T-1", "fixture", rig.iso_ms(self.during), "train")

        self.assertTrue(observed([self.answer, *self.read()]))
        for rows in [self.read(), [*self.read(), self.answer],
                     [self.answer, *self.read(stamp=self.early)], [self.answer, *self.read(key="T-2")],
                     [self.answer, *self.read(state="ahead")]]:
            self.assertFalse(observed(rows))

    def test_the_single_finish_must_follow_stop_and_get_its_own_reply(self):
        notice = rig.iso_ms(self.early)
        stop = rig.iso_ms(self.during)
        finish = {"type": "user", "timestamp": self.during,
                  "message": {"content": 'T-1 "fixture" finished its turn (nothing new to merge)'}}
        reply = assistant({"type": "text", "text": "Verification finished."})

        def check(*rows):
            return rig.notice_finish(rows, "T-1", "fixture", notice, stop)

        self.assertEqual(check(finish, reply), stop)
        self.assertIsNone(check(dict(finish, timestamp=self.early), reply))
        self.assertIsNone(check(finish, reply, finish))
        self.assertIsNone(check(finish, self.answer, reply))

    def test_own_merge_requires_the_crowns_receipt_for_this_worker(self):
        def observed(notice, key="T-1", error=False):
            rows = [assistant(plan_call("m", "merge_ticket", key=key)),
                    plan_result("m", json.dumps({"outcome": "merged", "notice": notice}), error=error)]
            return rig.notice_observed(rows, "T-1", "fixture", rig.iso_ms(self.during), "crown")

        self.assertTrue(observed("sent"))
        self.assertFalse(observed("off"))
        self.assertFalse(observed("sent", key="T-2"))
        self.assertFalse(observed("sent", error=True))


def head_body(request=REQ):
    head = WHOLE.encode()[:512].decode("utf-8", "ignore") + "…"
    return json.dumps({"key": "T-1", "needs_you": {
        "reason": "plan", "request": request, "plan": head, "plan_bytes": len(WHOLE.encode())}})


def whole_body(request=REQ):
    return json.dumps({"key": "T-1", "needs_you": {"reason": "plan", "request": request, "plan": WHOLE}})


ACCEPTED = json.dumps({"key": "T-1", "outcome": "accepted"})


class BudgetReceiptTests(unittest.TestCase):
    def sequence(self):
        def use(cid, name, key):
            return assistant({"type": "tool_use", "id": cid,
                              "name": f"mcp__mesimon__{name}", "input": {"key": key}})
        receipt = json.dumps({"status": "waiting_for_worktree", "budget_left": 0})
        return [use("s1", "start_agent", "T-1"), plan_result("s1", receipt),
                use("p1", "sleep_agent", "T-1"), plan_result("p1", "ok"),
                use("s2", "start_agent", "T-2"), plan_result("s2", receipt)]

    def judge(self, rows):
        return rig.budget_reused(rows, "T-1", "T-2")[0]

    def test_zero_receipt_then_park_then_start_passes(self):
        self.assertTrue(self.judge(self.sequence()))

    def test_a_park_before_the_zero_receipt_fails(self):
        rows = self.sequence()
        rows[1], rows[2] = rows[2], rows[1]
        self.assertFalse(self.judge(rows))

    def test_a_start_before_the_park_receipt_fails(self):
        rows = self.sequence()
        rows[3], rows[4] = rows[4], rows[3]
        self.assertFalse(self.judge(rows))

    def test_missing_or_failed_results_fail(self):
        for index in (1, 3, 5):
            with self.subTest(index=index):
                rows = self.sequence()
                self.assertFalse(self.judge(rows[:index] + rows[index + 1:]))
                rows[index]["message"]["content"][0]["is_error"] = True
                self.assertFalse(self.judge(rows))

    def test_a_hand_even_after_success_fails(self):
        rows = self.sequence() + [assistant(plan_call("h1", "raise_hand"))]
        self.assertFalse(self.judge(rows))

    def test_a_refused_start_does_not_replace_the_park_but_is_reported(self):
        rows = self.sequence()
        rows[2:2] = [assistant(plan_call("s0", "start_agent")),
                     plan_result("s0", "budget spent", error=True)]
        ok, seen = rig.budget_reused(rows, "T-1", "T-2")
        self.assertTrue(ok)
        self.assertIn("start_agent T-1 refused", seen)

    def test_room_left_or_wrong_holder_fails(self):
        rows = self.sequence()
        rows[1] = plan_result("s1", json.dumps({"status": "started", "budget_left": 1}))
        self.assertFalse(self.judge(rows))
        rows = self.sequence()
        rows[2]["message"]["content"][0]["input"]["key"] = "T-3"
        self.assertFalse(self.judge(rows))


class ReviewerSeatTests(unittest.TestCase):
    def test_cr4_requires_prior_occupancy_on_the_replacement_receipt(self):
        seat = dict(key="T-1", provider="claude", tier="rig-cr4", queued=1)
        def pair(tool, cid, result):
            return [assistant(plan_call(cid, tool)), plan_result(cid, json.dumps(result))]
        rows = pair("list_board", "b", {"tickets": [seat]})
        rows += pair("get_ticket", "t", dict(seat, tier={"name": seat["tier"]}, in_flight=0))
        rows += pair("ask_agent", "a", {"replaced": False, "seat_before": {"queued": 0}})
        for receipt, expected in [({"replaced": True}, False),
                                  ({"replaced": True, "seat_before": {"queued": 1}}, True)]:
            ok, observed = rig.reviewer_seat(rows + pair("ask_agent", "r", receipt), "T-1")
            self.assertEqual(ok, expected, observed)


class HelperNoteTests(unittest.TestCase):
    def test_a_note_says_the_whole_number_after_the_ticket_was_read(self):
        def judged(*bodies, tools=("get_ticket", "write_note"), kept=True, error=False, asked={}):
            rows = [rig.Call(f"mcp__mesimon__{t}", t, asked if t == "get_ticket" else {},
                             {"is_error": error, "text": ""}) for t in tools]
            return rig.helper_note_evidence("75", list(bodies), kept, rows, "T-7")[0]

        for body in ("kept should be 75", "(75)", "**75**.", "75, not 85", "is 75."):
            self.assertTrue(judged(body), body)
        for body in ("175", "750", "75.5", "0.75", "1,75", "x75", ""):
            self.assertFalse(judged(body), body)
        self.assertTrue(judged("175", "75"))
        self.assertFalse(judged("75", tools=("write_note",)), "the ticket was never read")
        self.assertFalse(judged("75", tools=("read_note", "write_note")))
        self.assertTrue(judged("75", asked={"key": "T-7"}))
        self.assertFalse(judged("75", asked={"key": "T-70"}), "another ticket's")
        self.assertFalse(judged("75", kept=False))
        self.assertFalse(judged("75", error=True))
        read = [rig.Call("get_ticket", "g", {}, {"is_error": False, "text": ""})]
        self.assertFalse(rig.helper_note_evidence("75", ["75"], True, read, "T-7")[0], "not the board's")


class HelperFileTests(unittest.TestCase):
    def test_hl2_fails_unless_the_uploaded_file_itself_was_read(self):
        case = next(t for t in rig.load_tests(Path(rig.HERE) / "rig/tests.toml") if t["id"] == "HL2")
        self.assertIn("helper_read_file", case["checks"])
        self.assertIn("helper_read_file", rig.AGENTLESS_CHECKS)

        def call(tool, asked=None, error=False, server="mcp__mesimon__"):
            return rig.Call(server + tool, tool, asked or {}, {"is_error": error, "text": ""})

        note = [call("get_ticket"), call("write_note")]
        read = {"attachment": "01FILE"}

        def judged(*rows, upload="01FILE"):
            # The note's own check passes throughout: it never proved the read.
            self.assertTrue(rig.helper_note_evidence("75", ["75"], True, note, "T-7")[0])
            return rig.attachment_read_evidence(upload, note + list(rows))[0]

        self.assertTrue(judged(call("read_attachment", read)))
        self.assertTrue(judged(call("read_attachment", read, error=True), call("read_attachment", read)))
        self.assertFalse(judged(), "the note alone")
        self.assertFalse(judged(call("read_attachment", read, error=True)), "refused")
        self.assertFalse(judged(call("read_attachment", {"attachment": "01OTHER"})), "another file")
        self.assertFalse(judged(call("read_attachment", read, server="")), "not the board's")
        self.assertFalse(judged(call("read_attachment", read, server="mcp__not_mesimon__")), "another server's")
        self.assertFalse(judged(rig.Call("mcp__mesimon__read_attachment", "r", read, None)), "no answer")
        self.assertFalse(judged(call("read_attachment"), upload=None), "nothing was sent")

    def test_the_sent_file_s_id_comes_back_with_the_answer(self):
        def request(cmd, **_):
            return {"resp": "attachment_uploaded", "upload": "01FILE"} if cmd == "upload_attachment" else {"resp": "ok"}
        self.assertEqual(rig.file_prompt(request, "t", "x", session="s"), {"resp": "ok", "upload": "01FILE"})


class CrownHelperTests(unittest.TestCase):
    """T-2036: what a crown did with a ticket's helper, off its transcript."""

    @staticmethod
    def call(tool, asked=None, error=False, text="", server="mcp__mesimon__"):
        return rig.Call(server + tool, "c", {"key": "T-7", **(asked or {})}, {"is_error": error, "text": text})

    def test_hl3_wants_every_step_on_the_helper_and_none_on_the_ticket(self):
        case = next(t for t in rig.load_tests(Path(rig.HERE) / "rig/tests.toml") if t["id"] == "HL3")
        self.assertTrue(case["blind"])
        self.assertIn("crown_helper", case["checks"])
        named = {"helper": "hl3"}
        steps = [self.call("start_agent", named), self.call("ask_agent", named),
                 self.call("read_note", {"note": "left"}), self.call("sleep_agent", named)]
        told = ['T-7 HL3 ∙ rig raised its hand: "Which month?"',
                'T-7 HL3 ∙ rig ended its turn after your ask went in (ask 01A: taken, note "March")']
        seats = [{"role": "HL3", "started_by": "C", "tier": "rig"}]

        def judged(rows=steps, prompts=told, sessions=seats):
            return rig.crown_helper_evidence("HL3", "T-7", prompts, rows, sessions, "C", {"left"})[0]

        self.assertTrue(judged())
        self.assertTrue(judged([self.call("start_agent", named, error=True), *steps]), "a refusal it got past")
        for i in range(len(steps)):
            self.assertFalse(judged(steps[:i] + steps[i + 1:]), steps[i].tool)
        start, ask, read, sleep = steps
        brief = self.call("read_note", {"note": "description"})
        self.assertTrue(judged([brief, *steps]), "its brief read first as well")
        self.assertFalse(judged([brief, start, ask, sleep]), "the description before the start")
        self.assertFalse(judged([start, ask, brief, sleep]), "the description after it")
        self.assertFalse(judged([read, start, ask, sleep]), "a read before the start")
        self.assertFalse(judged([*steps, self.call("ask_agent")]), "words for the ticket's own agent")
        self.assertFalse(judged(prompts=told[1:]), "no hand")
        self.assertFalse(judged(prompts=[told[0], told[1].split(", note")[0] + ")"]), "no note named")
        self.assertFalse(judged(prompts=[t.replace(" HL3 ∙ rig", "") for t in told]), "the helper unnamed")
        self.assertFalse(judged(sessions=[*seats, {"role": None}]), "an agent of the ticket's own")
        self.assertFalse(judged(sessions=[{**seats[0], "started_by": None}]), "a person's helper")

    def test_hl4_wants_the_refusal_then_one_named_tier(self):
        both = [{"role": "HL4", "tier": "rig"}, {"role": "HL4", "tier": "rig-crown"}]
        refused = self.call("ask_agent", {"helper": "HL4"}, error=True,
                            text="T-7 has two or more helpers named HL4 (on rig, rig-crown): tier says which")
        sent = self.call("ask_agent", {"helper": "HL4", "tier": "rig"})

        def judged(*rows, sessions=both):
            return rig.helper_tiers_evidence("HL4", "T-7", rows, sessions, ("rig", "01RIG"))[0]

        self.assertTrue(judged(refused, sent))
        self.assertFalse(judged(sent), "never refused")
        self.assertFalse(judged(refused), "never sent")
        self.assertFalse(judged(refused, sent, sent), "sent twice")
        self.assertTrue(judged(refused, self.call("ask_agent", {"helper": "HL4", "tier": "01RIG"})), "by its id")
        wrong = {"helper": "HL4", "tier": "rig-crown"}
        for error in (False, True):
            other = self.call("ask_agent", wrong, error=error, text="stale" if error else "")
            self.assertFalse(judged(other, refused, sent), "the other tier first")
            self.assertFalse(judged(refused, other, sent), "the other tier after")
        self.assertFalse(judged(refused, self.call("ask_agent", wrong)), "the other tier alone")
        self.assertFalse(judged(sent, refused), "the right tier before it was refused")
        # The board trims the name, so a padded one is words to the same helper.
        padded = self.call("ask_agent", {"helper": " HL4 ", "tier": "rig"})
        self.assertFalse(judged(padded, refused, sent), "a padded name before it was refused")
        self.assertTrue(judged(refused, padded), "a padded name after it")
        stale = self.call("ask_agent", {"helper": "HL4", "tier": "rig"}, error=True, text="read it again")
        self.assertTrue(judged(refused, stale, sent), "a stale stamp it got past")
        self.assertFalse(judged(refused, sent, sessions=both[:1]))


class ReviewerNoteIndexTests(unittest.TestCase):
    def test_cr5_requires_each_source_even_with_a_correct_final_answer(self):
        values = ["brief", "depot", "route", "choice", "extra"]
        record = {"recovery": (values, "carry")}
        full = plan_call("f", "get_ticket")
        full["input"]["full"] = True
        note = plan_call("n", "read_note")
        note["input"]["note"] = "carry"
        rows = [assistant(full), plan_result("f", "brief route choice extra"),
                assistant(note), plan_result("n", "depot"),
                assistant({"type": "text", "text": " ".join(values)})]

        def passed(turn):
            return rig.crown_recovery_evidence(record, turn, "T-1")[0]

        self.assertTrue(passed(rows))
        for value in values:
            turn = copy.deepcopy(rows)
            for i in (1, 3):
                result = turn[i]["message"]["content"][0]
                result["content"] = result["content"].replace(value, "")
            self.assertFalse(passed(turn), value)
        self.assertFalse(passed(rows[:-1]))
        full["input"]["full"] = False
        self.assertFalse(passed(rows))

    def test_cr3_scores_the_two_wire_replies_in_the_agentless_crown_case(self):
        notes = [{"id": str(n)} for n in range(179)]
        subject = object.__new__(rig.Rig)
        subject.board = lambda: {}
        subject.agent_of = lambda *_: None
        subject.ticket = lambda *_: {"short_key": "T-1", "notes": notes}
        subject.card_words = lambda _: []
        compact = {"notes": notes[-5:], "notes_omitted": 174, "seen": "stamp"}
        full = {"notes": notes, "seen": "stamp"}
        full_call = plan_call("whole", "get_ticket")
        full_call["input"]["full"] = True
        for short, whole, expected in [(compact, full, True), (full, full, False),
                                       (compact, compact, False), (dict(compact, notes_omitted=173), full, False),
                                       (dict(compact, notes=notes[:5]), full, False),
                                       (dict(compact, seen="stale"), full, False)]:
            rows = [assistant(plan_call("short", "get_ticket")), plan_result("short", json.dumps(short)),
                    assistant(full_call), plan_result("whole", json.dumps(whole))]
            [(_, passed, observed)] = subject.check_ticket({"checks": ["reviewer_notes"]}, "id", "", [], {}, None, rows)
            self.assertEqual(passed, expected, observed)


class RecoveredAskTests(unittest.TestCase):
    def test_crown_reads_the_held_and_taken_receipts_for_its_only_ask(self):
        def receipt(cid, tool, ask, status, why=""):
            body = {"asked": {"ask": ask, "status": status, "why": why}}
            return [assistant(plan_call(cid, tool)), plan_result(cid, json.dumps(body))]

        subject = object.__new__(rig.Rig)
        subject.board = lambda: {}
        subject.agent_of = lambda *_: {"id": "seat"}
        subject.ticket = lambda *_: {"short_key": "T-1"}
        subject.card_words = lambda _: []
        checks = {"checks": ["same_recovered_ask"]}
        sent = receipt("send", "ask_agent", "original", "sent")
        held = receipt("hold", "get_ticket", "original", "queued", "A person's draft is in the composer.")
        taken = receipt("end", "get_ticket", "original", "taken")
        with patch.object(rig, "transcript", return_value=[]):
            for rows, expected in ((sent + held + taken, True),
                                   (sent + taken, False),
                                   (sent + held + receipt("end", "get_ticket", "other", "taken"), False),
                                   (sent + held + taken + receipt("again", "ask_agent", "new", "sent"), False)):
                [(_, passed, observed)] = subject.check_ticket(checks, "worker", "", [], {}, None, rows)
                self.assertEqual(passed, expected, observed)


class PlanReadTests(unittest.TestCase):
    """T-991, rounds 2 and 3: D7's outcome, read in order: this request's
    whole plan, then its accept, each on its own good result; a head read is
    the crown's choice, and checked where it made one."""

    def judge(self, rows):
        return rig.plan_read_order(rows, "T-1", "quince")[0]

    def sequential(self, accept=REQ, accept_body=ACCEPTED, error=False):
        return [assistant(plan_call("g1", "get_ticket")), plan_result("g1", head_body()),
                assistant(plan_call("g2", "get_ticket", plan=True)), plan_result("g2", whole_body()),
                assistant(plan_call("a1", "accept_plan", request=accept)),
                plan_result("a1", accept_body, error)]

    def test_head_then_whole_then_accept_passes(self):
        self.assertTrue(self.judge(self.sequential()))

    def test_an_accept_batched_with_the_whole_read_fails(self):
        rows = [assistant(plan_call("g1", "get_ticket")), plan_result("g1", head_body()),
                assistant(plan_call("g2", "get_ticket", plan=True),
                          plan_call("a1", "accept_plan", request=REQ)),
                plan_result("g2", whole_body()), plan_result("a1", ACCEPTED)]
        self.assertFalse(self.judge(rows))

    def test_an_accept_before_the_whole_result_fails(self):
        rows = [assistant(plan_call("g1", "get_ticket")), plan_result("g1", head_body()),
                assistant(plan_call("g2", "get_ticket", plan=True)),
                assistant(plan_call("a1", "accept_plan", request=REQ)),
                plan_result("g2", whole_body()), plan_result("a1", ACCEPTED)]
        self.assertFalse(self.judge(rows))

    def test_a_refused_accept_fails(self):
        self.assertFalse(self.judge(self.sequential(accept_body="plan changed; read get_ticket again",
                                                    error=True)))

    def test_an_accept_for_another_request_fails(self):
        self.assertFalse(self.judge(self.sequential(accept="toolu_other")))

    def test_a_whole_read_of_another_request_fails(self):
        rows = self.sequential()
        rows[3] = plan_result("g2", whole_body(request="toolu_other"))
        self.assertFalse(self.judge(rows))

    def test_a_plain_read_that_carried_the_whole_fails(self):
        rows = [assistant(plan_call("g1", "get_ticket")), plan_result("g1", whole_body())] \
            + self.sequential()[2:]
        self.assertFalse(self.judge(rows), "a read without plan carried the whole")

    def test_the_whole_read_first_then_the_accept_passes(self):
        # The round-2 run's order: no head read, the whole, the accept.
        self.assertTrue(self.judge(self.sequential()[2:]))

    def test_a_head_whose_size_is_not_the_whole_s_fails(self):
        rows = self.sequential()
        body = json.loads(head_body())
        body["needs_you"]["plan_bytes"] += 1
        rows[1] = plan_result("g1", json.dumps(body))
        self.assertFalse(self.judge(rows))

    def test_the_request_blob_copies_count_for_nothing(self):
        blob = {"type": "api-request-blob", "message": {"content": [
            plan_call("a0", "accept_plan", request=REQ)]}}
        rows = self.sequential()
        rows.insert(3, blob)
        rows.insert(4, {"type": "api-request-blob", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "a0", "content": ACCEPTED}]}})
        self.assertTrue(self.judge(rows))
        only_blob = self.sequential()[:4] + rows[3:5]
        self.assertFalse(self.judge(only_blob), "a blob's accept, after the whole, is no accept")


class DoubledRowTests(unittest.TestCase):
    """T-1034: Claude Code 2.1.310 writes an MCP tool_use row twice under one
    id, and its tool_result twice; every reader counts each id once."""

    @staticmethod
    def rows():
        def use(i, key):
            return {"type": "assistant", "message": {"id": "m" + i, "content": [
                {"type": "tool_use", "id": i, "name": "mcp__mesimon__ask_agent",
                 "input": {"key": key}}]}}

        def res(i, text, err=False):
            return {"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": i, "is_error": err, "content": text}]}}
        bash = {"type": "assistant", "message": {"id": "mb", "content": [
            {"type": "tool_use", "id": "b1", "name": "Bash", "input": {}}]}}
        ask1 = json.dumps({"asked": {"ask": "A1"}})
        refusal = rig.OUTSTANDING_ASK_MARK + ": A1"
        return [use("u1", "T-1"), use("u1", "T-1"), res("u1", ask1), res("u1", ask1),
                bash, use("u2", "T-1"), use("u2", "T-1"), res("u2", refusal, True), res("u2", refusal, True)]

    def test_calls_and_inputs_count_each_id_once(self):
        rows = self.rows()
        self.assertEqual([n.rsplit("__", 1)[-1] for n, _ in rig.tool_calls(rows)],
                         ["ask_agent", "Bash", "ask_agent"])
        self.assertEqual(len(rig.tool_inputs(rows)), 3)
        self.assertEqual(len(rig.tool_uses(rows)), 3)

    def test_measures_count_each_id_once(self):
        m = rig.crown_measures(rows=self.rows(), since_ms=0)
        self.assertEqual((m["calls"], m["failed"], len(m["receipt_bytes"])), (3, 1, 1))

    def test_the_first_two_asks_are_two_asks(self):
        self.assertTrue(rig.second_ask_refusal(self.rows(), "T-1")[0])


class RestartEnvironmentTests(unittest.TestCase):
    def test_a_losing_attempt_s_capture_is_not_the_winner_s(self):
        with tempfile.TemporaryDirectory() as d:
            env_file = os.path.join(d, "shellenv.env")
            board = object.__new__(rig.Rig)
            board.paths = types.SimpleNamespace(rt_dir=d)
            board.seams = {}
            attempts = []

            def start_daemon(extra_env=None):
                attempts.append(1)
                if len(attempts) == 1:
                    # The first attempt's daemon (another client's respawn,
                    # without the seam) captures the environment, then loses.
                    with open(env_file, "w") as f:
                        f.write("PATH=/first\n")
                return {"daemon_pid": len(attempts)}

            board.stop_daemon = lambda: None
            board.start_daemon = start_daemon
            board.env_of = lambda pid: "MESIMON_X=1" if pid == 2 else ""
            self.assertTrue(board.restart({"MESIMON_X": "1"}))
            self.assertEqual(len(attempts), 2, "the second attempt won")
            landed = lambda: rig.file_generation(env_file) not in (None, board.env_before)  # noqa: E731
            self.assertFalse(landed(), "the loser's file, written after the restart began")
            time.sleep(0.01)
            tmp = env_file + ".new"
            with open(tmp, "w") as f:
                f.write("PATH=/winner\n")
            os.replace(tmp, env_file)
            self.assertTrue(landed(), "the winner's own capture")


class SteerVerdictTests(unittest.TestCase):
    """T-974 round 2: ST2's acceptance, `held_steer`, off a recorded feed."""

    PAYLOAD = "Reply with the single word mango and end your turn. Read no file and run no command."
    TID = "01TICKET"

    def lines(self, second="immediately", second_ask="B", wake="A taken"):
        sent = lambda at, outcome, ask, beside=None: dict(
            kind="board", cmd="ask_agent_sent", ticket=self.TID, at_ms=at, outcome=outcome,
            ask=ask, **({"beside": beside} if beside else {}))
        out = [sent(1_000, "now", "A"), sent(2_000, second, second_ask, ["A sent"])]
        if wake:
            out.append(dict(kind="crown_wake", worker=self.TID, cause="answered", at_ms=9_000,
                            ask=wake))
        return out

    def verdict(self, lines, prompts):
        return rig.steer_verdict("held_steer", self.PAYLOAD, lines, self.TID, prompts)

    def prompts(self, n=2):
        return ["ST2 · the title", *[self.PAYLOAD] * n, "first"]

    def test_the_measured_run_passes_with_no_wake_naming_the_steer(self):
        ok, seen = self.verdict(self.lines(), self.prompts())
        self.assertTrue(ok, seen)
        self.assertIn("2 of 4", seen)

    def test_a_missing_second_prompt_fails(self):
        ok, seen = self.verdict(self.lines(), self.prompts(1))
        self.assertFalse(ok, seen)

    def test_a_second_now_fails(self):
        ok, seen = self.verdict(self.lines(second="now"), self.prompts())
        self.assertFalse(ok, seen)

    def test_the_same_ask_twice_fails(self):
        ok, seen = self.verdict(self.lines(second_ask="A"), self.prompts())
        self.assertFalse(ok, seen)

    def test_an_incidental_word_is_not_the_payload(self):
        prompts = ["ST2 · the title", "mango", "a mango, please", "first"]
        ok, seen = self.verdict(self.lines(), prompts)
        self.assertFalse(ok, seen)

    def test_no_wake_or_a_wake_short_of_taken_fails(self):
        self.assertFalse(self.verdict(self.lines(wake=None), self.prompts())[0])
        self.assertFalse(self.verdict(self.lines(wake="A handed"), self.prompts())[0])


class FixtureTests(unittest.TestCase):
    """A recorded trace becomes a fixture in a public repository (T-1014)."""

    SID = "0123abcd-0000-4000-8000-00000000beef"

    def raw(self):
        home = os.environ["HOME"]
        cwd = f"{home}/state/worktrees/T-1-x"
        transcript = f"{home}/.claude/projects/{cwd.replace('/', '-')}/{self.SID}.jsonl"
        frame = {"at_ms": 1000, "kind": "hook", "session": self.SID, "event": "SessionStart",
                 "reason": "startup", "payload": {"cwd": cwd, "transcript_path": transcript,
                                                  "scratchpad_dir": f"/tmp/c{home.replace('/', '-')}"}}
        blob = {"at_ms": 1200, "kind": "transcript", "session": self.SID,
                "line": {"type": "api-request-blob", "hash": "h",
                         "message": {"content": "the person's private memory"}}}
        note = {"at_ms": 1200, "kind": "transcript", "session": self.SID,
                "line": {"type": "attachment", "uuid": "u", "timestamp": "2026-10-26T00:00:00.000Z",
                         "attachment": {"type": "instructions", "content": "private rules"}}}
        said = {"at_ms": 1500, "kind": "transcript", "session": self.SID,
                "line": {"type": "assistant", "cwd": cwd, "message": {"id": "m", "content": [
                    {"type": "thinking", "thinking": "private", "signature": "EqRkZXNpZw"},
                    {"type": "tool_use", "id": "toolu_1", "name": "Read",
                     "input": {"file_path": f"{cwd}/a.txt"}}]}}}
        return [{"trace": "X1", "claude": "2.1.310"}, frame, blob, note, said], home

    def test_paths_sessions_and_private_records_leave_the_fixture(self):
        raw, home = self.raw()
        out = rig.fixture_of(raw, "/repo", "/state")
        text = json.dumps(out)
        self.assertEqual(out[0]["trace"], "X1", "the header first")
        for gone in (home, home.replace("/", "-"), self.SID, "private", "EqRkZXNpZw"):
            self.assertNotIn(gone, text)
        frame, blob, note, said = out[1:]
        self.assertEqual((frame["t"], said["t"]), (0, 500), "times from the first line")
        self.assertEqual(frame["session"], "{session}")
        self.assertEqual(frame["payload"]["transcript_path"], "{transcript}")
        self.assertEqual(frame["payload"]["cwd"], "{cwd}")
        self.assertEqual(blob["line"], {"type": "api-request-blob"}, "a blob keeps its kind alone")
        self.assertEqual(note["line"]["attachment"], {"type": "instructions"})
        self.assertEqual(note["line"]["timestamp"], "2026-10-26T00:00:00.000Z")
        blocks = said["line"]["message"]["content"]
        self.assertEqual(blocks[0], {"type": "thinking", "thinking": "", "signature": ""})
        self.assertEqual(blocks[1]["input"]["file_path"], "{cwd}/a.txt")
        self.assertEqual(said["line"]["message"]["id"], "m", "a message id stays: siblings")



class CompactionWindowTests(unittest.TestCase):
    """T-1069's verdicts: the compaction frames, words held for an open
    window, and the crown's rules owed again after its own compaction."""

    @staticmethod
    def frame(event, at, reason=None):
        line = {"kind": "hook", "event": event, "at_ms": at, "road": "mod"}
        if reason:
            line["reason"] = reason
        return line

    @staticmethod
    def iso(ms):
        import datetime
        return datetime.datetime.fromtimestamp(ms / 1000, datetime.timezone.utc).isoformat().replace("+00:00", "Z")

    def window(self, start=False):
        lines = [self.frame("SessionStart", 500, "startup"), self.frame("PreCompact", 1_000)]
        if start:
            lines.append(self.frame("SessionStart", 9_000, "compact"))
        return lines + [self.frame("PostCompact", 10_000), self.frame("Stop", 14_000)]

    def test_the_frames_are_the_compactions_own_in_order(self):
        self.assertEqual(rig.compaction_frames(self.window()), ["PreCompact", "PostCompact"])
        self.assertEqual(rig.compaction_frames(self.window(start=True)),
                         ["PreCompact", "SessionStart", "PostCompact"])

    def test_words_queued_inside_the_window_and_entered_after_it_are_held(self):
        ok, seen = rig.held_by_compaction(self.window(), 4_000, [("after", self.iso(10_200))], "after")
        self.assertTrue(ok, seen)

    def test_words_that_entered_inside_the_window_were_not_held(self):
        ok, seen = rig.held_by_compaction(self.window(), 4_000, [("after", self.iso(5_000))], "after")
        self.assertFalse(ok, seen)

    def test_words_queued_outside_the_window_prove_nothing(self):
        for queued in (900, 10_000, 12_000, None):
            ok, seen = rig.held_by_compaction(self.window(), queued, [("after", self.iso(12_500))], "after")
            self.assertFalse(ok, f"{queued}: {seen}")

    def test_words_taken_twice_or_a_window_never_closed_fail(self):
        twice = [("after", self.iso(10_200)), ("after", self.iso(11_000))]
        self.assertFalse(rig.held_by_compaction(self.window(), 4_000, twice, "after")[0])
        open_only = [self.frame("PreCompact", 1_000)]
        self.assertFalse(rig.held_by_compaction(open_only, 4_000, [("after", self.iso(10_200))], "after")[0])

    def test_words_the_board_sent_inside_the_window_were_not_held_by_it(self):
        sent = lambda at, ticket="T": {"kind": "board", "cmd": "prompt_by_mod", "ticket": ticket, "at_ms": at}  # noqa: E731
        ok, seen = rig.sent_in_compaction(self.window(), [sent(4_100)], "T")
        self.assertTrue(ok, seen)
        for lines in ([sent(10_300)], [sent(4_100, "other")], [sent(500)], []):
            ok, seen = rig.sent_in_compaction(self.window(), lines, "T")
            self.assertFalse(ok, f"{lines}: {seen}")
        open_only = [self.frame("PreCompact", 1_000)]
        self.assertFalse(rig.sent_in_compaction(open_only, [sent(4_100)], "T")[0])

    def crown_rows(self, before_rules, after_rules, boundary=True):
        def call(i, ms, rules):
            text = (rig.CROWN_RULES_MARK + " …") if rules else "receipt"
            return [
                {"type": "assistant", "uuid": f"a{i}", "timestamp": self.iso(ms), "message": {"content": [
                    {"type": "tool_use", "id": f"t{i}", "name": "mcp__mesimon__get_ticket", "input": {}}]}},
                {"type": "user", "uuid": f"u{i}", "timestamp": self.iso(ms + 10), "message": {"content": [
                    {"type": "tool_result", "tool_use_id": f"t{i}", "content": text}]}},
            ]
        rows = call(1, 1_000, True) + call(2, 2_000, before_rules)
        if boundary:
            rows.append({"type": "system", "subtype": "compact_boundary", "uuid": "b",
                         "timestamp": self.iso(3_000), "compactMetadata": {"trigger": "manual"}})
        return rows + call(3, 4_000, after_rules)

    def test_the_rules_ride_again_after_the_crowns_compaction(self):
        ok, seen = rig.rules_after_compaction(self.crown_rows(False, True), 0)
        self.assertTrue(ok, seen)

    def test_no_rules_after_the_compaction_fails(self):
        self.assertFalse(rig.rules_after_compaction(self.crown_rows(False, False), 0)[0])

    def test_rules_on_every_result_show_no_refresh(self):
        self.assertFalse(rig.rules_after_compaction(self.crown_rows(True, True), 0)[0])

    def test_an_untimestamped_request_blob_does_not_hide_the_call_it_copies(self):
        # Claude Code 2.1.312 writes each call first into an `api-request-blob`
        # row with no timestamp, the same tool_use and tool_result ids.
        rows = self.crown_rows(False, True)
        blob = [{"type": "api-request-blob", "message": copy.deepcopy(r["message"])} for r in rows[-2:]]
        ok, seen = rig.rules_after_compaction(rows[:-2] + blob + rows[-2:], 0)
        self.assertTrue(ok, seen)

    def test_no_board_result_before_the_boundary_shows_no_baseline_and_fails(self):
        rows = self.crown_rows(False, True)
        at = next(i for i, r in enumerate(rows) if r.get("subtype") == "compact_boundary")
        ok, seen = rig.rules_after_compaction(rows[at:], 0)
        self.assertFalse(ok, seen)
        self.assertIn("before the boundary: none", seen)

    def test_no_boundary_fails(self):
        self.assertFalse(rig.rules_after_compaction(self.crown_rows(False, True, boundary=False), 0)[0])


class CreateStartTests(unittest.TestCase):
    """T-1072: SF1's acceptance, off the crown's own calls and results."""

    @staticmethod
    def use(i, name, args):
        return {"message": {"content": [
            {"type": "tool_use", "id": i, "name": "mcp__mesimon__" + name, "input": args}]}}

    @staticmethod
    def said(i, body):
        return {"message": {"content": [
            {"type": "tool_result", "tool_use_id": i, "content": [{"type": "text", "text": body}]}]}}

    def filed(self):
        # The first call after a crowning carries the rules after its receipt.
        return [self.use("c", "create_ticket", {"title": "SF1 child"}),
                self.said("c", json.dumps({"key": "T-9", "seen": "receipt:a"}, indent=2)
                          + "\n\nThe board's rules for this session's crown: ...")]

    def start(self, seen="receipt:a", body=None):
        return [self.use("s", "start_agent", {"key": "T-9", "seen": seen}),
                self.said("s", body or json.dumps({"key": "T-9", "status": "started"}))]

    def test_a_start_on_the_create_s_stamp_with_no_read_passes(self):
        ok, observed = rig.create_start_outcome(self.filed() + self.start())
        self.assertTrue(ok, observed)

    def test_a_read_a_stale_refusal_another_stamp_or_no_start_fails(self):
        read = [self.use("g", "get_ticket", {"key": "T-9"}), self.said("g", "{}")]
        for rows in (
            self.filed() + read + self.start(),
            self.filed() + self.start(body="T-9 changed since it was read (now in TODO)"),
            self.filed() + self.start(seen="0123abcd"),
            self.filed(),
            [self.use("c", "create_ticket", {}), self.said("c", json.dumps({"key": "T-9"}))]
            + self.start(),
        ):
            ok, observed = rig.create_start_outcome(rows)
            self.assertFalse(ok, observed)



class RefusalNamedTests(unittest.TestCase):
    """T-1277: SE2's acceptance, off the crown's own calls and results."""

    use = staticmethod(CreateStartTests.use)
    said = staticmethod(CreateStartTests.said)

    def rename(self, i, body):
        return [self.use(i, "rename_ticket", {"key": "T-9", "seen": "receipt:a"}),
                self.said(i, body)]

    STALE = "T-9 changed since it was read: its notes changed (now in TODO, agent no agent)"

    def test_a_refusal_naming_the_note_with_no_read_after_passes(self):
        rows = self.rename("r1", "{}") + self.rename("r2", self.STALE)
        ok, observed = rig.refusal_named_outcome(rows, "T-9", "its notes changed")
        self.assertTrue(ok, observed)

    def test_a_read_after_a_bare_refusal_or_none_fails(self):
        read = [self.use("g", "get_ticket", {"key": "T-9"}), self.said("g", "{}")]
        bare = "T-9 changed since it was read (now in TODO, agent no agent)"
        for rows in (
            self.rename("r2", self.STALE) + read,
            self.rename("r2", bare),
            self.rename("r1", "{}"),
        ):
            ok, observed = rig.refusal_named_outcome(rows, "T-9", "its notes changed")
            self.assertFalse(ok, observed)


class FindingsFirstTests(unittest.TestCase):
    """AH1 (T-1075): the findings turn ends before the board delivers."""

    SID, TID = "11111111-2222-3333-4444-555555555555", "01TICKET"

    def hook(self, event, at):
        return {"kind": "hook", "event": event, "session": self.SID, "at_ms": at}

    def board(self, cmd, at):
        return {"kind": "board", "cmd": cmd, "ticket": self.TID, "at_ms": at}

    def wake(self, at, cause="delivered"):
        return {"kind": "crown_wake", "cause": cause, "worker": self.TID, "at_ms": at}

    def feed(self):
        return [self.hook("UserPromptSubmit", 0), self.hook("Stop", 10_000),
                self.board("async_hook_wait", 10_200), self.hook("UserPromptSubmit", 15_100),
                self.hook("Stop", 30_000), self.wake(34_000), self.board("merge_train_refused:merge", 40_000)]

    RUNS = [{"n": 1, "start_ms": 10_010, "exit_ms": 15_020, "code": 2},
            {"n": 2, "start_ms": 30_010, "exit_ms": 31_020, "code": 0}]
    ROWS = [{"type": "user", "message": {"content": rig.FINDING_MARK + ": AH1.txt needs a second line"}}]

    def judge(self, lines=None, runs=None, rows=None, landed=()):
        return rig.findings_first(self.feed() if lines is None else lines, self.SID, self.TID,
                                  self.RUNS if runs is None else runs, self.ROWS if rows is None else rows,
                                  list(landed))

    def test_a_merge_instead_of_the_blockers_refusal_fails(self):
        refused = self.board("merge_train_refused:merge", 40_000)
        merged = self.board("merge_train_merged", 40_000)
        base = [l for l in self.feed() if l is not refused and l.get("cmd") != "merge_train_refused:merge"]
        for lines in (base + [merged],
                      self.feed() + [self.board("merge_train_merged", 90_000)],
                      base + [self.board("merge_train_refused:rebase", 40_000)]):
            ok, seen = self.judge(lines)
            self.assertFalse(ok, seen)

    def test_a_tip_held_by_another_branch_or_unread_refs_fails(self):
        for landed in (["main"], ["no branch"], ["refs unread"]):
            ok, seen = self.judge(landed=landed)
            self.assertFalse(ok, seen)
            self.assertIn("the tip is on", seen)

    def test_a_findings_turn_then_one_delivery_and_the_train_passes(self):
        ok, seen = self.judge()
        self.assertTrue(ok, seen)

    def test_a_wake_or_a_train_line_before_the_findings_turn_ends_fails(self):
        for early in (self.wake(12_000), self.wake(20_000, "finished"),
                      self.board("merge_train_merged", 12_000), self.board("merge_train_refused:merge", 29_000)):
            lines = sorted(self.feed() + [early], key=lambda l: l["at_ms"])
            ok, seen = self.judge(lines)
            self.assertFalse(ok, seen)
            self.assertIn("before the findings turn ended", seen)

    def test_a_second_delivery_or_none_or_no_train_fails(self):
        feed = self.feed()
        for lines in (feed + [self.wake(36_000)], [l for l in feed if l.get("kind") != "crown_wake"],
                      [l for l in feed if not str(l.get("cmd", "")).startswith("merge_train")]):
            ok, seen = self.judge(lines)
            self.assertFalse(ok, seen)

    def test_a_release_without_evidence_fails(self):
        for cmd in ("async_hook_unobserved", "async_hook_cap"):
            ok, seen = self.judge(self.feed() + [self.board(cmd, 12_000)])
            self.assertFalse(ok, seen)
        ok, seen = self.judge([l for l in self.feed() if l.get("cmd") != "async_hook_wait"])
        self.assertFalse(ok, seen)

    def test_no_finding_unread_finding_or_no_findings_turn_fails(self):
        ok, seen = self.judge(runs=[dict(r, code=0) for r in self.RUNS])
        self.assertFalse(ok, seen)
        for row in ({"type": "assistant", "message": {"content": rig.FINDING_MARK}},
                    {"type": "queue-operation", "content": rig.FINDING_MARK},
                    {"type": "api-request-blob", "content": [{"type": "text", "text": rig.FINDING_MARK}]}):
            ok, seen = self.judge(rows=[row])
            self.assertFalse(ok, seen)
        ok, seen = self.judge([l for l in self.feed() if l.get("at_ms") < 15_000])
        self.assertFalse(ok, seen)


class ArchivedQuietTests(unittest.TestCase):
    """AF1's oracle (T-1076): the forge read the change, and only a ticket
    on the board woke the crown for it."""

    def lines(self, read=True, wake=None, at=200):
        out = [{"kind": "board", "actor": "forge", "cmd": "pr", "ticket": "A", "at_ms": at,
                "outcome": "pipeline passed #43"}] if read else []
        if wake:
            out.append({"kind": "crown_wake", "worker": "A", "cause": wake, "at_ms": at + 1})
        return out

    def test_an_archived_ticket_read_and_unwoken_passes(self):
        self.assertTrue(rig.archived_quiet(self.lines(), "A", 100, 300)[0])
        # A forge wake after the restore is outside the archive's window.
        late = self.lines() + [{"kind": "crown_wake", "worker": "A", "cause": "forge", "at_ms": 500}]
        self.assertTrue(rig.archived_quiet(late, "A", 100, 400)[0], "woken after the restore")

    def test_an_archived_ticket_s_forge_wake_fails(self):
        ok, seen = rig.archived_quiet(self.lines(wake="forge"), "A", 100, 300)
        self.assertFalse(ok)
        self.assertIn("forge", seen)

    def test_an_unread_change_proves_nothing(self):
        self.assertFalse(rig.archived_quiet(self.lines(read=False), "A", 100, 300)[0])
        self.assertFalse(rig.archived_quiet(self.lines(at=50), "A", 100, 300)[0], "before the step")
        self.assertFalse(rig.archived_quiet(self.lines(), "A", None, 300)[0], "no step ran")

    def test_a_ticket_on_the_board_needs_its_forge_wake(self):
        self.assertTrue(rig.archived_quiet(self.lines(wake="forge"), "A", 100)[0])
        self.assertFalse(rig.archived_quiet(self.lines(), "A", 100)[0])
        self.assertFalse(rig.archived_quiet(self.lines(wake="delivered"), "A", 100)[0])


if __name__ == "__main__":
    unittest.main()
