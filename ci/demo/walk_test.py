"""Frame regressions for the offline held-wake walk. Run with python3 -B ci/demo/walk_test.py."""
import unittest

from walk import check_held_wake


REASON = "Wake held · turn in progress"
RESET = "\x1b[0m"


def frames():
    for profile, crown, badge, card, reason in (
        ("truecolour", "♛", "\x1b[48;2;240;169;58m", "\x1b[48;2;240;169;58m",
         "\x1b[38;2;240;169;58m"),
        ("monochrome", "K", "\x1b[1;7m", "\x1b[0;7m", "\x1b[1m"),
    ):
        header = f" BOARD   repo {badge} !1 {RESET}  3 tickets"
        title = f" : Start here      {card}# ! {crown} Coordinate the release{RESET}"
        notice = f"                   {card}#   {reason}{REASON}{RESET}"
        yield profile, "\n".join((header, "", title, notice)), card, reason


class HeldWake(unittest.TestCase):
    def test_lit_crown(self):
        for profile, frame, _, _ in frames():
            with self.subTest(profile=profile):
                check_held_wake(frame)

    def test_regressions(self):
        for profile, frame, card, reason in frames():
            title_rows, notice = frame.rsplit("\n", 1)
            spinner = frame.replace("# ! ", "# ⠋ ")
            for defect, broken in (
                ("working spinner and plain reason", spinner.replace(reason + REASON, RESET + REASON)),
                ("working spinner", spinner),
                ("plain mark", frame.replace(card + "# !", RESET + "# !")),
                ("plain reason", frame.replace(reason + REASON, RESET + REASON)),
                ("reason loses emphasis halfway", frame.replace("turn in progress", RESET + "turn in progress")),
                ("reason on neighbouring card", title_rows + "\n" + notice.lstrip()),
                ("reason two rows lower", title_rows + "\n\n" + notice),
                ("no reason", title_rows),
                ("count outside header", "\n" + frame),
                ("plain count", frame.replace(" !1 ", RESET + " !1 ")),
                ("reason in unrelated ink", frame.replace(reason + REASON, RESET + "\x1b[38;2;1;2;3m" + REASON)),
            ):
                with self.subTest(profile=profile, defect=defect), self.assertRaises(AssertionError):
                    check_held_wake(broken)


if __name__ == "__main__":
    unittest.main()
