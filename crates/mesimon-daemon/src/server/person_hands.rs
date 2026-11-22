//! Writer entry for explicit changes to a ticket's hands for the person.
//! The session's UUID comes from its authenticated envelope. Crown-directed
//! raises continue through the existing wake and told-hand acknowledgement.
use super::{Daemon, Principal, Response};

#[allow(dead_code)] // Entry points await the builder's dispatch arms.
pub(super) enum Edit<'a> {
    Raise { reason: &'a str, id: Option<&'a str> },
    Withdraw { id: &'a str },
    Lower { id: &'a str },
}

impl Daemon {
    #[allow(dead_code)]
    pub(super) fn edit_person_hand(
        &mut self,
        _by: &Principal,
        _ticket: ulid::Ulid,
        _edit: Edit<'_>,
    ) -> Response {
        todo!("phase 1 authorize, persist and acknowledge a hand")
    }
}

#[cfg(test)]
mod phase1_contract;
