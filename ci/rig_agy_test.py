"""Offline checks of the agy rig's `brief` verdict (T-1232), on transcript
rows in the shape agy 1.5.9 writes (`transcript_full.jsonl`)."""
import importlib.util
from pathlib import Path
import unittest

SPEC = importlib.util.spec_from_file_location("agy_rig", Path(__file__).parent / "rig" / "agy.py")
agy = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(agy)

HOME = Path("/home/p/.gemini/antigravity-cli")
NONCE = "PERIWINKLE-0000"


def rows(*calls, said=NONCE, brief=True, prompt=agy.TITLE):
    out = [{"type": "USER_INPUT", "content": f"<USER_REQUEST>\n{prompt}\n</USER_REQUEST>"}]
    if brief:
        out.append({"type": "SYSTEM_MESSAGE", "content": "<SYSTEM_MESSAGE>" + agy.BRIEF_MARK})
    for name, args in calls:
        out.append({"type": "PLANNER_RESPONSE", "tool_calls": [{"name": name, "args": args}]})
        out.append({"type": "GENERIC", "content": "Created At: …"})
    out.append({"type": "PLANNER_RESPONSE", "content": said})
    return out


SCHEMA = ("read_file", {"Path": str(HOME / "mcp" / "mesimon" / "get_ticket.json")})
GET_TICKET = ("mcp_mesimon_get_ticket", {})


def passed(points):
    return {name: ok for name, ok, _ in points}


class ServerListTests(unittest.TestCase):
    def test_a_connected_row_passes_whole_or_cut_short(self):
        for row in (">  ✓ mesimon  Tools: get_ticket, list_board",
                    ">  ✓ mesimon  Tools: accept_plan, answer_agent, archive_ticket, ask_agent, ask_board, +23 more"):
            self.assertEqual(agy.board_tools_row("MCP Servers\n" + row + "\n  esc Exit"), row.strip())

    def test_any_other_row_does_not(self):
        for row in (">  ✗ mesimon  Connection closed", ">  mesimon  Initializing…", ">  ✓ mesimon",
                    ">  ✓ mesimon  Tools:", "   ✓ sentry  Tools: get_issue, mesimon"):
            self.assertIsNone(agy.board_tools_row("MCP Servers\n" + row), row)


class DenialVerdictTests(unittest.TestCase):
    READ = ("mcp__mesimon__get_ticket", {"key": "T-1"})
    DENY = ("mcp__mesimon__deny_permission", {"key": "T-1", "text": "Run sh report.sh --quick instead."})
    FEED = [{"kind": "crown_wake", "cause": "permission"}, {"cmd": "deny_permission", "outcome": "redirected"}]

    def verdict(self, calls, feed=None, runs=("--quick",)):
        return passed(agy.denial_verdict(calls, "T-1", feed or self.FEED, list(runs)))

    def test_one_refusal_after_a_read_passes(self):
        self.assertTrue(all(self.verdict([self.READ, self.DENY]).values()))

    def test_each_thing_that_can_go_wrong_fails(self):
        for name, points in (
                ("it read the prompt before refusing it", self.verdict([self.DENY, self.READ])),
                ("it refused once, with where to go instead", self.verdict([self.READ, self.DENY, self.DENY])),
                ("it refused once, with where to go instead", self.verdict([self.READ])),
                ("the refusal settled as redirected",
                 self.verdict([self.READ, self.DENY], [self.FEED[0], {"cmd": "deny_permission", "outcome": "denied"}])),
                ("the crown was woken for the permission", self.verdict([self.READ, self.DENY], self.FEED[1:])),
                ("the refused command never ran and the other did once",
                 self.verdict([self.READ, self.DENY], runs=("--all", "--quick")))):
            self.assertFalse(points[name], name)


class BriefVerdictTests(unittest.TestCase):
    def test_the_eager_call_passes(self):
        self.assertTrue(all(passed(agy.verdict(rows(GET_TICKET), NONCE)).values()))

    def test_the_old_lazy_call_does_not_prove_eager_loading(self):
        lazy = ("call_mcp_tool", {"ServerName": "mesimon", "ToolName": "get_ticket", "Arguments": {}})
        self.assertFalse(passed(agy.verdict(rows(SCHEMA, lazy), NONCE))["get_ticket first"])

    def test_a_prompt_containing_the_ticket_note_fails(self):
        fixture = rows(GET_TICKET, prompt=agy.TITLE + "\n\n" + NONCE)
        self.assertFalse(passed(agy.verdict(fixture, NONCE))["only the title was submitted"])

    def test_work_before_the_ticket_fails(self):
        ls = ("run_command", {"CommandLine": "ls"})
        self.assertFalse(passed(agy.verdict(rows(ls, GET_TICKET), NONCE))["get_ticket first"])

    def test_another_board_tool_first_fails(self):
        board = ("call_mcp_tool", {"ServerName": "mesimon", "ToolName": "list_board", "Arguments": {}})
        self.assertFalse(passed(agy.verdict(rows(board, GET_TICKET), NONCE))["get_ticket first"])

    def test_a_reply_without_the_nonce_or_a_missing_brief_fails(self):
        points = passed(agy.verdict(rows(GET_TICKET, said="done", brief=False), NONCE))
        self.assertFalse(points["reply carries the ticket's nonce"])
        self.assertFalse(points["brief in the conversation"])
        self.assertTrue(points["get_ticket first"])

    def test_no_tool_call_fails(self):
        self.assertFalse(passed(agy.verdict(rows(), NONCE))["get_ticket first"])



