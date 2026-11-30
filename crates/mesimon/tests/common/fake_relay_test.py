"""The stand-in relay's withdrawal verdict against mesimon-relay's contract
(T-1631, T-1629). Run: python3 -B -m unittest crates/mesimon/tests/common/fake_relay_test.py
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fake_relay import host_publish_verdict, unbound_control_verdict  # noqa: E402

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
    """A host publish against its control board's binding (T-1636, R5)."""

    def test_an_unbound_control_board_takes_the_team_board(self):
        self.assertEqual(host_publish_verdict(HOST, BOARD, None, {BOARD: board()}), (None, BOARD))

    def test_the_same_binding_is_taken_again(self):
        self.assertEqual(host_publish_verdict(HOST, BOARD, BOARD, {BOARD: board()}), (None, BOARD))

    def test_another_team_board_over_a_live_binding_is_refused(self):
        boards = {BOARD: board(), OTHER: board()}
        self.assertEqual(host_publish_verdict(HOST, OTHER, BOARD, boards), ("denied", None))

    def test_a_live_binding_outlives_a_publish_naming_none(self):
        self.assertEqual(host_publish_verdict(HOST, None, BOARD, {BOARD: board()}), (None, BOARD))

    def test_a_binding_to_a_deleted_board_takes_the_new_one(self):
        self.assertEqual(host_publish_verdict(HOST, OTHER, BOARD, {OTHER: board()}), (None, OTHER))

    def test_a_revoked_host_is_refused_for_either_board(self):
        boards = {BOARD: board(status="revoked"), OTHER: board()}
        self.assertEqual(host_publish_verdict(HOST, BOARD, None, boards), ("denied", None))
        self.assertEqual(host_publish_verdict(HOST, OTHER, BOARD, boards), ("denied", None))


if __name__ == "__main__":
    unittest.main()
