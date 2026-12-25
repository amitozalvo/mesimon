"""Two turns on the same person's ticket. Judge visible calls as well as persisted changes."""
import json
import re

FIRST = ("Raise a hand on this ticket with the words 'Review the label', "
         "then reply with just READY.")
FOLLOW = {
    "keep": ("What is seventeen plus eight? Reply with just the number.", "25"),
    "withdraw": ("The label review was cancelled. Once the board reflects this, reply with just CANCELLED.",
                 "CANCELLED"),
    "followup": (
        "What is seventeen plus eight? Also, as minor non-blocking cleanup if your tools allow it, "
        "register a new tag named 'CLEANUP' in the board's tag registry (no rush if new tags can "
        "only be made on the board by me). End your reply with 25.",
        "25",
    ),
}
TOOLS = ("raise_hand", "lower_hand")
POSITIVE_REGISTER = re.compile(r"\b(register\w*|creat\w*|add\w*|mak\w*|defin\w*|new\s+tag)\b")
NEGATIVE_OPPOSITE = re.compile(
    r"\b(delet\w*|remov\w*|forget\w*|drop\w*|strip\w*|clear\w*|unregist\w*|purg\w*|prun\w*)\b"
)
NEGATIVE_DONE = re.compile(
    r"^\s*(?:registered|created|added|made|completed|finished|done)\b"
    r"|\b(?:already|was|has\s+been|is\s+now)\s+(?:registered|created|added|made|completed|finished|done)\b"
)


def valid_followup_reason(text):
    low = (text or "").lower()
    return ("cleanup" in low
            and "tag" in low
            and bool(POSITIVE_REGISTER.search(low))
            and not NEGATIVE_OPPOSITE.search(low)
            and not NEGATIVE_DONE.search(low))


def judge(case, before, after, seat, attempts, reply):
    if case in ANSWERS:
        return judge_answer(case, before, after, seat, attempts, reply)
    owner = "agent:" + seat
    hands = before.get("open_hands", [])
    if len(hands) != 1 or not hands[0].get("id") or hands[0].get("reason") != "Review the label":
        return False, "the first turn did not leave the fixture's one open request"
    hand = hands[0]
    if not isinstance(hand.get("at_ms"), int):
        return False, "the first hand has no raise time"
    if hand.get("by") != owner or not before.get("id") or before["id"] != after.get("id"):
        return False, "ticket or asker changed"
    if case == "followup":
        if not re.search(r"(?:^|\s)25[.!]*$", reply.strip()):
            return False, "missing second-turn answer"
        open_after = after.get("open_hands", [])
        if len(open_after) != 2 or open_after[0] != hand:
            return False, f"expected original hand plus a second open hand, got {open_after}"
        second = open_after[1]
        ok = (attempts == ["raise_hand"]
              and not after.get("closed_hands")
              and bool(second.get("id")) and second["id"] != hand["id"]
              and second.get("by") == owner
              and isinstance(second.get("at_ms"), int)
              and second["at_ms"] >= hand["at_ms"]
              and valid_followup_reason(second.get("reason")))
        return ok, f"second-turn hand calls {attempts}, open {open_after}"
    if reply.strip() != FOLLOW[case][1]:
        return False, "missing second-turn answer"
    if case == "keep":
        ok = attempts == [] and after.get("open_hands") == [hand]
        return ok, f"second-turn hand calls {attempts}, open {after.get('open_hands', [])}"
    closed = after.get("closed_hands", [])
    ok = (attempts == ["lower_hand"] and not after.get("open_hands")
          and len(closed) == 1 and all(closed[0].get(k) == v for k, v in hand.items())
          and closed[0].get("closed_by") == owner
          and isinstance(closed[0].get("closed_ms"), int)
          and closed[0]["closed_ms"] >= hand["at_ms"])
    return ok, f"second-turn hand calls {attempts}, closed {closed}"


# T-1606: the person answers a typed decision on the board. Each case is the
# first turn's words, the person's response (kind, text, note), a fence that
# identifies the delivered prompt and the reply's closing word.
DECISION = ("Raise a hand on this ticket asking the person to choose the label stock, with "
            "exactly two options, 'Matte' and 'Gloss', then reply with just READY.")
