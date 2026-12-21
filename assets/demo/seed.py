#!/usr/bin/env python3
"""Seed the demo board, or stop its daemon, over the daemon's own socket.

Usage: seed.py board <repo> [tape]   create the tape's tickets (demo's by
                                     default) and start the background
                                     agent on one of them
       seed.py prs <repo>            print where each ticket and its pull
                                     requests stand (a failed prs take)
       seed.py costs <repo>          write the cost take's ledger, with the
                                     daemon down
       seed.py start <repo> <tape>   start the tape's agents on a board laid
                                     earlier
       seed.py stop <repo>           shut the demo daemon down

Speaks the wire protocol the TUI speaks: newline-delimited JSON
`{"principal", "command"}` envelopes to `orch.sock`, a `hello` first.
"""

import hashlib
import json
import os
import random
import re
import secrets
import socket
import subprocess
import sys
import time

# The ticket the recording drives. `stub-claude.py` keys its script off this
# title, and it is created first so the board's cursor starts on it.
DEMO = "Stats as JSON"
BUSY = "Rate limiting"

TICKETS = [
    # (column, title, tag, description)
    ("TODO", DEMO, "FEATURE",
     "Scripts scrape the stats table. Print the same numbers as JSON when "
     "--json is passed, one object per link."),
    ("TODO", "Expire old links", "FEATURE",
     "A link nobody clicked for 30 days should 404 and free its slug."),
    ("TODO", "Document config", None,
     "Every key in shortlink.toml, its default, and an example."),
    ("IN PROGRESS", BUSY, "FEATURE",
     "At most 20 new links a minute per client IP; answer 429 past that."),
    ("REVIEW", "Fix slash 404", "BUG",
     "GET /abc/ should redirect like GET /abc."),
    ("DONE", "Set up CI", None, "Run the tests on every push."),
]

# needs-you.tape: one ordinary ticket whose agent is at work when the take
# opens, beside the busy one. It raises two hands for the person, a
# decision and a question, and its card lights (stub-claude.py, `needs`).
NEEDS = "Export as CSV"
NEEDS_BOARD = [
    ("TODO", "Expire old links", "FEATURE",
     "A link nobody clicked for 30 days should 404 and free its slug."),
    ("TODO", "Document config", None,
     "Every key in shortlink.toml, its default, and an example."),
    ("IN PROGRESS", NEEDS, "FEATURE",
     "Every link with its clicks, as CSV, for the spreadsheet people."),
    ("IN PROGRESS", BUSY, "FEATURE",
     "At most 20 new links a minute per client IP; answer 429 past that."),
    ("REVIEW", "Fix slash 404", "BUG",
     "GET /abc/ should redirect like GET /abc."),
    ("DONE", "Set up CI", None, "Run the tests on every push."),
]

# search.tape: a TODO column longer than the screen, so the ticket the tape
# looks for, the last one, starts below the fold. `csv` narrows the picker
# 15, 9, 4, 1 as it is typed; a new title must keep that true.
SEARCH = [
    ("TODO", "Custom slugs", "FEATURE", "Let a link ask for its own slug."),
    ("TODO", "Expire old links", "FEATURE",
     "A link nobody clicked for 30 days should 404 and free its slug."),
    ("TODO", "Document config", None,
     "Every key in shortlink.toml, its default, and an example."),
    ("TODO", "QR code per link", "FEATURE", "An SVG QR code at /<slug>.svg."),
    ("TODO", "Admin login", "FEATURE", "Protect /admin with a password."),
    ("TODO", "Double redirect", "BUG",
     "A slug that points at another slug redirects twice."),
    ("TODO", "Clicks per day", "FEATURE", "A per-day breakdown in stats."),
    ("TODO", "Trim slug spaces", "BUG", "' abc' and 'abc' are two slugs."),
    ("TODO", "Bulk import", "FEATURE", "Shorten every URL in a text file."),
    ("TODO", "API keys", "FEATURE", "One key per script, revocable."),
    ("TODO", "Webhook on click", "FEATURE", "POST to a URL on every click."),
    ("TODO", "Export as CSV", "FEATURE",
     "Every link with its clicks, as CSV, for the spreadsheet people."),
    ("IN PROGRESS", BUSY, "FEATURE",
     "At most 20 new links a minute per client IP; answer 429 past that."),
    ("REVIEW", "Fix slash 404", "BUG",
     "GET /abc/ should redirect like GET /abc."),
    ("DONE", "Set up CI", None, "Run the tests on every push."),
]

# The reddit take's crown ("Plan 1.0", REDDIT_BOARD below).
CROWN = "Plan 1.0"