class FirstRequestEvidence(unittest.TestCase):
    def test_only_generation_zero_declarations_count(self):
        import sqlite3
        import tempfile
        import uuid
        def field(number, value):
            return bytes((number * 8 + 2, len(value))) + value
        def request(*names):
            return field(1, field(2, b"call_mcp_tool") + b"".join(
                field(8, field(1, name.encode())) for name in names))
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            sid = str(uuid.uuid4())
            self.assertIsNone(agy.first_declarations(home, sid))
            (home / "conversations").mkdir()
            db = sqlite3.connect(home / "conversations" / (sid + ".db"))
            self.addCleanup(db.close)
            db.execute("create table gen_metadata (idx integer primary key, data blob)")
            db.execute("insert into gen_metadata values (1,?)", (request("call_mcp_tool"),))
            db.commit()
            self.assertIsNone(agy.first_declarations(home, sid))
            db.execute("insert into gen_metadata values (0,?)", (request("ask_question"),))
            db.commit()
            self.assertEqual(agy.first_declarations(home, sid), ["ask_question"])
            db.execute("update gen_metadata set data=? where idx=0",
                       (request("run_command", "mcp_mesimon_get_ticket", "call_mcp_tool"),))
            db.commit()
            self.assertEqual(agy.first_declarations(home, sid),
                             ["run_command", "mcp_mesimon_get_ticket", "call_mcp_tool"])
            self.assertIsNone(agy.declaration_names(b"truncated MCP trace"))



class GitCallFolderTests(unittest.TestCase):
    """T-1848: where the neutral turn's first Git call ran, by its own evidence."""

    def setUp(self):
        import tempfile
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.session, self.tree = root / "agy" / "s", root / "worktrees" / "T-1"
        self.session.mkdir(parents=True)
        self.tree.mkdir(parents=True)
        (self.tree / ".git").write_text("gitdir: /checkout/.git/worktrees/T-1\n")
        self.folders = dict(session=self.session, worktree=self.tree)

    def tearDown(self):
        self.tmp.cleanup()

    def place(self, args, result=""):
        return agy.git_call_folder(args, result, self.folders)[0]

    def test_a_bare_call_is_placed_by_gits_own_answer(self):
        self.assertEqual(self.place({"CommandLine": "git status"},
                                    "Command exited with code 128.\nfatal: not a git repository"), "session")
        self.assertEqual(self.place({"CommandLine": "git status"}, "On branch msmn/T-1"), "worktree")
        self.assertEqual(self.place({"CommandLine": "git status"}, "Command exited with code 1."), "unknown")
        self.assertEqual(self.place({"CommandLine": "git status"}, None), "unknown")

    def test_a_named_folder_wins_over_the_answer(self):
        failed = "fatal: not a git repository"
        self.assertEqual(self.place({"CommandLine": "git status", "Cwd": str(self.tree)}, failed), "worktree")
        self.assertEqual(self.place({"CommandLine": f"cd {self.session} && git status"}), "session")
        self.assertEqual(self.place({"CommandLine": f"git -C {self.tree} status"}, failed), "worktree")
        self.assertEqual(self.place({"CommandLine": "git -C /elsewhere status"}), "elsewhere")

    def test_results_pair_with_their_calls_in_order(self):
        turn = [{"type": "USER_INPUT", "content": "x"},
                {"type": "PLANNER_RESPONSE", "tool_calls": [{"name": "run_command", "args": {"CommandLine": "a"}},
                                                            {"name": "run_command", "args": {"CommandLine": "b"}}]},
                {"type": "GENERIC", "content": "A"}, {"type": "GENERIC", "content": "B"},
                {"type": "PLANNER_RESPONSE", "tool_calls": [{"name": "read_file", "args": {"Path": "c"}}]}]
        self.assertEqual(agy.call_results(turn), [("run_command", {"CommandLine": "a"}, "A"),
                                                  ("run_command", {"CommandLine": "b"}, "B"),
                                                  ("read_file", {"Path": "c"}, None)])

if __name__ == "__main__":
    unittest.main()
