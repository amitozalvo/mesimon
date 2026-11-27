"""Two turns on the same person's ticket. Judge visible calls as well as persisted changes."""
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