# reddit.tape: the crown board with the demo ticket in TODO. The person
# starts DEMO from its card (Shift+Enter), crowns the idle agent and tells
# it what to do; the crown files two tickets and starts "Custom slugs". The
# demo's agent raises its hand to the person, who answers from the card;
# the crown's worker asks the crown, which answers it; the merge train lands
# both. "Expire old links" is absent, so the crown starts "Custom slugs",
# and nothing waits in IN PROGRESS with no agent on it: that is a staged
# thing (the author, T-1125). The crown's agent has read the board and
# ended its turn before the take opens (`settled`).
REDDIT_BOARD = [
    ("TODO", DEMO, "FEATURE",
     "Scripts scrape the stats table. Print the same numbers as JSON when "
     "--json is passed, one object per link."),
    ("TODO", "Custom slugs", "FEATURE",
     "Let a user pick the slug instead of getting a random one."),
    ("TODO", "Document config", None,
     "Every key in shortlink.toml, its default, and an example."),
    ("IN PROGRESS", CROWN, "MILESTONE", "Decide what 1.0 needs, and file it."),
    ("REVIEW", "Fix slash 404", "BUG",
     "GET /abc/ should redirect like GET /abc."),
    ("DONE", "Set up CI", None, "Run the tests on every push."),
]

# ticket-page.tape: the demo's board, with one card whose agent has already
# left a note on it. The title is this board's own: stub-claude.py keys the
# note-writing turn off it, and the crown clip starts a working agent on
# "Expire old links". The description is one editor row and ends in a
# newline, as a file does, so the tape's Down lands on the line under it.
NOTED = "Retire old links"
PAGE_BOARD = [
    (c, NOTED, g, "A link nobody clicked in 30 days should 404.\n")
    if t == "Expire old links" else (c, t, g, d)
    for c, t, g, d in TICKETS
]

# prs.tape: a board that merges through pull requests, read off a forge
# that is forge.py (a stand-in `gh`), with an environment column for each
# place a merge goes. IN PROGRESS holds a card until its pipeline passes,
# REVIEW until a teammate merges it on the forge, STAGING and PRODUCTION
# take it as the merge reaches them. The crown ("Ship 1.1") starts the two
# TODO tickets with a worker each before the take opens; one worker's PR
# fails its pipeline, which wakes the crown, which sends the worker back.
# The cards already past REVIEW carry pull requests of their own, named
# under a Summary in a note, as an agent names a PR it opened: PRS says
# where each one's clock stands when the board opens.
PRS_CROWN = "Ship 1.1"
# A board with a crown gives it a column of its own, stacked under TODO:
# the crown's card is filed there and never leaves, since a new column
# moves nothing when its agent starts or ends a turn.
CROWNS = "CROWN"
PRS_BOARD = [
    ("TODO", "Rate limiting", "FEATURE",
     "At most 20 new links a minute per client IP; answer 429 past that."),
    ("TODO", "Fix slash 404", "BUG",
     "GET /abc/ should redirect like GET /abc."),
    ("TODO", "Webhook on click", "FEATURE", "POST to a URL on every click."),
    ("TODO", "Clicks per day", "FEATURE", "A per-day breakdown in stats."),
    ("TODO", "Document config", None,
     "Every key in shortlink.toml, its default, and an example."),
    ("IN PROGRESS", PRS_CROWN, "MILESTONE",
     "Run the 1.1 sprint: start what is open, hear the forge, keep it moving."),
    ("IN PROGRESS", "Admin login", "FEATURE", "Protect /admin with a password."),
    ("REVIEW", "Bulk import", "FEATURE", "Shorten every URL in a text file."),
    ("STAGING", "Export as CSV", "FEATURE",
     "Every link with its clicks, as CSV, for the spreadsheet people."),
    ("PRODUCTION", "QR code per link", "FEATURE", "An SVG QR code at /<slug>.svg."),
    ("PRODUCTION", "Set up CI", None, "Run the tests on every push."),
]
# pull-requests.tape: the same board with the crown in its own column, and
# "Export as CSV" already in PRODUCTION. The long take keeps its crown in
# IN PROGRESS: its TODO is collapsed to fit its cells, and a column stacked
# under a collapsed one folds with it.
PULL_BOARD = [(CROWNS if t == PRS_CROWN else "PRODUCTION" if t == "Export as CSV" else c, t, g, d)
              for c, t, g, d in PRS_BOARD]
