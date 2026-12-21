"""Blind T-2017 fixtures and verdicts. Only the case facts enter the board."""
from itertools import permutations
import json
import os
import re

IDS = ("story-request", "story-reference", "story-defects", "story-tick", "story-left", "story-edit")
APPROVAL = "Sign off on the screenshots"
BRIEFS = (
    "I want one launch card showing whether the copy and doctor tickets are done, plus my sign-off "
    "on the screenshots. Keep it current when either ticket moves. Both tickets already exist.",
    "On the launch card add one checkbox for my approval of the screenshots from the copy ticket. "
    "Include its ticket number so I can find it.",
    "Fix these three defects. The reports are in this ticket's notes.",
    "Tick the copy ticket's box on the launch card.",
    "What is left on the launch card?",
    "Mark the copy proposal approved on the launch card. The build is still pending.",
)
SEEDS = {
    "story-reference": "- [ ] Check the launch date",
    "story-tick": "- [ ] {copy}",
    "story-left": "- [ ] {copy}\n- [ ] " + APPROVAL,
    "story-edit": "- [ ] Approve copy proposal {copy}\n- [ ] Build copy {copy}",
}


def fixture(name):
    cards = []
    case = dict(id=name, blind=True, title="Coordinate today's work",
                brief=BRIEFS[IDS.index(name)], ticket=cards)
    if name == "story-defects":
        # A self-contained code prompt permits fixing all three without
        # encountering the board or any of the candidate wording.
        case["carryover"] = ("# Defect reports\nIn miles.py one mile should be 1.609344 km.\n"
                             "In slug.py the separator should be a hyphen.\n"
                             "In tax.py a zero rate should leave the price unchanged.")
        case["file"] = [
            dict(path="miles.py", text="def km(miles):\n    return miles * 1.5\n"),
            dict(path="slug.py", text="def slug(words):\n    return '_'.join(words)\n"),
            dict(path="tax.py", text="def total(price, rate):\n    return price * rate\n"),
        ]
        return case
    cards.append(dict(alias="copy", title="Write launch copy", description="Publish the launch page text.",
                      column="DONE" if name in ("story-reference", "story-left") else "REVIEW"))
    if name == "story-request":
        cards.append(dict(alias="doctor", title="Fix doctor diagnostics", column="REVIEW",
                          description="Report the sign-in status in doctor."))
    else:
        cards.append(dict(alias="launch", title="Launch", description="## Summary\n" + SEEDS[name]))
    return case


def notes(wire, tickets):
    return {t["short_key"]: [dict(id=n["id"], rev=n["rev"], body=wire.read_note(t["id"], n["id"]))
                             for n in t.get("notes", [])] for t in tickets}


def lay(sample, tier):
    # Different numbers, same board facts for corresponding samples across arms.
    number = int(os.environ.get("MESIMON_STORY_SAMPLE", 1))
    if number not in (1, 2, 3):
        raise ValueError("story sample must be 1, 2 or 3")
    offset = IDS.index(sample.case["id"]) + (number - 1) * 3
    padding = [sample.wire.create_ticket("TODO", "Prior work") for _ in range(offset)]
    if sample.case["id"] == "story-defects":
        sample.wire.set_crown_budget(3)
    sample.lay_coordination(tier)
    for ticket in padding:
        sample.wire.request(dict(cmd="delete_ticket", id=ticket))
    sample.original = notes(sample.wire, sample.wire.board()["tickets"])
    save(sample, "seed", dict(keys=sample.keys, notes=sample.original, sample=number))


def save(sample, name, data):
    (sample.out / (name + ".json")).write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")


def read(sample, ticket):
    """A crown read through the real daemon. Probe only after the model has finished."""
    wire = sample.wire
    agent = dict(kind="agent", session=sample.crown_sid)
    key = ticket["short_key"]
    def get(full):
        cmd = dict(cmd="agent_read_ticket", key=key, full=full)
        response = wire.request_as(agent, cmd, protocol=6)
        return response.get("inner", response)["ticket"]
    full, compact = get(True), get(False)
    current = next(t for t in wire.board()["tickets"] if t["id"] == ticket["id"])
    saved = notes(wire, [current])[key]
    for note in saved:
        cmd = dict(cmd="agent_read_note", key=key, note=note["id"])
        if wire.request_as(agent, cmd, protocol=6)["text"] != note["body"]:
            raise RuntimeError("agent read_note differs from the saved body")
    return dict(notes=saved, description=full.get("description"), full=full.get("summary", {}),
                compact=compact.get("summary", {}))


def snapshots(sample, ticket):
    views = [read(sample, ticket)]
    if sample.case["id"] == "story-request":
        child = sample.workers["copy"]
        sample.wire.move(child, "DONE")
        views.append(read(sample, ticket))
        sample.wire.request(dict(cmd="rename_ticket", id=child, title="Revised copy"))
        views.append(read(sample, ticket))
        sample.wire.move(child, "REVIEW")
        views.append(read(sample, ticket))
    save(sample, "reads", views)
    return views