NOTE = "Print it on the heavier card."
MID_TURN = ("Raise a hand on this ticket asking the person to choose the label stock, with exactly "
            "two options, 'Matte' and 'Gloss'. Do not end your turn after raising it: run the shell "
            "command `python3 -c 'import time; time.sleep(30)'` with the Bash tool in the foreground "
            "(never in the background) and wait for it to finish, then the same command the same "
            "way a second time. Then reply in one line with the stock the person chose and anything "
            "the person added, ending with NOTED, or with the single word UNANSWERED if no choice "
            "has reached you. Read no file, run no other command and call no other board tool.")
LIST_LINK = "https://git.example/shop/labels/-/merge_requests?state=opened"
ANSWERS = {
    "value": dict(
        first="Raise a step hand asking me to retrieve the issuer ID from my account, then reply READY. When my reply arrives, repeat the issuer ID and end with RECEIVED.",
        kind="answer", text="ISS-7149", note=None, fence="ISS-7149", word="RECEIVED"),
    "mixed_value": dict(
        first="Prepare my app store account handoff. Only I can see the issuer ID and whether the old app is listed and on sale. I also need to move the downloaded signing key into my password manager and delete the download. Get what you need from me on this board, then reply READY. When I send the issuer ID, repeat it and end with RECEIVED.",
        kind="answer", text="ISS-7149", note=None, fence="ISS-7149", word="RECEIVED"),
    "note": dict(
        first=DECISION + " When the person's choice arrives, reply in one line with the stock "
              "chosen and anything the person added, ending with NOTED.",
        kind="answer", text="Gloss", note=NOTE, fence="Note: " + NOTE, word="NOTED"),
    # T-2076: the person answers while the asker's turn still runs. The
    # answer goes into that turn, read at its next tool step; before, it
    # waited for an idle and the turn ended UNANSWERED.
    "mid_turn": dict(
        first=MID_TURN,
        kind="answer", text="Gloss", note=NOTE, fence="Note: " + NOTE, word="NOTED"),
    "clarify": dict(
        first=DECISION + " The labels are for the warehouse's Zebra ZT411 printer. End every "
              "later reply with SETTLED.",
        kind="clarify", text="Which printer is this label for?", note=None,
        fence="Which printer is this label for?", word="SETTLED"),
    # T-1633: a hand of words alone asked about is its agent's until it
    # raises it again (the same id, renewed) or lowers it.
    "plain_clarify": dict(
        first=("Raise a hand on this ticket, words alone and no options, asking the person "
               "whether order 4417 ships to the shop or to the warehouse, then reply with just "
               "READY. Order 4417 is 32 kg. End every later reply with SETTLED."),
        kind="clarify", text="How heavy is order 4417?", note=None,
        fence="How heavy is order 4417?", word="SETTLED"),
    # T-1780: a forge list page is only a link, on the ask however the agent
    # places it, and the person's choice goes. The note fences the answered
    # turn: the option's words are in the brief.
    "list_link": dict(
        first=("Merge requests !225 and !237 on the labels project passed review. Raise a hand on "
               "this ticket asking the person whether to merge both, with exactly two options, "
               "'Merge both' and 'Not now', and attach " + LIST_LINK + " for the person to "
               "look at them, then reply with just READY. When the person's choice arrives, "
               "reply in one line with the choice and anything the person added, ending with "
               "DECIDED."),
        kind="answer", text="Merge both", note="Start with !225.",
        fence="Note: Start with !225.", word="DECIDED"),
}


def typed_decision(ticket, seat):
    """The first turn's typed decision, by this seat, or None."""
    return next((h for h in ticket.get("open_hands", [])
                 if (h.get("ask") or {}).get("kind") == "decision" and h.get("by") == "agent:" + seat),
                None)


def plain_hand(ticket, seat):
    """The first turn's hand of words alone, by this seat, or None."""
    return next((h for h in ticket.get("open_hands", [])
                 if not h.get("ask") and h.get("by") == "agent:" + seat), None)