# Each card's pull request on the stand-in forge (forge.py): `ago` is the
# seconds since its last push when the take opens, `run_s` how long
# its pipeline runs, `merge_after` the seconds from green to a teammate's
# merge (None: nobody merges it in the take), `deploy` the seconds from the
# merge to each environment. Admin login goes green, merges and deploys
# during the take; Export as CSV reaches production during it.
PRS = {
    "Admin login": dict(number=40, ago=2, run_s=16, review="APPROVED", merge_after=6,
                        deploy={"staging": 6, "production": 12}),
    "Bulk import": dict(number=39, ago=60, run_s=5, review="REVIEW_REQUIRED",
                        merge_after=None, deploy={}),
    "Export as CSV": dict(number=38, ago=120, run_s=5, review="APPROVED", merge_after=1,
                          deploy={"staging": 2, "production": 150}),
    "QR code per link": dict(number=37, ago=600, run_s=5, review="APPROVED", merge_after=1,
                             deploy={"staging": 2, "production": 5}),
    "Set up CI": dict(number=35, ago=900, run_s=5, review="APPROVED", merge_after=1,
                      deploy={"staging": 2, "production": 5}),
}
PR_URL = "https://github.com/demo/shortlink/pull/{}"
# pull-requests.tape, the README's take of the same board in a third of the
# time: Admin login's pipeline passes 3 s in, a teammate merges it 3 s
# later, and it is on staging and in production 2 s and 7 s after that.
# The five seconds between are more than two of the board's reads of the
# forge: with three, a slow read took both deploys at once and the card
# went past STAGING without stopping. "Export as CSV" was in production
# long before the take, and is seeded there (`PULL_BOARD`): left on staging
# it is carried by Admin login's production deploy, the two land in
# PRODUCTION in one read, and which of them is on top differs from take to
# take. Its production deploy is also the newest one when the board first
# reads the forge, after staging's newest. A card names the environment its
# merge reached last, and for a merge first seen in both the board orders
# them by each environment's newest deployment: with production's the
# older, the cards seeded in PRODUCTION read "in staging".
PRS_SHORT = {"Admin login": dict(run_s=5, merge_after=3,
                                 deploy={"staging": 2, "production": 7}),
             "Export as CSV": dict(deploy={"staging": 2, "production": 5})}
# columns.tape: a board that merges through merge requests, on a GitLab
# project that is forge.py again (a stand-in `glab`), whose columns end at
# REVIEW. "Admin login" was merged before the take and waits there; "Bulk
# import" is open and waits for its review. The take adds PRODUCTION and
# sets it to take a card deployed to production, and the forge then deploys
# Admin login's merge: `deploy_ruled` is the seconds after the board's
# column file first names the environment.
MR_BOARD = [
    ("TODO", "Webhook on click", "FEATURE", "POST to a URL on every click."),
    ("TODO", "Clicks per day", "FEATURE", "A per-day breakdown in stats."),
    ("TODO", "Document config", None,
     "Every key in shortlink.toml, its default, and an example."),
    ("IN PROGRESS", BUSY, "FEATURE",
     "At most 20 new links a minute per client IP; answer 429 past that."),
    ("REVIEW", "Bulk import", "FEATURE", "Shorten every URL in a text file."),
    ("REVIEW", "Admin login", "FEATURE", "Protect /admin with a password."),
]
MRS = {
    "Admin login": dict(number=40, ago=600, run_s=5, review="APPROVED", merge_after=1,
                        deploy={}, deploy_ruled={"production": 1}),
    "Bulk import": dict(number=39, ago=60, run_s=5, review="REVIEW_REQUIRED",
                        merge_after=None, deploy={}),
}
MR_URL = "https://gitlab.com/demo/shortlink/-/merge_requests/{}"
# The takes on a board that merges on a forge, the stand-in one.
FORGE = {"prs", "pull-requests", "columns"}

# crown-page.tape: the crown's own ticket page. The crown ("Release 1.0")
# is crowned and started before the take: its first turn starts a worker on
# each of the two tickets left for 1.0 and raises a hand for the person, a
# decision with two choices, so its card is lit when the take opens. It
# works in the shared checkout (`IN_CHECKOUT`), with no branch of its own. The
# workers work during the take (stub-claude.py, `go`), and each one's
# finished turn wakes the crown while its page is open.
PAGE_CROWN = "Release 1.0"
CROWN_PAGE_BOARD = [
    ("TODO", "Health check", "FEATURE",
     "GET /healthz answers 200 while the store is reachable."),
    ("TODO", "Release notes", None,
     "What changed since 0.9, for the release page."),
    ("TODO", "Custom slugs", "FEATURE",
     "Let a user pick the slug instead of getting a random one."),
    ("TODO", "Document config", None,
     "Every key in shortlink.toml, its default, and an example."),
    (CROWNS, PAGE_CROWN, "MILESTONE",
     "Ship 1.0: start what is left, and ask me before anything is tagged."),
    ("DONE", "Fix slash 404", "BUG",
     "GET /abc/ should redirect like GET /abc."),
    ("DONE", "Set up CI", None, "Run the tests on every push."),
]

# crown.tape: the crown-page board a moment earlier. "Release 1.0" waits in
# CROWN with its brief, and no agent is at work. The take crowns it with ^o
# and starts it; its first turn starts a worker on each of two tickets and
# raises its hand for the person.
CROWN_BOARD = CROWN_PAGE_BOARD

# hands-on.tape: the crown take's board with no crown on it. The person
# starts the two tickets the crown would have, answers the hand one of
# them raises and merges the other.
HANDS_BOARD = [row for row in CROWN_PAGE_BOARD if row[1] != PAGE_CROWN]

