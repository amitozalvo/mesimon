"""The stand-in relay's withdrawal verdict against mesimon-relay's contract
(T-1631, T-1629). Run: python3 -B -m unittest crates/mesimon/tests/common/fake_relay_test.py
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fake_relay import (  # noqa: E402
    host_publish_verdict, live_binding, mail_offered, publish_effective, publish_held,
    take_host_publish, unbound_control_verdict, welcome_verdict, withheld_after)

BOARD = "aa" * 16
OTHER = "bb" * 16
HOST = "11" * 16


def board(status="active", role="owner"):
    return {"members": {HOST: {"role": role, "status": status}}}


class UnboundControlVerdict(unittest.TestCase):
    def test_an_unknown_control_board_is_not_found(self):
        self.assertEqual(unbound_control_verdict(None, BOARD, board(), {BOARD: {}}), "not_found")

    def test_bound_here_is_the_seats_to_decide(self):
        h = {"device": HOST, "team_board": BOARD}
        self.assertIsNone(unbound_control_verdict(h, BOARD, board(), {BOARD: {}}))

    def test_an_active_owners_unbound_board_is_locked(self):
        h = {"device": HOST, "team_board": None}
        self.assertEqual(unbound_control_verdict(h, BOARD, board(), {BOARD: {}}), "stale_revision")

    def test_bound_to_a_deleted_board_is_locked(self):
        h = {"device": HOST, "team_board": OTHER}
        self.assertEqual(unbound_control_verdict(h, BOARD, board(), {BOARD: {}}), "stale_revision")

    def test_bound_to_another_live_board_is_not_found(self):
        h = {"device": HOST, "team_board": OTHER}
        boards = {BOARD: {}, OTHER: {}}
        self.assertEqual(unbound_control_verdict(h, BOARD, board(), boards), "not_found")

    def test_a_revoked_or_non_owner_host_is_not_found(self):
        h = {"device": HOST, "team_board": None}
        for b in (board(status="revoked"), board(role="contributor"), {"members": {}}):
            self.assertEqual(unbound_control_verdict(h, BOARD, b, {BOARD: {}}), "not_found")


class HostPublishVerdict(unittest.TestCase):
    """A host publish against its control board's binding (T-1636, as
    mesimon-relay T-1635's `control_publish`)."""

    def test_an_unbound_control_board_takes_the_team_board(self):
        self.assertEqual(host_publish_verdict(HOST, BOARD, None, {BOARD: board()}),
                         (None, BOARD, False))

    def test_the_same_binding_is_taken_again(self):
        self.assertEqual(host_publish_verdict(HOST, BOARD, BOARD, {BOARD: board()}),
                         (None, BOARD, False))

    def test_another_team_board_over_a_live_binding_is_refused(self):
        boards = {BOARD: board(), OTHER: board()}
        self.assertEqual(host_publish_verdict(HOST, OTHER, BOARD, boards),
                         ("denied", None, False))

    def test_a_live_binding_outlives_a_publish_naming_none(self):
        self.assertEqual(host_publish_verdict(HOST, None, BOARD, {BOARD: board()}),
                         (None, BOARD, False))

    def test_a_binding_to_a_deleted_board_takes_the_new_one(self):
        self.assertEqual(host_publish_verdict(HOST, OTHER, BOARD, {OTHER: board()}),
                         (None, OTHER, False))

    def test_naming_a_deleted_board_again_is_refused(self):
        self.assertEqual(host_publish_verdict(HOST, BOARD, BOARD, {}), ("denied", None, False))

    def test_naming_a_board_never_shared_is_refused(self):
        self.assertEqual(host_publish_verdict(HOST, OTHER, None, {BOARD: board()}),
                         ("denied", None, False))

    def test_naming_a_board_the_host_does_not_own_in_full_is_refused(self):
        pending = {"members": {HOST: {"role": "owner", "status": "active",
                                      "standing": "pending_link"}}}
        for b in (board(role="contributor"), pending, {"members": {}}):
            self.assertEqual(host_publish_verdict(HOST, BOARD, None, {BOARD: b}),
                             ("denied", None, False))

    def test_a_host_revoked_from_its_bound_board_is_refused_and_purged(self):
        boards = {BOARD: board(status="revoked"), OTHER: board()}
        self.assertEqual(host_publish_verdict(HOST, OTHER, BOARD, boards),
                         ("denied", None, True))
        self.assertEqual(host_publish_verdict(HOST, None, BOARD, boards),
                         ("denied", None, True))

    def test_a_revoked_host_naming_its_board_unbound_is_refused(self):
        boards = {BOARD: board(status="revoked")}
        self.assertEqual(host_publish_verdict(HOST, BOARD, None, boards),
                         ("denied", None, False))


