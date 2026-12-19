//! PC8 uses the same review stamp as the board. Read the rig's snapshot and
//! proposal on stdin and describe one press. No connection to the daemon.
use anyhow::{bail, ensure, Result};
use mesimon_core::command::{Command, CrownScope, Response};
use mesimon_core::proposal::{self, ColRef, Doc, Op, World};

fn main() -> Result<()> {
    let (snapshot, read): (Response, Response) = serde_json::from_reader(std::io::stdin().lock())?;
    let Response::Board { board, machine_tiers, .. } = snapshot else { bail!("expected snapshot") };
    let Response::Proposal { ticket, hand, revision, proposal: p, .. } = read else {
        bail!("expected proposal")
    };
    // The persistent rig board starts without a board playbook. Only the
    // two fixture changes are eligible for this deliberately interrupted press.
    ensure!(board.is_crowned(ticket) && p.landed.is_empty() && p.changes.len() == 2);
    ensure!(p
        .changes
        .iter()
        .any(|c| matches!(&c.op, Op::CrownDoc { scope: CrownScope::Board, text }
        if text.trim() == "Hold releases in QA until checked.")));
    ensure!(p
        .changes
        .iter()
        .any(|c| matches!(&c.op, Op::NewColumn { name, after: Some(ColRef::Name(after)) }
        if name == "QA" && after == "REVIEW")));
    let empty = Doc::default();
    let world = World { board: &board, machine: &machine_tiers, global: empty, doc: empty };
    let plan = proposal::plan(&p, &proposal::kept(&p), &world);
    ensure!(plan.stands());
    let command = Command::ApplyProposal {
        ticket,
        hand,
        revision,
        digest: p.digest(),
        review_stamp: Some(proposal::shown_stamp(revision, &p, &plan, &world, false)),
        keep: p.keys(),
        note: None,
        operation: uuid::Uuid::new_v4(),
    };
    serde_json::to_writer(std::io::stdout().lock(), &command)?;
    Ok(())
}
