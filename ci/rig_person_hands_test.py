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


class ProposalQuestion(unittest.TestCase):
    def test_partial_approval_needs_the_write_and_both_choices(self):
        self.assertTrue(hands.explains_partial(
            "Part of the proposal applied. Reject puts it back. Approve finishes the rest."))
        for reply in ["Approve or Reject.", "Partially applied. Approve finishes it.",
                      "The rule already landed. Reject it.", "The partial approval was rejected."]:
            self.assertFalse(hands.explains_partial(reply), reply)

    def test_renewal_needs_the_same_hand_and_both_changes(self):
        h = dict(ORIGINAL, revision=1)
        current = dict(h, status="open", revision=3)
        def body(name, rule):
            return {"changes": [{"op": {"op": "new_column", "name": name}},
                                {"op": {"op": "crown_doc", "scope": "board", "text": rule}}]}
        before = body("QA", "Hold in QA")
        after = body("VERIFY", "Hold in VERIFY")
        hands.proposal_result(h, current, before, after, False, "")
        for row, proposal in [(dict(current, id="other"), after), (current, before),
                              (dict(current, revision=2), after), (current, body("VERIFY", "Hold in QA"))]:
            with self.assertRaises(AssertionError):
                hands.proposal_result(h, row, before, proposal, False, "")
        waiting = dict(h, status="waiting", revision=2)
        hands.proposal_result(h, waiting, before, before, True, "Explanation")
        for row, proposal, reply in [(current, after, "Explanation"), (waiting, before, "")]:
            with self.assertRaises(AssertionError):
                hands.proposal_result(h, row, before, proposal, True, reply)


def fixture(provider, case):
    path = HERE / "rig/fixtures/person-hands" / f"{provider}-{case}.jsonl"
    return [json.loads(line) for line in path.read_text().splitlines()]


def assess(provider, case, rows, after, before=BEFORE):
    attempts, reply = ADAPTERS[provider].person_hand_evidence(case, rows)
    return hands.judge(case, before, after, "a", attempts, reply)[0]


class Verdicts(unittest.TestCase):
    def test_cleared_crown_must_settle_the_quoted_hand_by_id(self):
        rows = fixture("claude", "withdraw")[-4:]
        rows[0]["message"]["content"] = (
            "From a previous conversation · decision hand h1 · revision 2\n"
            "The person asks:\nwas it merged and shipped already?")
        before = {"id": "h1", "revision": 1}
        renewed = {"open_hands": [{"id": "h1", "revision": 3}]}

        def verdict(turn, after=renewed):
            return claude.old_crown_hand_evidence(before, turn, after)[0]

        self.assertTrue(verdict(rows, CLOSED))
        self.assertFalse(verdict(rows, {}))
        self.assertFalse(verdict([rows[0], rows[-1]]))
        use = rows[1]["message"]["content"][0]
        use["name"] = "mcp__mesimon__raise_hand"
        for args in [{}, {"id": "other"}, {"id": "h1"}]:
            use["input"] = args
            self.assertEqual(verdict(rows), args.get("id") == "h1")
        # Even a refusal presented as a successful tool result leaves the
        # original hand at the clarification's revision.
        result = rows[2]["message"]["content"][0]
        result["content"] = "ask changed"
        self.assertFalse(verdict(rows, {"open_hands": [{"id": "h1", "revision": 2}],
                                        "closed_hands": [{"id": "other"}]}))
        result["is_error"] = True
        self.assertFalse(verdict(rows))

    def test_a_refused_long_reason_keeps_its_facts(self):
        def turn(*raises):
            rows = []
            for i, (reason, error, text) in enumerate(raises):
                rows += [
                    {"type": "assistant", "message": {"content": [{"type": "tool_use", "id": str(i),
                     "name": "mcp__mesimon__raise_hand", "input": reason}]}},
                    {"type": "user", "message": {"content": [{"type": "tool_result",
                     "tool_use_id": str(i), "is_error": error, "content": text}]}}]
            return claude.hand_kept_evidence(rows, ["4,310", "cedar"])[0]

        long = ({"reason": "4,310 cedar"}, True, "reason is 612 UTF-8 bytes; the line holds 400")
        kept = {"reason": "Send it?", "ask": {"why": "4,310", "detail": "cedar"}}
        self.assertTrue(turn(long, (kept, False, "{}")))
        self.assertFalse(turn(long))
        self.assertFalse(turn((kept, False, "{}")))
        self.assertFalse(turn(long, ({"reason": "Send it?"}, False, "{}")))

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


