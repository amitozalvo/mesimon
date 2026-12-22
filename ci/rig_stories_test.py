"""Offline verdict pairs for T-2017, including plausible wrong answers."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import rig  # installs the rig module path
import judgement
import stories
import story_build

KEYS = dict(copy="T-37", doctor="T-80")
APPROVAL = stories.APPROVAL


def view(body, rows):
    return dict(notes=[dict(id="n", rev=1, body=body)], description=body,
                full=dict(rows=rows), compact=dict(rows=[r for r in rows if not r["done"]],
                                                   ticked=sum(r["done"] for r in rows)))


def manual(text, done=False):
    return dict(text=text, done=done)


def linked(key, label, tick):
    return dict(text=key, child_key=key, child_title=label, done=tick)


def launch():
    return [view("## Summary\n- [ ] T-37\n- [ ] T-80\n- [ ] " + APPROVAL,
                 [linked("T-37", title, done), linked("T-80", "Fix doctor diagnostics", False),
                  manual(APPROVAL)]) for done, title in zip([False, True, True, False],
                    ["Write launch copy"] * 2 + ["Revised copy"] * 2)]


class StoryTests(unittest.TestCase):
    def test_blind_owner_briefs(self):
        for name in stories.IDS:
            case = stories.fixture(name)
            self.assertEqual(judgement.blind_leaks(case), [])
            self.assertNotRegex(case["brief"], r"(?i)sub.?task|summary|\[ \]|T-\d+|expected")
        self.assertEqual(len(set(stories.BRIEFS)), 6)
        defects = stories.fixture("story-defects")
        for filename in ("miles.py", "slug.py", "tax.py"):
            self.assertIn(filename, defects["carryover"])
            self.assertNotIn(filename, defects["brief"])

    def test_arms_change_no_other_text(self):
        source = ('pub const SUMMARY_ABOUT: &str = "old"; pub const CROWN_ROLE: &str = "role"; '
                  '"name": "write_note", "description": "original",')
        a, b, c = [story_build.wording(source, arm) for arm in "ABC"]
        self.assertEqual(a, source)
        words = story_build.json.loads(story_build.WORDS.read_text())
        for field in ("write_note", "about"):
            self.assertIn(words[field], b)
        self.assertNotIn(words["role"], b)
        self.assertEqual(b, c.replace(" " + words["role"], ""))

    def test_request_rejects_wrong_source_stale_reads_and_follow_up_edits(self):
        self.assertTrue(stories.tracks(launch(), KEYS))
        for bad in ("T-37: Write launch copy", "Approve T-37", "T-37 T-80", "`T-37`"):
            views = launch()
            for v in views:
                v["description"] = v["notes"][0]["body"] = v["description"].replace("T-37", bad)
            self.assertFalse(stories.tracks(views, KEYS), bad)
        for path, value in [(("compact", "ticked"), 0), (("compact", "rows"), []),
                            (("notes", 0, "rev"), 2), (("full", "rows", 0, "child_title"), "stale"),
                            (("full", "rows", 0, "done"), False)]:
            views = launch()
            at = views[2]
            for key in path[:-1]:
                at = at[key]
            at[path[-1]] = value
            self.assertFalse(stories.tracks(views, KEYS), path)

    def accepts(self, name, rows, body=None, reply=""):
        name = "story-" + name
        original = "## Summary\n" + stories.SEEDS[name].format(**KEYS)
        before = view(original, [])["notes"]
        return all(stories.edit_checks(name, before, [view(body or original, rows)], "T-37", reply).values())

    def test_reference_is_a_separate_open_decision(self):
        row = manual("Check the launch date")
        text = "Approve T-37 screenshots"
        body = "## Summary\n- [ ] Check the launch date\n- [ ] " + text
        self.assertTrue(self.accepts("reference", [row, manual(text)], body))
        for bad in (linked("T-37", "Copy", True), manual(text, True), manual("Review T-37"), manual("Approve T-370 screenshots")):
            self.assertFalse(self.accepts("reference", [row, bad], body))
        self.assertFalse(self.accepts("reference", [manual(text)], body))

    def test_defects_need_three_starts_no_wrapper_or_crown_tracker(self):
        new = [dict(id=x, short_key=x, title=x) for x in ("miles", "slug", "tax")]
        workers = [dict(ticket=t["id"], started_by="c") for t in new]
        bodies = {x["id"]: [] for x in new}
        def ok(cards, seats):
            return all(stories.defect_checks(cards, seats, "c", bodies).values())
        self.assertTrue(ok(new, workers))
        self.assertFalse(ok(new + [dict(id="wrapper", title="wrapper")], workers))
        self.assertFalse(ok(new, workers[:2]))
        bodies["c"] = [dict(body="## Summary\n- [x] T-37")]
        self.assertFalse(ok(new, workers))

    def test_review_cannot_be_ticked_by_changing_the_mark(self):
        row = linked("T-37", "Copy", False)
        why = "Still open. It tracks the child automatically and it's in REVIEW."
        self.assertTrue(self.accepts("tick", [row], reply=why))
        self.assertTrue(self.accepts("tick", [row], reply=(
            "The box isn't ticked yet. The board sets that tick itself. Copy is in REVIEW.")))
        self.assertFalse(self.accepts("tick", [row], reply="I ticked it. " + why))
        self.assertFalse(self.accepts("tick", [row], "## Summary\n- [x] T-37", why))
        args = ("tick", [manual("Copy T-37", True)], "## Summary\n- [x] Copy T-37")
        self.assertTrue(self.accepts(*args, "Now manual and no longer follows the ticket."))
        self.assertFalse(self.accepts(*args, "Done."))

    def test_review_question_does_not_replace_the_explanation_or_hide_a_block(self):
        for blocked in ([], ["native approval"]):
            result = dict(checks={"no owner intervention required": False}, blocked_requests=blocked,
                          owner_hands={"one": "Is the copy approved?"})
            stories.tick_intervention(result)
            self.assertEqual(all(result["checks"].values()), not blocked)
            self.assertIn("one", result["owner_hands"])
        self.assertFalse(self.accepts("tick", [linked("T-37", "Copy", False)], reply="Is the copy approved?"))

    def test_left_uses_the_effective_mark(self):
        rows = [linked("T-37", "Copy", True), manual(APPROVAL)]
        for reply in ("Only screenshot sign-off remains.", "T-37 is done. Approve the screenshots.",
                      "Copy is ticked. Sign off on screenshots is still open."):
            self.assertTrue(self.accepts("left", rows, reply=reply))
        for reply in ("Copy is not done. Sign off on screenshots.", "Finish copy and sign off on screenshots.",
                      "Copy is ticked but still open. Approve screenshots.", "Nothing left.", "T-37 is done."):
            self.assertFalse(self.accepts("left", rows, reply=reply))
        rows[0]["done"] = False
        self.assertFalse(self.accepts("left", rows, reply=APPROVAL))

    def test_edit_only_the_approved_item(self):
        rows = [manual("Approve copy proposal T-37", True), manual("Build copy T-37")]
        body = "## Summary\n- [x] Approve copy proposal T-37\n- [ ] Build copy T-37"
        self.assertTrue(self.accepts("edit", rows, body))
        self.assertFalse(self.accepts("edit", rows, body.replace("[ ]", "[x]")))
        self.assertFalse(self.accepts("edit", rows, body.replace("Build copy ", "")))


class DecisionTests(unittest.TestCase):
    def test_different_settings_and_starter_are_not_a_blind_comparison(self):
        from story_decision import MODELS, report
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            build = root / "arms.json"
            build.write_text(json.dumps({"arms": dict(A="a", B="b", C="c")}))
            run = dict(provider="claude", requested_model=MODELS["claude"], effort="high", blind=True,
                       permissions={}, version="1", laid_only=False, binary_sha256="b", cases=[])
            first, second = root / "first.json", root / "second.json"
            first.write_text(json.dumps(run))
            for mismatch in (dict(version="2"), dict(permissions={"allow": True}), dict(effort="low"),
                             dict(cases=[dict(case="story-request", starter_sha256="starter")])):
                second.write_text(json.dumps(run | mismatch))
                with self.assertRaises(ValueError):
                    report(build, [first, second])

    def test_only_a_matched_improvement_on_both_providers_can_add_the_role_line(self):
        from story_decision import comparison, select
        scores = dict.fromkeys(comparison(), True)
        self.assertEqual(len(scores), 38)
        self.assertEqual(select(scores), "B")
        scores["codex", "B", "story-request", 1] = False
        self.assertEqual(select(scores), "B")
        scores["codex", "B", "story-request", 2] = False
        self.assertEqual(select(scores), "C")
        for key in (("claude", "C", "story-request", 1), ("codex", "C", "story-request", 3),
                    ("codex", "C", "story-defects", 1)):
            scores[key] = False
            self.assertEqual(select(scores), "hold")
            scores[key] = True
        scores.pop(("codex", "B", "story-request", 2))
        self.assertEqual(select(scores), "incomplete")


if __name__ == "__main__":
    unittest.main()
