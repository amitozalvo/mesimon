# Plan template

Every `Planned` and `Proposal` ticket's plan fills these four sections before work starts. A
Direct fix skips them unless it grows into the files a Planned ticket would touch; a Direct
ticket the [Walk](WALKS.md) path rule triggers owes only a 3-6 row `Walk` note, not a plan. A plan
reviewer returns `REVISE PLAN` when a material risk has no concrete `input → expected outcome`
or no discriminating check.

## Invariants & Boundaries

The modules, schemas and wire commands the change touches, and the invariants that bind them:
the relevant lines of [`PROMISES.md`](PROMISES.md), [`AGENTS.md`](../AGENTS.md) and the
matching [`STALE-MAP.md`](STALE-MAP.md) blocks. Name the promise or authorization boundary a
change could move.

## Edge Cases

| ID | Actor + starting state | Action, failure or interleaving | Visible result | Forbidden side effect |
|----|------------------------|---------------------------------|----------------|-----------------------|
| E1 | e.g. person, card in REVIEW | e.g. daemon restarts mid-merge | e.g. card unchanged after restart | e.g. duplicate commit |

Cover, as they apply: lifecycle and restart, ordering and concurrency, mode, workspace, empty
and oversized inputs. Omit a category that is unreachable and say why in a few words.

## Review & Verification Tactics

| ID | Entry point + fixture | Pass/fail signal + negative control | Automated test or manual verifier (V row) | Who runs it, when, evidence retained |
|----|-----------------------|-------------------------------------|-------------------------------------------|--------------------------------------|
| R1 | e.g. `cargo test -p mesimon-core --lib x` with a two-card board | e.g. fails when the guard is removed | e.g. unit test `x::y` | e.g. worker, before delivery, test output in the note |
| V1 | e.g. real TUI, 80x24, one worker | e.g. frame shows the chip; absent without the change | V row for the standing `verifier` ticket | e.g. verifier, before merge or before `U`, screenshot on the ticket |

Each Edge Case ID maps to at least one row. An automated test is the default; a `V` row is only
for a real interactive TUI, CLI or Mesophon surface that a test cannot prove, and goes to the
standing `verifier` ticket. The `verifier` runs **before merge** for a golden or `person_hands`
change, and as the **handover walk before every `U`** ([`WALKS.md`](WALKS.md)); it is never an
after-merge step. `WALK PASS` gates both.

**Interaction Matrix.** Pick the Edge Case and V rows from these axes: ask field open or closed
· asker working, idle, idle on background tasks, asleep, failed · just after `U` with nothing
read yet · none (0 agents, 0 hands) or many (14+ closed hands) · 80x24 · Mesophon at phone and
desktop, relay unreachable, first paint when already paired.

## Remaining Uncertainty / Owner Decision

A list of what the plan could not settle and which of it is the person's to decide, or `None`.