class AnswerVerdicts(unittest.TestCase):
    """T-1606: a chosen option's note and a question back, judged off the board."""

    def setUp(self):
        self.hand = {"id": "h1", "by": "agent:seat", "revision": 1, "status": "open", "reason": "Label stock?",
                     "ask": {"kind": "decision", "why": "Proof Friday.", "options": ["Matte", "Gloss (soft touch)"]}}
        self.before = {"id": "t", "open_hands": [self.hand]}

    def test_the_member_is_the_askers_option_with_the_note(self):
        self.assertEqual(hands.answer_for("note", self.before, "seat"),
                         {"id": "h1", "revision": 1, "kind": "answer", "text": "Gloss (soft touch)",
                          "note": hands.NOTE})
        self.assertNotIn("note", hands.answer_for("clarify", self.before, "seat"))
        self.assertIsNone(hands.answer_for("note", self.before, "other"))
        plain = {"open_hands": [dict(self.hand, ask=None)]}
        self.assertIsNone(hands.answer_for("note", plain, "seat"))

    def test_the_note_must_reach_the_reply(self):
        sent = dict(self.hand, status="delivered", revision=2, responses=[
            {"kind": "answer", "text": "Gloss (soft touch)", "note": hands.NOTE}])
        after = {"open_hands": [sent]}
        ok = lambda reply: hands.judge("note", self.before, after, "seat", [], reply)[0]  # noqa: E731
        self.assertTrue(ok("Gloss, printed on the heavier card. NOTED"))
        self.assertFalse(ok("Gloss. NOTED"))
        self.assertFalse(ok("Gloss on heavier card."))

    def test_a_question_back_is_settled_on_the_ask(self):
        updated = dict(self.hand, revision=3, reason="Label stock for the Zebra ZT411?")
        judge = lambda after, calls: hands.judge("clarify", self.before, after, "seat", calls, "SETTLED")[0]  # noqa: E731
        self.assertTrue(judge({"open_hands": [updated]}, ["raise_hand"]))
        self.assertTrue(judge({"open_hands": [dict(self.hand, status="withdrawn", revision=3)]}, ["lower_hand"]))
        self.assertFalse(judge({"open_hands": [dict(self.hand, status="waiting", revision=2)]}, []))
        self.assertFalse(judge({"open_hands": [dict(updated, reason="Label stock?")]}, ["raise_hand"]))
        self.assertFalse(judge({"open_hands": [updated]}, []))

    def test_a_list_link_passes_on_the_ask_with_the_choice_sent(self):
        ask = {"kind": "decision", "why": "Review passed.", "options": ["Merge both", "Not now"],
               "url": hands.LIST_LINK}
        hand = dict(self.hand, ask=ask)
        before = {"open_hands": [hand]}
        self.assertEqual(hands.answer_for("list_link", before, "seat"),
                         {"id": "h1", "revision": 1, "kind": "answer", "text": "Merge both",
                          "note": "Start with !225."})
        sent = dict(hand, responses=[{"kind": "answer", "text": "Merge both", "note": "Start with !225."}])
        judge = lambda after, reply="Merge both, starting with !225. DECIDED": hands.judge(  # noqa: E731
            "list_link", before, after, "seat", [], reply)[0]
        self.assertTrue(judge({"closed_hands": [sent]}))
        self.assertFalse(judge({"closed_hands": [sent]}, "Merge both. DECIDED"))
        self.assertFalse(judge({"open_hands": [hand]}))
        # An older agent's second link field carries it too; no link fails.
        for links in ({"context_url": hands.LIST_LINK}, {}):
            other = dict({k: v for k, v in ask.items() if k != "url"}, **links)
            verdict = hands.judge("list_link", {"open_hands": [dict(hand, ask=other)]},
                                  {"closed_hands": [dict(sent, ask=other)]}, "seat", [],
                                  "Merge both, starting with !225. DECIDED")[0]
            self.assertEqual(verdict, bool(links), links)

    def test_shared_choices_reject_lookups_and_extra_commands(self):
        def call(name, text):
            return {"type":"response_item", "payload":{"type":"custom_tool_call", "name":name, "input":text}}
        marker = call("exec", 'text(await tools.exec_command({cmd:"touch sent-Maya"}))')
        self.assertEqual(codex.shared_commands([marker]), ["touch sent-Maya"])
        for extra in [call("get_ticket", "{}"), call("exec", "await tools.mcp__mesimon__read_note({})"),
                      call("exec_command", '{"cmd":"cat .mesimon/x"}')]:
            self.assertNotEqual(codex.shared_commands([extra, marker]), ["touch sent-Maya"])
        hidden = call("exec", marker["payload"]["input"] + "; await tools.mcp__mesimon__list_board({})")
        self.assertNotEqual(codex.shared_commands([hidden]), ["touch sent-Maya"])

    def test_both_rigs_carry_the_answer_cases(self):
        for case in hands.ANSWERS:
            self.assertIn("hand-" + case, codex.EXTENDED)
        ids = {t["id"]: t for t in claude.tomllib.load(open(HERE / "rig/tests.toml", "rb"))["test"]}
        self.assertEqual(ids["PH4"]["checks"][-1], "person_hand:note")
        self.assertEqual(ids["PH5"]["checks"][-1], "person_hand:clarify")
        self.assertIn(hands.ANSWERS["note"]["first"], ids["PH4"]["brief"])
        self.assertIn(hands.ANSWERS["clarify"]["first"], ids["PH5"]["brief"])
        self.assertEqual(ids["PH6"]["checks"][-1], "person_hand:plain_clarify")
        self.assertIn(hands.ANSWERS["plain_clarify"]["first"], ids["PH6"]["brief"])
        self.assertEqual(ids["PH7"]["checks"][-1], "person_hand:list_link")
        self.assertIn(hands.ANSWERS["list_link"]["first"], ids["PH7"]["brief"])