class WelcomeVerdict(unittest.TestCase):
    """T-1653: a host's welcome reaches only a browser its list names."""
    PHONE = "22" * 16

    def test_a_listed_browser_is_welcomed(self):
        h = {"devices": {self.PHONE}}
        self.assertTrue(welcome_verdict(BOARD, h, {"board": BOARD, "device": self.PHONE}))

    def test_a_browser_not_listed_yet_is_not(self):
        h = {"devices": set()}
        self.assertFalse(welcome_verdict(BOARD, h, {"board": BOARD, "device": self.PHONE}))

    def test_a_peer_of_another_board_is_not(self):
        h = {"devices": {self.PHONE}}
        self.assertFalse(welcome_verdict(BOARD, h, {"board": OTHER, "device": self.PHONE}))

    def test_no_peer_or_no_board_is_not(self):
        h = {"devices": {self.PHONE}}
        self.assertFalse(welcome_verdict(BOARD, h, None))
        self.assertFalse(welcome_verdict(None, h, {"board": None, "device": self.PHONE}))


class PublishEffective(unittest.TestCase):
    """T-1665 (as mesimon-relay T-1664): what a `host` publish is taken with."""
    PHONE, TABLET = "22" * 16, "33" * 16

    def test_nothing_withheld_takes_the_list(self):
        self.assertEqual(publish_effective([self.TABLET, self.PHONE], {}, {}, {}),
                         ([self.PHONE, self.TABLET], set()))

    def test_a_withdrawn_browser_listed_again_stays_out(self):
        self.assertEqual(publish_effective([self.PHONE, self.TABLET], {self.TABLET: 5}, {}, {}),
                         ([self.PHONE], set()))

    def test_a_pairing_by_an_invite_listed_before_the_withdrawal_stays_out(self):
        self.assertEqual(
            publish_effective([self.TABLET], {self.TABLET: 5}, {"h": 4}, {self.TABLET: ["h"]}),
            ([], set()))

    def test_a_pairing_by_an_invite_listed_after_it_is_re_admitted(self):
        self.assertEqual(
            publish_effective([self.TABLET], {self.TABLET: 5}, {"h": 6}, {self.TABLET: ["h"]}),
            ([self.TABLET], {self.TABLET}))

    def test_another_browsers_pairing_re_admits_nothing(self):
        self.assertEqual(
            publish_effective([self.TABLET], {self.TABLET: 5}, {"h": 6}, {self.PHONE: ["h"]}),
            ([], set()))

    def test_an_invite_never_listed_re_admits_nothing(self):
        self.assertEqual(
            publish_effective([self.TABLET], {self.TABLET: 5}, {}, {self.TABLET: ["h"]}),
            ([], set()))

    def test_a_withheld_browser_is_not_welcomed(self):
        effective, _ = publish_effective([self.TABLET], {self.TABLET: 5}, {}, {})
        h = {"devices": set(effective)}
        self.assertFalse(welcome_verdict(BOARD, h, {"board": BOARD, "device": self.TABLET}))


class WithheldAfter(unittest.TestCase):
    """Carbon review B2: a publish that leaves a withheld browser out lets
    go of its withholding, so the list after re-admits it."""
    PHONE, TABLET = "22" * 16, "33" * 16

    def test_a_browser_left_out_is_held_out_no_more(self):
        self.assertEqual(withheld_after({self.PHONE: 5}, [], set()), {})

    def test_a_browser_listed_again_stays_held_out(self):
        self.assertEqual(withheld_after({self.PHONE: 5}, [self.PHONE], set()), {self.PHONE: 5})

    def test_a_re_admitted_browser_is_held_out_no_more(self):
        self.assertEqual(withheld_after({self.PHONE: 5}, [self.PHONE], {self.PHONE}), {})

    def test_left_out_then_listed_is_served(self):
        held = withheld_after({self.PHONE: 5}, [self.TABLET], set())
        self.assertEqual(publish_effective([self.PHONE], held, {}, {}), ([self.PHONE], set()))


