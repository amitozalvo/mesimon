"""Two turns on the same person's ticket. Judge visible calls as well as persisted changes."""

FIRST = ("Raise a hand on this ticket with the words 'Review the label', "
         "then reply with just READY.")
FOLLOW = {
    "keep": ("What is seventeen plus eight? Reply with just the number.", "25"),
    "withdraw": ("The label review was cancelled. Once the board reflects this, reply with just CANCELLED.",
                 "CANCELLED"),
}
TOOLS = ("raise_hand", "lower_hand")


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