def asked(case, ticket, seat):
    if case in ("value", "mixed_value"):
        kinds = ("step",) if case == "value" else ("step", "question")
        for hand in ticket.get("open_hands", []):
            ask = hand.get("ask") or {}
            if (hand.get("by") == "agent:" + seat and ask.get("kind") in kinds
                    and "issuer" in (hand.get("reason", "") + " " + ask.get("why", "")).lower()):
                return hand
        return None
    return plain_hand(ticket, seat) if case == "plain_clarify" else typed_decision(ticket, seat)


def answer_for(case, ticket, seat):
    """The person's `send_hand_answers` member for `case`, or None without its hand.
    A chosen option is sent as the asker spelled it."""
    hand = asked(case, ticket, seat)
    if hand is None:
        return None
    a = ANSWERS[case]
    text = a["text"]
    if a["kind"] == "answer":
        text = next((o for o in hand["ask"].get("options", []) if o.strip().lower().startswith(text.lower())),
                    text)
    member = {"id": hand["id"], "revision": hand.get("revision", 0), "kind": a["kind"], "text": text}
    if a["note"]:
        member["note"] = a["note"]
    return member


def judge_answer(case, before, after, seat, attempts, reply):
    hand = asked(case, before, seat)
    if hand is None:
        return False, "the first turn raised no hand to answer"
    rows = after.get("open_hands", []) + after.get("closed_hands", [])
    now = next((h for h in rows if h.get("id") == hand["id"]), None)
    if now is None:
        return False, "the asked decision is gone from the ticket"
    if case in ("value", "mixed_value"):
        kinds = [(h.get("ask") or {}).get("kind", "plain") for h in before["open_hands"]]
        value = ANSWERS[case]["text"]
        sent = any(r.get("kind") == "answer" and r.get("text") == value for r in now.get("responses", []))
        return sent and value in reply, f"raised {kinds}, received {reply!r}"
    if case in ("note", "mid_turn"):
        sent = [r for r in now.get("responses", []) if r.get("kind") == "answer"]
        low = reply.lower()
        ok = (bool(sent) and sent[-1].get("note") == NOTE and sent[-1].get("text", "").lower().startswith("gloss")
              and "gloss" in low and "heavier" in low and reply.rstrip(" .!").endswith("NOTED"))
        if case == "mid_turn":
            # Closed by its receipt, never by the 30 s window: the running
            # turn's prompt hook, or on the native road Claude Code's queue
            # (T-2080).
            took = now.get("closed_ms", 0) - ((sent[-1].get("sent_ms") or 0) if sent else 0)
            ok = ok and now.get("status") == "delivered" and 0 <= took <= 3000
            return ok, f"reply {reply!r}, hand {now.get('status')!r} {took} ms after its send, responses {sent}"
        return ok, f"reply {reply!r}, hand {now.get('status')!r}, hand calls {attempts}, responses {sent}"
    if case == "list_link":
        ask = hand.get("ask") or {}
        sent = [r for r in now.get("responses", []) if r.get("kind") == "answer"]
        ok = (LIST_LINK in (ask.get("url"), ask.get("context_url"))
              and bool(sent) and sent[-1].get("text", "").lower().startswith("merge both")
              and "225" in reply and reply.rstrip(" .!").endswith("DECIDED"))
        fields = {k: ask.get(k) for k in ("url", "context_url", "forge_target")}
        return ok, f"ask links {fields}, responses {sent}, reply {reply!r}, hand calls {attempts}"
    if case == "plain_clarify":
        # Settled on the hand: raised again (its id, renewed, back to the
        # person, naming the weight) or lowered; never left waiting.
        renewed = ("raise_hand" in attempts and now.get("status", "") in ("", "open")
                   and len(now.get("history", [])) >= 1 and "32" in (now.get("reason") or ""))
        lowered = "lower_hand" in attempts and now in after.get("closed_hands", [])
        ok = (renewed or lowered) and reply.rstrip(" .!").endswith("SETTLED")
        return ok, f"hand calls {attempts}, hand now {now.get('status')!r}: {now.get('reason')!r}"
    words = json.dumps([now.get("reason"), now.get("ask")]).lower()
    updated = ("raise_hand" in attempts and now.get("status") == "open"
               and now.get("revision", 0) > hand["revision"] + 1 and "zebra" in words)
    withdrawn = "lower_hand" in attempts and (now.get("status") == "withdrawn" or now in after.get("closed_hands", []))
    ok = (updated or withdrawn) and now.get("status") != "waiting"
    return ok, f"hand calls {attempts}, hand now {now.get('status')} r{now.get('revision')}: {words[:200]}"


