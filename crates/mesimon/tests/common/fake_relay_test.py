"""The stand-in relay's withdrawal verdict against mesimon-relay's contract
(T-1631, T-1629). Run: python3 -B -m unittest crates/mesimon/tests/common/fake_relay_test.py
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fake_relay import host_publish_verdict, unbound_control_verdict, welcome_verdict  # noqa: E402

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


if __name__ == "__main__":
    unittest.main()