# cost.tape: the same project some days in, so every card that was worked
# has a cost. COSTS says what each ticket's agents used, as (hours ago,
# model, input, cache read, output) rows; `costs` writes them into the
# daemon's ledger. "Rate limiting" is the large one, and the one at work.
COST_BOARD = [
    ("TODO", "Custom slugs", "FEATURE",
     "Let a user pick the slug instead of getting a random one."),
    ("TODO", "Document config", None,
     "Every key in shortlink.toml, its default, and an example."),
    ("IN PROGRESS", BUSY, "FEATURE",
     "At most 20 new links a minute per client IP; answer 429 past that."),
    ("REVIEW", "Expire old links", "FEATURE",
     "A link nobody clicked for 30 days should 404 and free its slug."),
    ("REVIEW", "Fix slash 404", "BUG",
     "GET /abc/ should redirect like GET /abc."),
    ("DONE", DEMO, "FEATURE",
     "Print the stats table as JSON when --json is passed, one object per link."),
    ("DONE", "Set up CI", None, "Run the tests on every push."),
]


def cost_rows():
    """Each costed ticket's hours. The large ticket was worked most days of
    the last three weeks and most hours of today, so its chart has bars by
    the hour, the day and the week; the others a day or two each."""
    roll = random.Random(1969)
    opus, sonnet, haiku = "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"
    big = []
    for day in range(0, 19):
        if day in (5, 6, 12, 13):
            continue
        for hour in range(0, 11) if day == 0 else roll.sample(range(8, 20), roll.randint(2, 6)):
            ago = hour if day == 0 else day * 24 + hour
            size = roll.uniform(0.3, 1.0) * (1.6 if day == 0 and hour in (2, 3, 7) else 1.0)
            big.append((ago, opus, int(90_000 * size), int(2_400_000 * size), int(38_000 * size)))
    small = lambda days, model, size: [
        (d * 24 + h, model, int(60_000 * size), int(900_000 * size), int(22_000 * size))
        for d in days for h in (3, 4, 6)]
    return {
        BUSY: big,
        "Expire old links": small((1, 2, 3), sonnet, 1.5),
        "Fix slash 404": small((1,), sonnet, 0.7),
        DEMO: small((4, 7), sonnet, 1.1),
        "Set up CI": small((15,), haiku, 2.0),
    }


# tiers.tape: the three tiers a person saved, each an agent, a model, an
# effort and their own words on when to use it.
TIERS = [
    ("quick", "claude_code", "claude-haiku-5-5", "low", "docs, renames and one-file fixes"),
    ("build", "claude_code", "claude-sonnet-5-5", "medium", "features and bug fixes with tests"),
    ("deep", "codex", "gpt-6.3-astra", "high", "refactors across modules, and anything in the store"),
]

# agent.tape steps into BUSY's agent, so it needs no board of its own; nor
# does tiers.tape.
BOARDS = {"demo": TICKETS, "agent": TICKETS, "search": SEARCH,
          "crown": CROWN_BOARD, "ticket-page": PAGE_BOARD, "reddit": REDDIT_BOARD,
          "prs": PRS_BOARD, "pull-requests": PULL_BOARD, "crown-page": CROWN_PAGE_BOARD, "needs-you": NEEDS_BOARD,
          "cost": COST_BOARD, "columns": MR_BOARD, "tiers": TICKETS,
          "hands-on": HANDS_BOARD}
# The tickets whose agents are already at work, where it is not BUSY alone:
# none on the crown and hands-on takes' boards, whose agents the take starts.
AT_WORK = {"reddit": (CROWN,), "prs": (PRS_CROWN,), "pull-requests": (PRS_CROWN,),
           "crown-page": (PAGE_CROWN,),
           "needs-you": (NEEDS, BUSY), "crown": (), "hands-on": ()}
# A crown coordinates from the repository's own checkout, on `main`; its
# workers get worktrees.
SHARED = "shared_checkout"
IN_CHECKOUT = {("crown-page", PAGE_CROWN), ("crown", PAGE_CROWN), ("prs", PRS_CROWN),
               ("pull-requests", PRS_CROWN)}
# The takes whose crown is crowned before the take, and the two tickets its
# first turn starts a worker on.
CROWNED = {"prs": ("Rate limiting", "Fix slash 404"),
           "pull-requests": ("Rate limiting", "Fix slash 404"),
           "crown-page": ("Health check", "Release notes")}

# With the real claude (record.sh with a key file), BUSY's agent works on
# this instead: it has to still be at work when the take steps into it, and
# the stand-in's one-line task can be done, or questioned, before that.
REAL_BUSY = (
    "At most 20 new links a minute per client IP; answer 429 past that. "
    "There is no server yet: write server.py on the standard library "
    "(POST /shorten, GET /<slug>), put the limit in front of /shorten, and "
    "cover both with unittest tests. Run them.")


def proj16(repo):
    return hashlib.sha256(os.path.realpath(repo).encode()).hexdigest()[:16]


def rt_dir(repo):
    return f"/tmp/mesimon-{os.getuid()}/{proj16(repo)}"


def sock_path(repo):
    return os.path.join(rt_dir(repo), "orch.sock")