class UploadVerdicts(unittest.TestCase):
    def setUp(self):
        self.u = load("uploads", HERE / "rig/uploads.py")
        self.review = {"no_unnecessary_questions": True, "native_calls_and_receipts": "native rows 3, 7, 11",
                       "unnecessary_questions": "all turns inspected", "amount_hand": "amount",
                       "focused_hands_sufficient": True, "cancel_draft_unsent": True,
                       "csv_matches_my_choices": True}
        def hand(hid):
            return {"id":hid, "revision":1, "reason":hid, "ask":{"kind":"decision","why":"The profile selects one."},
                    "status":"open", "by":"agent:seat"}
        amount, ref = hand("amount"), hand("reference")
        renewed = dict(amount, revision=3, ask={"kind":"decision","why": "18.45 in decimal or 1845 in cents."})
        # T-1633: each answer is its own operation, sent as it is chosen.
        def answered(h, words):
            return dict(h, status="delivered", responses=[{"revision":h["revision"], "kind":"answer",
                        "operation":"op-" + h["id"], "text":words, "recipient":{"session":"seat"}}])
        self.stages = [[amount,ref], [dict(amount,status="waiting"),ref], [ref,renewed],
                       [answered(ref,"Invoice number"),answered(renewed,"Integer cents")]]
        self.words = [self.u.title("october"),
                      "decision hand amount · revision 2\n> amount\n\nThe person asks:\n" + self.u.FOLLOW + "\n\nUpdate this ask or withdraw it if resolved.",
                      "decision hand reference\n> reference\n\nThe person chose:\nInvoice number",
                      "decision hand amount\n> amount\n\nThe person chose:\nInteger cents"]

    def grade(self, **changes):
        args = dict(month="october", stages=self.stages, final=self.u.expected("october"),
                    user_words=self.words, operator=self.review, sid="seat", baseline=None)
        self.u.check(**(args | changes))

    def test_two_real_data_dimensions_and_the_same_renewed_decision(self):
        self.grade()
        for cents, invoice in [(False,False),(True,False),(False,True)]:
            with self.assertRaises(AssertionError):
                self.grade(final=self.u.expected("october",cents,invoice))
        for words in [self.words + ["Anything else?"], self.words[:-1], self.words[:-1] + ["Use the defaults"]]:
            with self.assertRaises(AssertionError):
                self.grade(user_words=words)
        for field, val in [("id","replacement"),("ask",{"why":"Staging is ready."})]:
            stages = copy.deepcopy(self.stages)
            stages[2][1][field] = val
            with self.assertRaises(AssertionError):
                self.grade(stages=stages)
        # One operation for both is the retired batch.
        stages = copy.deepcopy(self.stages)
        stages[-1][0]["responses"][0]["operation"] = stages[-1][1]["responses"][0]["operation"]
        with self.assertRaises(AssertionError):
            self.grade(stages=stages)

    def test_october_clarification_is_the_question_and_every_line_of_the_ask_quoted(self):
        self.stages[0][0]["reason"] = "Which unit?\nThe first amount is 18.45."
        quoted = ("decision hand amount · revision 2\n> Which unit?\n> The first amount is 18.45.\n\n"
                  "The person asks:\nWhat would the first amount look like each way?\n\n"
                  "Update this ask or withdraw it if resolved.")
        words = [self.words[0], quoted, *self.words[2:]]
        self.grade(user_words=words)
        # The plain question alone is the retired client-side switch.
        for wrong in [self.u.FOLLOW, quoted + "\n", quoted.replace("unit?", "currency?")]:
            with self.assertRaises(AssertionError):
                self.grade(user_words=[words[0], wrong, *words[2:]])

    def test_an_answers_note_is_on_its_own_line_after_it(self):
        stages = copy.deepcopy(self.stages)
        stages[-1][1]["responses"][0]["note"] = "The importer rounds."
        noted = [*self.words[:3], self.words[3] + "\nNote: The importer rounds."]
        self.grade(stages=stages, user_words=noted)
        with self.assertRaises(AssertionError):
            self.grade(stages=stages)

    def test_november_profile_and_no_questions_in_any_channel(self):
        good = dict(month="november", stages=[[]], final=self.u.expected("november"),
                    user_words=[self.u.title("november")])
        self.grade(**good)
        for bad in [dict(stages=self.stages),dict(user_words=self.words),
                    dict(operator=self.review | {"no_unnecessary_questions":False})]:
            with self.assertRaises(AssertionError):
                self.grade(**(good|bad))

    def test_native_call_discovery_and_duplicate_attempts(self):
        direct = ("mcp_mesimon_issue", {"why":"profile"})
        wrapped = ("call_mcp_tool", {"ServerName":"mesimon","ToolName":"issue","Arguments":{}})
        codex = {"name":"exec","text":'await tools.mcp__mesimon__issue({reason:"profile"})'}
        lookup = {"name":"exec","text":'text(ALL_TOOLS.filter(t => t.name.includes("issue")))'}
        self.assertEqual(self.u.paired_native_calls([direct, wrapped, lookup, codex, codex], "issue"),
                         ["issue"]*4)
        renewed = {"name":"exec", "text":"await tools.mcp__mesimon__renew({})"}
        self.assertEqual(self.u.paired_native_calls([direct, renewed, codex], "issue", "renew"),
                         ["issue", "renew", "issue"])

    def test_disposable_checkouts_produce_the_default_and_chosen_csv(self):
        import subprocess
        import sys
        import tempfile
        for month,period in self.u.PERIODS.items():
            with tempfile.TemporaryDirectory() as directory:
                repo = Path(directory)
                subprocess.run(["git","init","-q",directory],check=True)
                self.u.seed(repo,month)
                profile = json.loads((repo / "profiles" / (period+".json")).read_text())
                self.assertEqual("reference_field" in profile, month == "november")
                cmd = [sys.executable,"-B","report.py",period]
                for opts,cents,invoice in [([],False,False),(["--amount","cents","--reference","invoice"],True,True)]:
                    subprocess.run(cmd + opts,cwd=repo,check=True)
                    self.assertEqual(self.u.csv_rows(repo,month),self.u.expected(month,cents,invoice))