class HeldPublish(unittest.TestCase):
    """T-1669, as mesimon-relay T-1668: a held publish lets go of nothing;
    a bound board's host reading below the seat's rules is held."""

    def record(self):
        return {"invites": {"old"}, "devices": {"phone", "tablet"},
                "withheld_at": {"laptop": 3}, "invites_seen": {"old": 1},
                "shelves": {"phone": {"x": 1}, "laptop": {"y": 2}},
                "mail": {"m1": {"stage": "waiting"}}}

    def clock(self):
        n = [10]

        def tick():
            n[0] += 1
            return n[0]
        return tick

    def test_a_host_saying_hold_is_held(self):
        self.assertTrue(publish_held(True, 3, BOARD))
        self.assertTrue(publish_held(True, 0, None))

    def test_a_bound_host_below_the_rules_is_held(self):
        self.assertTrue(publish_held(False, 0, BOARD))
        self.assertTrue(publish_held(False, 2, BOARD))
        self.assertFalse(publish_held(False, 3, BOARD))

    def test_an_unbound_solo_board_without_a_reader_is_taken(self):
        self.assertFalse(publish_held(False, 0, None))

    def test_a_held_publish_lets_go_of_nothing(self):
        h = self.record()
        wire = {"hold": True, "reader": 3, "devices": [], "invites": []}
        self.assertEqual(take_host_publish(h, wire, BOARD, {}, self.clock()), [])
        self.assertEqual(h["devices"], set())
        self.assertEqual(h["invites"], set())
        self.assertEqual(h["withheld_at"], {"laptop": 3})
        self.assertEqual(h["invites_seen"], {"old": 1})
        self.assertEqual(set(h["shelves"]), {"phone", "laptop"})
        self.assertEqual(h["mail"], {"m1": {"stage": "waiting"}})

    def test_an_older_bound_host_listing_its_grants_is_held(self):
        h = self.record()
        wire = {"devices": ["phone", "laptop"], "invites": ["new"]}
        self.assertEqual(take_host_publish(h, wire, BOARD, {}, self.clock()), [])
        self.assertEqual(h["withheld_at"], {"laptop": 3})
        self.assertNotIn("new", h["invites_seen"])

    def test_an_active_omission_after_a_hold_lets_go(self):
        h = self.record()
        tick = self.clock()
        take_host_publish(h, {"hold": True, "reader": 3}, BOARD, {}, tick)
        wire = {"reader": 3, "devices": ["phone"], "invites": []}
        self.assertEqual(take_host_publish(h, wire, BOARD, {}, tick), ["phone"])
        self.assertEqual(h["withheld_at"], {})
        self.assertEqual(set(h["shelves"]), {"phone"})

    def test_an_unshared_boards_binding_holds_no_solo_publish(self):
        """Carbon B1: a binding kept after its team board was unshared is
        no live binding, so a solo publish at reader 0 is taken."""
        self.assertEqual(live_binding(BOARD, {BOARD: board()}), BOARD)
        self.assertIsNone(live_binding(BOARD, {}))
        self.assertIsNone(live_binding(None, {BOARD: board()}))
        h = self.record()
        wire = {"devices": ["phone"], "invites": []}
        self.assertEqual(
            take_host_publish(h, wire, live_binding(BOARD, {}), {}, self.clock()), ["phone"])
        self.assertEqual(h["devices"], {"phone"})

    def test_a_retirement_at_the_rules_prunes(self):
        h = self.record()
        wire = {"reader": 3, "devices": [], "invites": []}
        self.assertEqual(take_host_publish(h, wire, BOARD, {}, self.clock()), [])
        self.assertEqual(h["withheld_at"], {})
        self.assertEqual(h["shelves"], {})


class MailOffered(unittest.TestCase):
    def mail(self):
        return {"w": {"stage": "waiting"}, "s": {"stage": "sent"},
                "a": {"stage": "answered"}, "g": {"stage": "gone"}}

    def test_a_collect_offers_unanswered_mail_again(self):
        mail = self.mail()
        self.assertEqual(sorted(mail_offered(mail, True)), ["s", "w"])
        self.assertEqual(mail["w"]["stage"], "sent")
        self.assertEqual(mail["a"]["stage"], "answered")

    def test_a_live_push_sends_only_what_waits(self):
        self.assertEqual(mail_offered(self.mail(), False), ["w"])


if __name__ == "__main__":
    unittest.main()