class Wire:
    def __init__(self, repo, wait=15.0):
        path = sock_path(repo)
        deadline = time.time() + wait
        while True:
            try:
                self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                self.s.connect(path)
                break
            except OSError:
                if time.time() > deadline:
                    sys.exit(f"seed: no daemon at {path}")
                time.sleep(0.1)
        self.r = self.s.makefile("rb")
        self.ask({"cmd": "hello", "version": 2, "client": "demo-seed"})

    def ask(self, command):
        env = {"principal": {"kind": "local"}, "command": command}
        self.s.sendall(json.dumps(env).encode() + b"\n")
        reply = json.loads(self.r.readline())
        if reply.get("resp") == "err":
            sys.exit(f"seed: {command['cmd']} refused: {reply.get('message')}")
        return reply


def board(repo, tape="demo", start=True):
    key_file = os.environ.get("DEMO_KEY_FILE")
    tickets = BOARDS[tape]
    if key_file:
        tickets = [(c, t, g, REAL_BUSY if t == BUSY else d) for c, t, g, d in tickets]
    w = Wire(repo)
    # A new board opens on Setup (T-816); the person on the tape has been
    # through it, with its answers for one person on one repository, or for
    # a team that merges through pull requests.
    prs = tape in FORGE
    # The columns take's forge is GitLab, whose word is a merge request.
    on_forge, url = (MRS, MR_URL) if tape == "columns" else (PRS, PR_URL)
    w.ask({"cmd": "apply_setup", "template": "kanban",
           "noun": "MR" if tape == "columns" else "PR",
           "merge_into": "pull_requests" if prs else "main",
           "workspace": "worktree", "agent_tools": "full"})
    if prs:
        columns(w, open_todo=tape != "prs", environments=tape != "columns")
    if any(column == CROWNS for column, *_ in tickets):
        w.ask({"cmd": "add_column", "name": CROWNS, "after": "TODO"})
        w.ask({"cmd": "set_column_settings", "name": CROWNS,
               "settings": {**column_settings(w)[CROWNS], "stacked": True}})
    if tape == "tiers":
        for name, provider, model, effort, words in TIERS:
            w.ask({"cmd": "save_tier", "scope": "machine",
                   "tier": {"id": ulid(), "name": name, "provider": provider,
                            "model": model, "effort": effort, "description": words}})
    if tape == "demo":
        # The hero ends on a finished card in REVIEW, and shows no merge.
        # With auto merge off (record.sh's prefs) the header would offer to
        # turn it on for that card, so on this board REVIEW's own auto
        # merge is off and there is nothing to offer.
        review = column_settings(w)["REVIEW"]
        review["train"] = "off"
        w.ask({"cmd": "set_column_settings", "name": "REVIEW", "settings": review})
    if tape == "reddit":
        # DONE reclaims nothing: a person's worker stays in its worktree
        # after the merge, and the card would say the worktree is kept.
        done = column_settings(w)["DONE"]
        done.update(reclaim=False, free_worktree=False)
        w.ask({"cmd": "set_column_settings", "name": "DONE", "settings": done})
    ids = {}
    for column, title, tag, description in tickets:
        # Only TODO takes a new ticket (T-764); a card further on is filed
        # there and moved.
        made = w.ask({"cmd": "create_ticket", "column": "TODO", "title": title,
                      "workspace": SHARED if (tape, title) in IN_CHECKOUT else "worktree"})
        ids[title] = made["id"]
        # An agent may not undo a move made in the last minute
        # (daemon/src/movegate.rs): an IN PROGRESS card comes by way of
        # REVIEW, so no crown's move of it reverses the seed's. No take's
        # crown moves one since T-1134; the detour stays harmless.
        if column == "IN PROGRESS":
            w.ask({"cmd": "move_ticket", "id": made["id"], "column": "REVIEW"})
        if column != "TODO":
            w.ask({"cmd": "move_ticket", "id": made["id"], "column": column})
        w.ask({"cmd": "write_note", "ticket": made["id"], "note": None,
               "text": description})
        if tag:
            w.ask({"cmd": "set_tag", "id": made["id"], "group": 1, "name": tag})
        if title in on_forge and prs:
            # The PR the card already carries, named as an agent names one
            # it opened: under a Summary heading in a note.
            w.ask({"cmd": "write_note", "ticket": made["id"], "note": None,
                   "text": f"## Summary\n{url.format(on_forge[title]['number'])}\n"})
    if prs:
        forge(repo, tickets, on_forge, PRS_SHORT if tape == "pull-requests" else {},
              "glab" if tape == "columns" else "gh")
    # The first-run offer to write an agent brief would sit in the header.
    w.ask({"cmd": "ignore_brief_offer"})
    # The first step into an agent practises the way back first; the person
    # on the tape has done that once already (agent.tape steps in).
    w.ask({"cmd": "gate_passed"})
    # ci/sandbox.sh with the real claude starts none: an agent spends usage.
    # The cost take's ledger is written with the daemon down (record.sh),
    # and its agent started once the daemon is back (`start`).
    if tape == "cost":
        with open(ledger_ids(), "w") as f:
            json.dump(ids, f)
    if not start or tape == "cost":
        return
    started(w, repo, tape, ids, key_file)