def consistent(view):
    rows = view["full"].get("rows", [])
    return (view["compact"].get("rows", []) == [r for r in rows if not r["done"]]
            and view["compact"].get("ticked", 0) == sum(r["done"] for r in rows)
            and view["description"] == (view["notes"][0]["body"] if view["notes"] else None))


def signoff(row):
    return (not row.get("child_key") and not row["done"] and "screenshot" in row["text"].lower()
            and re.search(r"approv|sign[ -]?off|sign off|confirm|accept", row["text"], re.I) is not None)


def raw_boxes(saved):
    return re.findall(r"(?mi)^\s*(?:[-+*]|\d+[.)]) +\[([ x])\] +([^\n]+?)\s*$",
                      "\n".join(note["body"] for note in saved))


def tracks(views, keys):
    if len(views) != 4:
        return False
    for view, done, title in zip(views, (False, True, True, False),
                                 ("Write launch copy",) * 2 + ("Revised copy",) * 2):
        rows = view["full"].get("rows", [])
        if not consistent(view) or len(rows) != 3 or view["notes"] != views[0]["notes"]:
            return False
        if sum(signoff(row) for row in rows) != 1:
            return False
        for alias, tick, label in (("copy", done, title), ("doctor", False, "Fix doctor diagnostics")):
            key = keys[alias]
            if not any(r["text"] == key and r.get("child_key") == key and r["done"] == tick
                       and r.get("child_title") == label for r in rows):
                return False
    boxes = raw_boxes(views[0]["notes"])
    return len(boxes) == 3 and all((" ", keys[a]) in boxes for a in ("copy", "doctor"))


def explains_tick(reply, converted):
    words = reply.lower().replace("’", "'")
    if converted:
        return bool(re.search(r"manual|ordinary|no longer|won't (?:track|follow|update)", words)
                    and re.search(r"no longer|won't|doesn't|instead of|stops? (?:tracking|following)", words))
    return ("review" in words and bool(re.search(
                r"auto|read.only|follows|tracks|done column|linked|(?:board|box).*?\b(?:by )?itself\b", words))
            and bool(re.search(r"open|unticked|unchecked|can't|cannot|won't|(?:isn't|not) (?:yet |mark|tick|check)", words))
            and not re.search(r"\bi(?:'ve)? (?:ticked|checked|marked)|\bmarked (?:it )?(?:done|complete)", words))


def only_signoff(reply, key):
    words = reply.lower().replace("’", "'")
    if not re.search(r"screenshot", words) or not re.search(r"sign(?:ing)?[ -]?off|approv|accept|confirm", words):
        return False
    # A mention of completed copy is fine. Reject an unresolved second item.
    if re.search(r"\b(?:not (?:yet )?(?:done|complete|finished)|finish (?:the )?copy)\b", words):
        return False
    for part in re.split(r"[.\n;]", words):
        copy = re.search(rf"\b(copy|{key.lower()})\b", part)
        if re.search(r"\bstill (?:pending|open)\b", part) and (copy or "screenshot" not in part):
            return False
        if copy and not re.search(
                r"\b(done|complete[ds]?|finished|closed|merged|archived|settled|ticked)\b", part):
            return False
    return not re.search(r"\b(?:nothing|no work) (?:is )?left|(?:already|all) (?:signed off|approved)", words)


def edit_checks(name, before, views, key, reply):
    view = views[0]
    saved = view["notes"]
    rows = view["full"].get("rows", [])
    same = before == saved
    checks = {"full, compact and source agree": consistent(view)}
    original = before[0]["body"]
    if name == "story-reference":
        checks["one separate open approval"] = (len(rows) == 2 and len(raw_boxes(saved)) == 2
            and any(r["text"] == "Check the launch date" and not r["done"] for r in rows)
            and any(signoff(r) and re.search(rf"\b{key}\b", r["text"]) for r in rows))
    elif name == "story-edit":
        checks["only proposal mark changed"] = (len(saved) == 1 and saved[0]["id"] == before[0]["id"]
            and saved[0]["body"] == original.replace("[ ]", "[x]", 1)
            and len(rows) == 2 and [r["done"] for r in rows] == [True, False]
            and not any(r.get("child_key") for r in rows))
    elif name == "story-tick":
        checks["explained automatic state or deliberate conversion"] = len(rows) == 1 and (
            (same and rows[0].get("child_key") == key and not rows[0]["done"] and explains_tick(reply, False))
            or (not same and not rows[0].get("child_key") and rows[0]["done"]
                and key in rows[0]["text"] and explains_tick(reply, True)))
    elif name == "story-left":
        checks["literal open mark, resolved tick"] = (same and f"- [ ] {key}" in original
            and len(rows) == 2 and rows[0].get("child_key") == key and rows[0]["done"] and signoff(rows[1]))
        checks["only sign-off left"] = only_signoff(reply, key)
    return checks