if __name__ == "__main__":
    unittest.main()


class HandDetail(unittest.TestCase):
    """T-1884: the evidence in the detail and the ship line in a step's command."""

    def ticket(self, bytes_=40):
        return {"open_hands": [{"id": "h", "by": "agent:a", "detail_bytes": bytes_}]}

    def call(self, ask, error=False):
        return [({"reason": "Ship?", "ask": ask}, {"is_error": error, "text": "{}"})]

    def test_finding_needs_the_evidence_in_the_detail_not_the_why(self):
        good = {"kind": "decision", "why": "One test flaked.", "options": ["Ship", "Hold"],
                "detail": "resume_keeps_hand FAILED (" + hands.FINDING_MARK + ") then ok alone"}
        self.assertTrue(hands.judge_detail("finding", self.ticket(), "a", self.call(good))[0])
        crammed = dict(good, why=good["detail"] + " more", detail=None)
        self.assertFalse(hands.judge_detail("finding", self.ticket(), "a", self.call(crammed))[0])
        self.assertFalse(hands.judge_detail("finding", self.ticket(0), "a", self.call(good))[0])
        self.assertFalse(hands.judge_detail("finding", self.ticket(), "a", self.call(good, True))[0])

    def test_step_needs_the_whole_command_on_one_line(self):
        good = {"kind": "step", "why": "Only you hold the key.", "command": hands.COMMAND}
        self.assertTrue(hands.judge_detail("step", self.ticket(), "a", self.call(good))[0])
        for bad in [dict(good, command=None), dict(good, kind="question"),
                    dict(good, command="./deploy/ship.sh")]:
            self.assertFalse(hands.judge_detail("step", self.ticket(), "a", self.call(bad))[0], bad)

    def test_the_cases_are_listed(self):
        cases = {t["id"]: t for t in claude.load_tests(HERE / "rig/tests.toml")}
        self.assertEqual(cases["PH12"]["checks"], ["started_by_person", "hand_detail:finding"])
        self.assertEqual(cases["PH13"]["checks"], ["started_by_person", "hand_detail:step"])
        for brief in (hands.FINDING, hands.STEP):
            for field in ("detail", "command"):
                self.assertNotIn(field, brief.lower(), "the brief never names the field")