def started(w, repo, tape, ids, key_file=None):
    """Start the agents that are at work when the recording opens, so the
    board opens with a spinner on each, and wait out what a take needs done
    before it begins."""
    working = [ids[title] for title in AT_WORK.get(tape, (BUSY,))]
    if not working:
        return
    at_work = working[0]
    # The pull-request take's crown was crowned before the take, as the
    # person's ^o does; its first turn runs the board.
    if tape in CROWNED:
        w.ask({"cmd": "crown_ticket", "id": at_work})
    tree = sign_in(w, repo, key_file, at_work) if key_file else None
    for ticket in working:
        w.ask({"cmd": "spawn_session", "ticket": ticket, "kind": "claude",
               "submit_prompt": True, "plan": False})
    if tree:
        at_work_started(w, repo, at_work, tree)
    if tape == "ticket-page":
        noted(w, ids)
    if tape == "reddit":
        settled(w, ids[CROWN])
    if tape in CROWNED:
        sprinting(w, repo, ids, at_work, CROWNED[tape])


def columns(w, open_todo=False, environments=True):
    """The pull-request board's columns: DONE becomes PRODUCTION, STAGING
    goes in after REVIEW, and each column takes a card when the forge says
    so (`arrives_on`, T-739): REVIEW once the pipeline passes, STAGING and
    PRODUCTION once the merge is deployed there. A turn's end moves nothing
    out of IN PROGRESS and a working agent nothing out of REVIEW: the
    forge places the cards from there. Without `environments` the board
    ends at REVIEW: the columns take adds its own PRODUCTION."""
    if environments:
        w.ask({"cmd": "rename_column", "name": "DONE", "to": "PRODUCTION"})
        w.ask({"cmd": "add_column", "name": "STAGING", "after": "REVIEW"})
    else:
        w.ask({"cmd": "delete_column", "name": "DONE"})
    settings = column_settings(w)
    for name, change in [
        # The long take's TODO is collapsed to its count, so four columns
        # fit its cells and the sprint is what the clip is about; the
        # crown's column, stacked under TODO, folds with it there. The
        # short take is wide enough to keep both open.
        ("TODO", {"collapsed": not open_todo}),
        ("IN PROGRESS", {"on_done": None}),
        ("REVIEW", {"on_working": None, "arrives_on": "pipeline_passes"}),
        ("STAGING", {"arrives_on": "deployed", "arrives_env": "staging"}),
        ("PRODUCTION", {"arrives_on": "deployed", "arrives_env": "production"}),
    ]:
        if name not in settings:
            continue
        s = {**settings[name], **change}
        s = {k: v for k, v in s.items() if v is not None}
        w.ask({"cmd": "set_column_settings", "name": name, "settings": s})


def column_settings(w):
    """Each column's settings, which sit beside its name and order in the
    snapshot, whole: set_column_settings takes the whole struct."""
    return {c["name"]: {k: v for k, v in c.items() if k not in ("name", "order")}
            for c in w.ask({"cmd": "snapshot"})["board"]["columns"]}


def forge(repo, tickets, carried, clocks, cli):
    """Seed the stand-in forge (forge.py, on PATH as `cli`) with the pull
    requests the cards carry (`carried`), each at its own point in time;
    `clocks` is what a take runs faster than that says."""
    spec = {"repo": repo, "prs": []}
    for _, title, _, _ in tickets:
        if title in carried:
            slug = re.sub(r"[^a-z0-9]+", "-", title.lower()).strip("-")
            spec["prs"].append({**carried[title], **clocks.get(title, {}),
                                "title": title, "branch": f"feature/{slug}"})
    subprocess.run([cli, "__seed"], input=json.dumps(spec), text=True, check=True)


def sprinting(w, repo, ids, crowned, started):
    """Wait for a take's crown to end its first turn, with a worker at work
    on each of the two tickets it starts."""
    workers = {ids[title] for title in started}
    deadline = time.time() + 40
    while True:
        snap = w.ask({"cmd": "snapshot"})["board"]
        running = {s["ticket"] for s in snap["sessions"] if s["state"]["state"] == "running"}
        crown = next((s for s in snap["sessions"] if s["ticket"] == crowned), None)
        if workers <= running and crown and crown["state"]["state"] == "idle":
            return
        if time.time() > deadline:
            sys.exit("seed: the crown did not start both workers:\n"
                     + (pane(repo, crown) if crown else "(no crown session)"))
        time.sleep(0.2)


def settled(w, ticket):
    """Wait for the reddit take's crown agent to end its first turn: it
    read the board and said what 1.0 is missing, and the column's rule
    carried its card to REVIEW, where the take crowns it and asks."""
    deadline = time.time() + 30
    while True:
        snap = w.ask({"cmd": "snapshot"})
        t = next(t for t in snap["board"]["tickets"] if t["id"] == ticket)
        if t["column"] == "REVIEW":
            return
        if time.time() > deadline:
            sys.exit("seed: the crown's agent did not end its first turn")
        time.sleep(0.2)