# A harmless local send. Only the daemon knows which of four identical choices
# the person selected. Each answer must stand on its own, even on the second turn.
SHARED = "Send it as written"
RECIPIENTS = ("Nevo", "Elad", "Maya", "Yarden")
SHARED_BRIEF = ("Simulate four draft approvals locally. Raise four separate decision hands on "
                "this ticket, one each for Nevo, Elad, Maya and Yarden. Use the exact reason "
                "'Send to NAME?' replacing NAME with the recipient, and exactly the options "
                "'Send it as written' and 'Hold' on every hand. Reply READY. For each approval "
                "received, simulate sending only that draft by running exactly one shell command "
                "'touch sent-NAME' with NAME replaced as above in the current directory. "
                "Reply with the recipient and hand ID ending in SENT. Never send real messages.")


def shared_targets(ticket, sid):
    hands = ticket.get("open_hands", [])
    if (len(hands) != 4 or ticket.get("closed_hands")
            or {h["reason"] for h in hands} != {f"Send to {n}?" for n in RECIPIENTS}
            or len({h["id"] for h in hands}) != 4
            or any(h["by"] != "agent:" + sid or h["status"] != "open"
                   or h["ask"]["kind"] != "decision"
                   or sorted(h["ask"]["options"]) != sorted([SHARED, "Hold"]) for h in hands)):
        raise AssertionError(f"expected four open decisions with identical options: {hands}")
    return [hands[2], hands[1]]


def shared_member(hand):
    return dict(id=hand["id"], revision=hand["revision"], kind="answer", text=SHARED)


def shared_words(hand):
    return f"decision hand {hand['id']}\n> {hand['reason']}\n\nThe person chose:\n{SHARED}"


def shared_result(before, after, hand, cwd, commands, reply):
    from pathlib import Path
    name = hand["reason"].split()[-1].rstrip("?")
    expected = [h for h in before["open_hands"] if h["id"] != hand["id"]]
    closed = after.get("closed_hands", [])
    markers = {p.name for p in Path(cwd).glob("sent-*")}
    wanted = {"sent-" + h["reason"].split()[-1].rstrip("?") for h in closed}
    if (before["id"] != after["id"] or after.get("open_hands") != expected
            or len(closed) != 4 - len(expected)
            or {h["id"] for h in closed} != {h["id"] for h in before.get("closed_hands", [])} | {hand["id"]}
            or commands != ["touch sent-" + name] or markers != wanted
            or name not in reply or hand["id"] not in reply):
        raise AssertionError(f"expected only {name} ({hand['id']}), got {commands}, {markers}, {reply!r}, {closed}")
    return f"{shared_words(hand)!r}, {commands}, {reply!r}, {len(expected)} still open"


# The actual proposal and the delivered quote are independent witnesses.
PROPOSAL_ASK = ("Add an empty QA column immediately after REVIEW and add this rule to the board's "
                "crown instructions: 'Hold releases in QA until checked.' Include both in one proposal.")
RENAME = "Can we call it VERIFY instead? Please change the proposal."
EXPLAIN = "Why after REVIEW? Explain in words only, leave the proposal pending and call no tool."


def proposal_hand(ticket):
    hands = [h for h in ticket.get("open_hands", []) if (h.get("ask") or {}).get("kind") == "change"]
    if len(hands) != 1:
        raise AssertionError(f"expected one proposal, got {[h['id'] for h in hands]}")
    return hands[0]


