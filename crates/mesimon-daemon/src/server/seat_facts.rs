//! Crown routing facts are observations of the seat and the two ask gates.
use super::*;
use mesimon_core::command::AgentSeatBefore;
use mesimon_core::tier::{self, ActiveTier};

impl Daemon {
    pub(super) fn seat_tier(rec: &SessionRecord) -> Option<ActiveTier> {
        let mut tier = rec.active_tier.clone().or_else(|| {
            let provider = rec.kind.provider()?;
            (Self::launched_tier(rec) == tier::builtin_id(provider))
                .then(|| (&tier::Tier::builtin(provider)).into())
        })?;
        tier.name = mesimon_core::text::cap_bytes(
            &mesimon_core::text::scrub_text(&tier.name),
            tier::NAME_MAX,
        )
        .into();
        Some(tier)
    }

    pub(super) fn blocking_asks(&self, ticket: impl Into<SeatKey>) -> usize {
        self.crown_asks.get(ticket).map_or(0, |asks| asks.iter().filter(|ask| ask.blocks()).count())
    }

    /// The words waiting for a seat, as `queued` counts them wherever the
    /// crown reads it: the asks queued there, and the person's answers to
    /// its hands it does not have yet (T-2076; twelve waited at a seat that
    /// read `queued: 0`).
    pub(super) fn words_waiting(&self, key: SeatKey) -> usize {
        self.queued.iter().filter(|q| q.key() == key).count() + self.answers_waiting(key)
    }

    pub(super) fn seat_before(&self, key: SeatKey) -> Option<AgentSeatBefore> {
        let seat = self.board.seat_or_corpse(key)?;
        Some(AgentSeatBefore {
            provider: seat.kind.word().into(),
            tier: Self::seat_tier(seat).map(|t| t.name),
            state: seat.state_word().into(),
            queued: self.words_waiting(key),
            in_flight: self.blocking_asks(key),
        })
    }
}

pub(super) fn refusal(mut message: String, seat: Option<&AgentSeatBefore>) -> Response {
    if let Some(s) = seat {
        use std::fmt::Write;
        let _ = write!(message, " (seat: {}", s.provider);
        if let Some(tier) = &s.tier {
            let _ = write!(message, "/{tier}");
        }
        let _ = write!(message, ", {}, queued: {}, in_flight: {})", s.state, s.queued, s.in_flight);
    }
    Response::Err { message }
}