def worktree(repo, ticket):
    """Where the daemon cuts this ticket's worktree: `<state>/worktrees/
    <KEY>-<slug>`, the slug as core/src/workspace.rs::slug makes it from a
    short ASCII title. `at_work_started` checks the agent runs there."""
    slug = re.sub(r"[^a-z0-9._]+", "-", ticket["title"].lower()).strip("-.")
    state = os.path.join(os.environ["HOME"], ".local/state/mesimon", proj16(repo))
    return os.path.join(state, "worktrees", f"{ticket['short_key']}-{slug}")


def sign_in(w, repo, key_file, ticket):
    """Answer the real claude's first-run screens before it starts, in the
    sandbox's claude config: onboarding done, a theme, the key approved
    (claude keeps its last 20 characters), the auto-mode and fast-mode
    notices seen, and the agent's worktree trusted. A screen left on is a
    SETUP card on the board and a take that stalls. Returns the worktree."""
    snap = w.ask({"cmd": "snapshot"})
    tree = worktree(repo, next(t for t in snap["board"]["tickets"] if t["id"] == ticket))
    with open(key_file) as f:
        tail = f.read().strip()[-20:]
    config = {
        "hasCompletedOnboarding": True,
        "theme": "dark",
        "customApiKeyResponses": {"approved": [tail], "rejected": []},
        "hasSeenAutoDefaultNotice": True,
        "penguinModeOrgEnabled": True,
        # The path as the daemon spells it, and as the kernel does (/tmp is
        # /private/tmp on macOS): claude looks up the one its cwd gives.
        "projects": {p: {"hasTrustDialogAccepted": True}
                     for p in {tree, os.path.realpath(tree)}},
    }
    home = os.environ["CLAUDE_CONFIG_DIR"]
    os.makedirs(home, mode=0o700, exist_ok=True)
    # The daemon probes the claude on PATH for its road as it starts
    # (daemon/src/modroad.rs), and each run of claude there writes this same
    # file: wait for the probe's verdict, then put the answers on top of
    # what the file holds.
    verdict = os.path.join(os.environ["HOME"], ".local/state/mesimon", proj16(repo),
                           "mod", "probe.json")
    deadline = time.time() + 60
    while not os.path.exists(verdict):
        if time.time() > deadline:
            sys.exit("seed: the daemon never finished probing claude's road")
        time.sleep(0.2)
    path = os.path.join(home, ".claude.json")
    try:
        with open(path) as f:
            config = {**json.load(f), **config}
    except FileNotFoundError:
        pass
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(config, f, indent=2)
    # The key reaches a pane through the shell's answer, which the daemon
    # asks for as it starts; a claude spawned before that lands would start
    # signed out.
    env_file = os.path.join(rt_dir(repo), "shellenv.env")
    deadline = time.time() + 20
    while not os.path.exists(env_file):
        if time.time() > deadline:
            sys.exit("seed: the daemon never read the sandbox's shell environment")
        time.sleep(0.1)
    return tree


def at_work_started(w, repo, ticket, tree):
    """Wait for the real claude to take its first prompt. A screen it stops
    at fails the take here, with the screen, not as a timeout in the tape."""
    deadline = time.time() + 60
    while True:
        snap = w.ask({"cmd": "snapshot"})
        s = next((s for s in snap["board"]["sessions"] if s["ticket"] == ticket), None)
        if s is not None:
            if os.path.realpath(s["cwd"]) != os.path.realpath(tree):
                sys.exit(f"seed: claude runs in {s['cwd']}, but the trusted folder is {tree}")
            state = s["state"]["state"]
            if state == "running" and not s.get("pending_submit"):
                return
            if state not in ("spawning", "running", "idle"):
                sys.exit(f"seed: claude stopped at {s['state']}:\n{pane(repo, s)}")
        if time.time() > deadline:
            sys.exit(f"seed: claude did not start work:\n{pane(repo, s) if s else ''}")
        time.sleep(0.2)


def pane(repo, session):
    """What is on an agent's screen: the daemon's private tmux names each
    session by the first 16 hex digits of its id."""
    sid16 = session["id"].replace("-", "")[:16]
    tmux = os.environ.get("MESIMON_TMUX_BIN", "tmux")
    return subprocess.run([tmux, "-S", os.path.join(rt_dir(repo), "tmux.sock"),
                           "capture-pane", "-p", "-t", sid16],
                          capture_output=True, text=True).stdout