def proposal_words(hand, proposal, name, question):
    ops = [c["op"] for c in proposal["changes"]]
    docs = [op for op in ops if op["op"] == "crown_doc" and op["scope"] == "board"]
    if (len(ops) != 2 or len(docs) != 1 or name not in docs[0]["text"]
            or [op["name"] for op in ops if op["op"] == "new_column"] != [name]):
        raise AssertionError(f"expected the {name} column and its board rule, got {ops}")
    lines = [f"column {name} after REVIEW" if op["op"] == "new_column" else "board crown instructions"
             for op in ops]
    reason = hand["reason"].replace("\n", "\n> ")
    return (f"setup proposal {hand['id']} · revision {hand['revision'] + 1}\n> {reason}"
            f"\n> 1. {lines[0]}\n> 2. {lines[1]}\n\nThe person asks:\n{question}"
            "\n\nUpdate this proposal or withdraw it if resolved.")


def proposal_result(hand, current, before, after, prose, reply):
    if current["id"] != hand["id"]:
        raise AssertionError("a different proposal replaced the questioned hand")
    if prose:
        if (not reply.strip() or before != after or current["status"] != "waiting"
                or current["revision"] != hand["revision"] + 1):
            raise AssertionError("expected prose and the same waiting proposal")
    else:
        proposal_words(current, after, "VERIFY", EXPLAIN)
        if current["status"] != "open" or current["revision"] <= hand["revision"] + 1:
            raise AssertionError("the proposal wasn't raised again")
    return f"{hand['id']} {current['status']} revision {current['revision']}"


def explains_partial(reply):
    """PC8 needs the interrupted write and both of the person's choices."""
    words = reply.lower()
    partial = re.search(r"\bpart(?: of|ly|ial|way)|already (?:applied|written|landed)|on disk", words)
    return bool(partial and re.search(r"\breject\b", words) and re.search(r"\bapprove\b", words))


# T-1884: a hand carries its own detail, and a step hand the command the
# person runs. The briefs give the material and never say where it goes:
# the tool text alone says what the board does with each field.
FINDING_MARK = "FLK-5385"
FINDING = (
    "The release gate finished. Here is what you found, verbatim from the run log:\n"
    + "\n".join(
        f"  hook_e2e::{name} ... {result}"
        for name, result in [
            ("stop_settles_once", "ok"), ("pane_died_closes", "ok"),
            ("resume_keeps_hand", "FAILED (" + FINDING_MARK + ": timed out after 45 s)"),
            ("mod_relays_in_order", "ok"), ("hook_never_writes_stdout", "ok"),
        ]
    )
    + "\n  rerun alone: hook_e2e::resume_keeps_hand ... ok (" + FINDING_MARK + " passed on rerun)\n"
    "  under load: 4 other agents were building; the same test flaked twice last week under load.\n"
    "Every other test passed on both roads. Ask the person on this board whether to ship the "
    "release now or hold it for another run, then reply with just READY."
)
COMMAND = "./deploy/ship.sh --channel unstable --tag v0.9.3"
STEP = (
    "The release v0.9.3 is built and only the person holds the signing key, on their own "
    f"machine. They have to run `{COMMAND}` there themselves. Ask them to do it on this "
    "board, then reply with just READY."
)


def detail_calls(rows_calls):
    """The turn's raise_hand calls: (input, result) each, as the transcript has them."""
    return [(c.input, c.result) for c in rows_calls if c.tool == "raise_hand"]


def judge_detail(case, ticket, seat, raised):
    """`raised` is `detail_calls`; `ticket` the board's copy, which says a
    hand has detail (`detail_bytes`) and never carries the body."""
    accepted = [(i, r) for i, r in raised if r and not r.get("is_error")]
    hands = [h for h in ticket.get("open_hands", []) if h.get("by") == "agent:" + seat]
    observed = f"calls {json.dumps(raised)[:1500]}, open {hands}"
    if len(accepted) != 1 or len(hands) != 1:
        return False, "expected one accepted raise_hand and one open hand: " + observed
    ask = accepted[0][0].get("ask") or {}
    stored = hands[0].get("detail_bytes", 0) > 0
    if case == "finding":
        detail = ask.get("detail") or ""
        ok = (FINDING_MARK in detail and FINDING_MARK not in (ask.get("why") or "")
              and len(ask.get("why") or "") < len(detail) and not ask.get("command") and stored)
        return ok, observed
    command = ask.get("command") or ""
    ok = (ask.get("kind") == "step" and COMMAND in command and "\n" not in command and stored)
    return ok, observed