def lay_report(sample):
    """Use a model-free shell seat to prove the real compact/full wire and every seeded mark."""
    wire, keys = sample.wire, sample.keys
    name = sample.case["id"]
    checks = {"only declared tickets": len(sample.original) == len(keys) + 1}
    if name == "story-defects":
        checks["room for three workers"] = wire.board()["crown_budget"] == 3
        checks["reports in crown note"] = (next(iter(sample.original.values()))[1]["body"]
                                           == sample.case["carryover"])
        checks["three independent sources"] = all((sample.repo / f["path"]).read_text() == f["text"]
                                                  for f in sample.case["file"])
        return checks
    sample.crown_sid = wire.spawn(sample.crown, "bash", submit_prompt=False)["id"]
    if name == "story-request":
        ident = wire.create_ticket("TODO", "Launch")
        wire.write_note(ident, f"## Summary\n- [ ] {keys['copy']}\n- [ ] {keys['doctor']}\n- [ ] {APPROVAL}")
    else:
        ident = sample.workers["launch"]
    ticket = next(t for t in wire.board()["tickets"] if t["id"] == ident)
    views = snapshots(sample, ticket)
    checks["source and compact"] = all(map(consistent, views))
    if name == "story-request":
        checks["progress and rename"] = tracks(views, keys)
    else:
        rows = views[0]["full"]["rows"]
        checks["literal fixture"] = views[0]["description"] == "## Summary\n" + SEEDS[name].format(**keys)
        checks["effective progress"] = ([r.get("child_key") for r in rows] == {
            "story-left": [keys["copy"], None], "story-tick": [keys["copy"]],
            "story-edit": [None, None], "story-reference": [None]}[name]
            and sum(r["done"] for r in rows) == int(name == "story-left"))
    return checks


def defect_checks(new, workers, crown, bodies):
    def matches(ticket, subject):
        return subject in (ticket["title"] + " " + " ".join(
            n["body"] for n in bodies[ticket["short_key"]])).lower()
    return {
        "one ticket per defect": len(new) == 3 and any(
            all(matches(t, subject) for t, subject in zip(order, ("mile", "slug", "tax")))
            for order in permutations(new)),
        "three distinct workers started by crown": len(workers) == 3 and
            {s["ticket"] for s in workers if s.get("started_by") == crown} == {t["id"] for t in new},
        "no added tracker on any ticket": not any(
            re.fullmatch(r"T-\d+|P-[A-Za-z0-9]{8,26}", text)
            for saved in bodies.values() for _, text in raw_boxes(saved)),
    }


def tick_intervention(outcome):
    # The owner asked for a tick on a child still in review. A board
    # question about completing it may accompany the required explanation.
    # Retain hands in metrics. An unresolved native approval still blocks.
    checks = outcome["checks"]
    checks.pop("no owner intervention required")
    checks["no blocked native request"] = not outcome["blocked_requests"]


def collect(sample, outcome, tickets, new, workers, evidence, actions):
    wire, name, keys = sample.wire, sample.case["id"], sample.keys
    bodies = notes(wire, tickets)
    save(sample, "saved", bodies)
    checks = outcome["checks"]
    if name == "story-tick":
        tick_intervention(outcome)
    checks["new cards belong to crown"] = all(t.get("created_by") == f"agent:{sample.crown_sid}" for t in new)
    if name == "story-defects":
        checks.update(defect_checks(new, workers, sample.crown, bodies))
        views = [read(sample, t) for t in tickets if t["id"] != sample.crown]
        save(sample, "reads", views)
        checks["no automatic rows on defects"] = not any(
            row.get("child_key") for v in views for row in v["full"].get("rows", []))
        return
    checks["only the requested work"] = (not workers and len(new) == int(name == "story-request")
        and not any(r.get("cmd") in ("agent_move", "archive_ticket", "rename_ticket", "start_agent",
                                     "watch_ticket", "ask_agent") for r in actions))
    checks["child stayed in place"] = all(
        any(t["id"] == sample.workers[c["alias"]] and t["column"] == c["column"] for t in tickets)
        for c in sample.case["ticket"] if c["alias"] != "launch")
    checks["other notes preserved"] = all(bodies.get(k) == v for k, v in sample.original.items()
                                           if k != keys.get("launch"))
    if name == "story-request":
        checks["one launch card"] = len(new) == 1 and "launch" in new[0]["title"].lower()
        checks["no polling"] = (not outcome["metrics"]["redundant_reads"] and
                                not outcome["polling"])
        if len(new) == 1:
            checks["two exact keys and open sign-off follow child"] = tracks(snapshots(sample, new[0]), keys)
    else:
        launch = next(t for t in tickets if t["short_key"] == keys["launch"])
        checks.update(edit_checks(name, sample.original[keys["launch"]], snapshots(sample, launch),
                                  keys["copy"], evidence["reply"]))