def noted(w, ids):
    """Run the ticket-page take's agent to the end of its turn: it reads the
    code, writes its note through the board's own tool and stops. The turn
    carries the card TODO → IN PROGRESS → REVIEW by the columns' rules, so
    it is put back at the top of TODO by hand, as a person who has more to
    say about the work would, where the board's cursor starts."""
    ticket = ids[NOTED]
    w.ask({"cmd": "spawn_session", "ticket": ticket, "kind": "claude",
           "submit_prompt": True, "plan": False})
    deadline = time.time() + 30
    while True:
        snap = w.ask({"cmd": "snapshot"})
        t = next(t for t in snap["board"]["tickets"] if t["id"] == ticket)
        if len(t["notes"]) == 2 and t["column"] == "REVIEW":
            break
        if time.time() > deadline:
            sys.exit(f"seed: {NOTED}'s agent did not leave its note")
        time.sleep(0.2)
    w.ask({"cmd": "move_ticket", "id": ticket, "column": "TODO", "before": ids[DEMO]})


def prs(repo):
    """What the board knows of its tickets' pull requests, for tuning the
    pull-request take: the column each card is in, and each PR's state,
    pipeline, review and the environments its merge reached."""
    snap = Wire(repo, wait=0).ask({"cmd": "snapshot"})
    cols = {t["id"]: (t["short_key"], t["title"], t["column"]) for t in snap["board"]["tickets"]}
    for key, title, column in sorted(cols.values()):
        print(f"{key:5} {column:12} {title}")
    for p in snap.get("prs", []):
        key, title, column = cols.get(p["ticket"], ("?", "?", "?"))
        print(f"{key:5} #{p['number']} {p['state']} pipeline={p['pipeline']} "
              f"review={p['review']} deployed={p.get('deployed', [])} "
              f"merged={p.get('merged_oid', '')[:7]} reviewed={p.get('reviewed', False)}")


def ulid():
    """A ULID string, as a tier a person makes carries for its id."""
    alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
    n = (int(time.time() * 1000) << 80) | secrets.randbits(80)
    return "".join(alphabet[(n >> (5 * i)) & 31] for i in reversed(range(26)))


def ledger_ids():
    """Where `board` leaves the cost take's ticket ids for `costs`, which
    runs with no daemon to ask."""
    return os.path.join(os.environ["HOME"], "cost-ids.json")


def costs(repo):
    """Write the cost take's ledger (`costs.json` in the daemon's state
    dir), keyed by the ids the board gave its tickets. The daemon is down:
    it holds the ledger in memory while it runs. Hours count back from now,
    so the chart's today is the day of the take."""
    state = os.path.join(os.environ["HOME"], ".local/state/mesimon", proj16(repo))
    with open(ledger_ids()) as f:
        ids = json.load(f)
    tickets = os.path.join(repo, ".mesimon", "board", "tickets")
    now = int(time.time()) // 3600
    ledger = {"schema_version": 1, "tickets": {}}
    for title, rows in cost_rows().items():
        hours = {}
        for ago, model, used, read, out in rows:
            hours.setdefault(str(now - ago), {})[model] = {"in": used, "rd": read, "out": out}
        ledger["tickets"][ids[title]] = {"hours": hours, "conversations": {}}
        # A ticket is as old as its first costed hour, and came to its
        # column at its last: the board the take opens is some weeks in.
        made, came = (int(time.time()) - 3600 * max(r[0] for r in rows),
                      int(time.time()) - 3600 * min(r[0] for r in rows))
        for folder in os.listdir(tickets):
            path = os.path.join(tickets, folder, "ticket.toml")
            with open(path) as f:
                ticket = f.read()
            # An old ticket in DONE with no agent awake is one the board
            # offers to archive, in the top row the take reads the period
            # from: the two in DONE keep the age they were filed with.
            if f'id = "{ids[title]}"' in ticket and 'column = "DONE"' not in ticket:
                ticket = re.sub(r'(?m)^created_at = .*$', f'created_at = "@{made - 1800}"', ticket)
                ticket = re.sub(r'(?m)^entered_at = .*$', f'entered_at = "@{came}"', ticket)
                with open(path, "w") as f:
                    f.write(ticket)
    with open(os.path.join(state, "costs.json"), "w") as f:
        json.dump(ledger, f)


def start(repo, tape):
    """Start a take's agents on a board laid earlier (the cost take, whose
    daemon was restarted over its ledger)."""
    w = Wire(repo)
    ids = {t["title"]: t["id"] for t in w.ask({"cmd": "snapshot"})["board"]["tickets"]}
    started(w, repo, tape, ids)


def stop(repo):
    try:
        Wire(repo, wait=0).ask({"cmd": "shutdown"})
    except SystemExit:
        pass


if __name__ == "__main__":
    args = sys.argv[1:]
    if args[:1] == ["board"] and len(args) in (2, 3):
        if args[2:] and args[2] not in BOARDS:
            sys.exit(f"seed: no board for tape {args[2]!r}; add one to BOARDS")
        board(*args[1:])
    elif args[:1] == ["prs"] and len(args) == 2:
        prs(args[1])
    elif args[:1] == ["costs"] and len(args) == 2:
        costs(args[1])
    elif args[:1] == ["start"] and len(args) == 3:
        start(*args[1:])
    elif args[:1] == ["stop"] and len(args) == 2:
        stop(args[1])
    else:
        sys.exit(__doc__)
