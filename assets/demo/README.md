# The README's clips

`../demo.gif` and the clips beside this file are recorded, not drawn. To record one again
after a change it shows:

```sh
cargo build --release -p mesimon
assets/demo/record.sh               # ../demo.gif, about 24 seconds
MESIMON_DEMO_KEY_FILE=~/.config/mesimon-demo.key \
  assets/demo/record.sh agent       # agent.gif, the real claude, about 13 seconds
assets/demo/record.sh needs-you     # needs-you.gif, about 23 seconds
assets/demo/record.sh hands-on      # hands-on.gif, about 28 seconds
assets/demo/record.sh crown         # crown.gif, about 13 seconds
assets/demo/record.sh crown-page    # crown-page.gif, about 20 seconds
assets/demo/record.sh cost          # cost.gif, about 16 seconds
assets/demo/record.sh pull-requests # pull-requests.gif, about 28 seconds
assets/demo/record.sh columns       # columns.gif, about 17 seconds
assets/demo/record.sh tiers         # tiers.png, a still
assets/demo/record.sh search        # search.gif, about 8 seconds
assets/demo/record.sh ticket-page   # ticket-page.gif, about 12 seconds
assets/demo/record.sh reddit        # reddit.mp4 and reddit.gif, about 70 seconds, not in the repo
assets/demo/record.sh prs           # prs.mp4 and prs.gif, about 60 seconds, not in the repo
```

`MESIMON=$PWD/target/debug/mesimon` in front of a line records with the debug build instead.
The path is absolute: the board is started from the sandbox's repository.

This needs [VHS](https://github.com/charmbracelet/vhs) (`brew install vhs`), python3 and tmux,
and the JetBrains Mono font the tapes name (`brew install --cask font-jetbrains-mono`): without
it VHS draws the board in Menlo, with cells of another size.
The argument names a tape in this directory; the tape's `Output` line says where its GIF goes.
Every take is the board as it is installed: four columns, `enter` on a card opening its ticket
page, and a crown on the shared checkout, in a CROWN column of its own stacked under TODO.

**Never open every card (`"peek": "all"`, Shift+P) in a recording or a still unless someone
asked for it by name.** A board opens with the peek at `"cursor"`: the cursor's card alone is
open, and every capture shows that, in this folder or outside it. When someone did ask,
`MESIMON_DEMO_PEEK_ALL=1` in front of a `reddit` or `prs` line is the opt-in; any other take
refuses it.

**Choose a still by its spinner.** One frame can catch the working spinner on a shape that does
not read as turning. For a still with a working agent in it, capture a short burst (16 frames
0.1 s apart is enough) and choose the frame by the spinner's phase, looking at it about 780 px
wide, as a feed shows it. Take a bent corner, `⠼` or `⠧` first, then `⠹` or `⠏`; never a
straight line (`⠸`, `⠇`) or a thin hook (`⠋`, `⠙`, `⠴`, `⠦`). Agents already running turn in
step, and one just starting turns slower: never fake a difference.

The two Remote Control pictures, `remote.png` (the Inbox with a permission on its card)
and `remote-conversation.png` (a ticket's chat with a raised hand and its two choices), are not tapes:
they are the real Remote Control page, driven on its own UX-test fixture with a seeded board,
no relay and no key. From `web/mesophon`, after `npm ci` (a ticket worktree has no
`node_modules`: `npm ci` there too):

```sh
npm run shot:remote                # writes both into this directory, 390 px at twice the density
```

`web/mesophon/remote-shot.mjs` holds the board it seeds; the README, mesimon.dev and its
Remote Control page (`ci/site.sh` copies them) all show these two files.

The README's and the site's header, `../intro-en-dark.svg` and `../intro-en-light.svg`, is not
recorded either: it is the English intro (`crates/mesimon-tui/src/intro.rs`), drawn by the board's
own renderer, in graphite for a dark page and chalk for a light one. It plays once and then the
resting shin's cycle. A test fails when the intro and the header differ, and draws them again:

```sh
MESIMON_UPDATE_GOLDEN=1 cargo test -p mesimon-tui the_readme_header
```

What each file does:

- **`record.sh`** builds a throwaway sandbox under `/tmp`: its own `HOME`, and a small git repo
  copied from `project/`. It starts the release binary's daemon there, seeds the tape's board,
  runs the tape, then stops the daemon and removes everything, including the daemon's private
  tmux. Its prefs turn the merge train off, so a finished branch waits for the take's `m`.
  The peek is the board's default, `p`: the cursor's card alone is open, with its tags and
  what its agent asked or did, and every other card is closed. The crown take's prefs also say the
  starter playbook was declined (`crown_offer`): a first `^o` on a machine offers one, in a
  dialog the take would have to answer. It
  also sets one timing seam: the worktree flags refresh every 2 s instead of every
  10 s, so the merge offer appears soon after the agent finishes. The link opener is `true`,
  so a link a take opens reads `opening …` on the board and starts no browser. The two Reddit
  takes and `pull-requests` keep the merge train (the `reddit` take's ending is its merge; a
  pull-request board merges on its forge). The two Reddit takes open every card (the `P`
  peek) only with `MESIMON_DEMO_PEEK_ALL=1`, when someone asked for it by name. What the
  stand-ins read (`DEMO_TAPE`, `DEMO_GO`, `DEMO_WAKES`, `DEMO_PACED`, a forge take's PATH,
  `MSMN_FORGE` and `MSMN_FORGE_RUN_S`) goes through the sandbox's `.profile`: a pane's
  environment is the login shell's, not the script's. For `prs`
  and `pull-requests` it also gives the repo a github.com remote, puts `forge.py` on PATH as
  `gh`, and reads the forge every 2 s (1.5 s while a pipeline runs) instead of every minute;
  for `columns` the remote is gitlab.com's and `forge.py` is on PATH as `glab`.
  For `cost` it stops the daemon once the board is seeded, has `seed.py costs` write the cost
  ledger and the tickets' ages, and starts the daemon again: the daemon holds the ledger in
  memory and would write its own over one written beside it. A take that fails prints every
  agent pane before the sandbox goes (the stand-in's traceback is there), the wakes the crown
  heard, and for a forge take where every card and pull request stood.
- **`seed.py`** creates the tickets over the daemon's socket, using the same wire protocol as
  the TUI. It answers Setup first, as one person on one repository would, and files each
  ticket in TODO, then moves it where the tape wants it. `BOARDS` holds one ticket list per
  tape, each on the four columns Setup leaves. It also starts the agents that are already at
  work when the recording opens, on the tickets `AT_WORK` names for the tape, and marks the
  first step into an agent as practised, so the practice screen does not open in a take. A
  ticket in `IN_CHECKOUT` (each take's crown) is set to the shared checkout before its agent
  starts, so its card and page carry no worktree. A board whose crown is filed in `CROWNS`
  gets that column, CROWN, after TODO and stacked under it: the crown's card is filed there
  and stays, since a new column moves nothing when its agent starts or ends a turn. For
  `ticket-page` it then runs a second agent that writes a note on its ticket and stops, and puts
  that ticket back at the top of TODO. For `crown-page` it crowns the ticket whose agent it
  starts, and waits for that crown to start both workers and end its turn. For `cost` it starts
  no agent until `record.sh` has run `seed.py costs`, which writes `costs.json` (nineteen days
  of use across five tickets, the same numbers every take) and sets each of those tickets'
  ages back, and then `seed.py start`. For `tiers` it saves three tiers on the machine. For
  `reddit` it waits for the crown's agent to read the
  board and end its turn, and turns DONE's worktree reclaim off, so a merged card carries its
  agent's words and not an eviction line. For `prs` and `pull-requests` it sets the board to
  merge through pull requests, renames DONE to PRODUCTION and adds STAGING, sets what moves a
  card into each column (a passed pipeline, a deploy to the environment), collapses TODO
  (for `prs` alone: its crown stays in IN PROGRESS, since a column stacked under a collapsed
  one folds with it, and the short take keeps TODO open over CROWN),
  writes each card's pull request under a Summary in a note, seeds the forge (`PRS_SHORT`
  holds the clocks the short take runs faster), crowns "Ship 1.1" and waits for its
  crown to start both workers. With the real claude it also answers claude's first-run
  screens, gives that agent a task long enough to outlast the take, and waits until claude has
  taken it (see below).
- **`stub-claude.py`** stands in for `claude` through `MESIMON_CLAUDE_BIN`. The daemon launches
  it with claude's own argv and pastes the prompt into its pane. It reports back the way claude
  does: through the hook commands in its settings file, and through the `mesimon mcp` shim for
  the board tools (`raise_hand` with a decision's two choices in the demo; a question and
  then a decision in the needs-you clip, the question first because `k` from the session
  reaches the newest hand first; `start_agent` and a `raise_hand` with a decision's choices
  in the two crown clips, and `ask_agent` to a worker on the crown's first wake in the
  crown-page clip; `write_note` in the ticket-page clip; `ask_agent` and
  `sleep_agent` when a crown answers a wake in the Reddit clips). It writes
  a transcript, and the ticket page's preview reads it. Its pane has a prompt line that takes
  typed text, drawn the way the daemon reads Claude Code's composer (a rule, `❯ `, a rule),
  since a launch's words go only into a composer the daemon has seen. The rest of the pane
  is drawn as Claude Code draws its own, read off a session's screen (2026-12-20): the pane
  title, the grey row of a prompt you sent, `⏺` before a message and before a tool call with
  its `⎿` result under it, the status row of a running turn, and the mode row under the
  box. The ticket page shows an agent's screen as the agent drew it, so a take's page looks
  as it does with claude. A pasted line break stays one in the prompt, as in claude's composer: the
  board knows a hand's answer arrived by reading its lines back from the transcript.
  Only the model is scripted, and what it
  does is keyed off its ticket's title. A crown that has ended its turn takes each wake the
  board types into its pane as one short turn (`heard`); a finished worker rebases when the
  train asks and answers the merge notice (`done_worker`). With `DEMO_PACED` (the `reddit`
  take) a worker holds its question until the board is ready for it, so the clip shows one
  thing at a time; with `DEMO_GO` (the `prs` take) a worker starts its work when the recording
  opens. `DEMO_TAPE` names the take: the same ticket title plays a different part in the crown
  and crown-page clips and in the short pull-request take. A script that
  fails leaves its traceback in the agent's pane.
- **`forge.py`** stands in for `gh` in the `prs` and `pull-requests` takes: one JSON file is the forge. It answers
  what the daemon asks (`auth status`, `pr list`, `pr view`, the `api` reads of check runs, a
  commit's status, a pull request's commits and an environment's deployments), takes the
  stand-in's `gh pr create`, and runs each pull request on a clock from the moment the take
  opens: a pipeline that runs and passes or fails, a teammate's merge (a real merge commit on
  `origin/main`, so a deploy carries every merge under it), a deploy to staging, then
  production. `seed.py` seeds it with the cards' pull requests at their own points in time.
  `MSMN_FORGE_RUN_S` is how long a pull request a worker opens runs its pipeline (7 s unless set).
  In the `columns` take it stands in for `glab`: the same file and clocks, answered as the
  daemon asks GitLab (`api` reads of the account, the merge requests, one of them, its
  commits, a commit's pipelines and an environment's deployments). There a merge reaches
  production one second after the board's column file first names that environment
  (`deploy_ruled`), so the deployment follows the column the take adds.
- **`kitty-term.py`** puts a pty between VHS and the board. VHS's terminal (xterm.js) does not
  answer the kitty keyboard query, so on that terminal the board correctly turns Shift+Enter
  off. The shim answers the query and delivers the tape's `Alt+Enter` as the kitty report for
  Shift+Enter. Every other byte passes through unchanged. It also makes the `DEMO_GO` file as
  the take opens, which a forge take's workers and forge clocks wait for. It waits for VHS's
  terminal to have a size before it starts the board, which otherwise can open on a terminal
  of no rows and refuse to draw.
- **`demo.tape`** is the README's main take: Shift+Enter on a TODO card starts an agent with
  your words, its card lights with a decision, `enter` opens its ticket page, `k` and two
  Enters pick a choice under NEEDS YOU, and the agent finishes and its card moves to REVIEW,
  where the take ends: it shows no merge. On its board REVIEW's own auto merge is off
  (`seed.py`), so the header does not offer to turn auto merge on for the finished card.
  Wherever the agent's timing matters, the tape waits for the screen to change instead of
  sleeping for a fixed time.
- **`needs-you.tape`** is an ordinary ticket with no crown. Its agent raises a question and
  then a decision and ends its turn, so its card lights in REVIEW. `enter` opens its page; `k`
  reaches the decision and two Enters pick a choice; `k` again reaches the question and its
  answer is typed; the agent works on. 121 cells wide, as every take that opens a ticket page is: from 121 the page has its
  wider rail and the larger shin. It is also 34 rows tall, not 30, as `demo`, `hands-on`
  and `crown-page` are: the shin stands under the rail's last row, and with NEEDS YOU on
  the rail 30 rows leave the larger one no room, so the page draws the small one. The
  crown's page, with four rows under NOTES, needs 33; 34 leaves a row to spare. `agent`,
  `cost` and `ticket-page` have no NEEDS YOU on their page and keep 30 rows.
- **`agent.tape`** is the agent's own terminal: `enter` on a working agent's card opens its
  ticket page, `enter` on its session steps into the agent's terminal, a line is typed to it,
  and `ctrl-]` steps back to the page. It waits on the shape of the
  agent's screen, never its words, and every wait also matches the stand-in, so the tape runs
  with either. A busy claude holds a typed message until its current step ends, which can take
  most of a minute, so the take is cut from the queued message to the answer under it.
- **`cost.tape`** is `$` on the board (every card's corner turns from its age to its cost and
  the top row names the period), then `enter` and `$` on one ticket's page: its cost by hour,
  and `tab` to days and weeks.
- **`pull-requests.tape`** is the README's pull-request clip: `prs.tape`'s board and forge in
  half the time, with the crown in its CROWN column under TODO. It is 136 cells wide, not
  120: five open columns need 136. One `l` before the take opens puts the cursor on the
  ticket whose pipeline fails, so the one open card is the one that says so. A pipeline fails
  and the crown sends its worker back, another card is merged and deployed to STAGING and
  then PRODUCTION, and `^h` lists that card's pull request. Its forge clock (`PRS_SHORT`)
  leaves five seconds between the two deploys. "Export as CSV" is seeded in PRODUCTION, its
  production deploy older than the take, so the followed card arrives last and on top and
  the cards seeded there read "in production"; the tape waits for the status line to name
  the followed card before `^h`.
- **`columns.tape`** adds a column and says what brings a card into it. Its board merges
  through merge requests on a GitLab project and ends at REVIEW, where "Admin login" waits,
  merged. `O` on REVIEW's heading adds PRODUCTION after it and opens its settings, six `j`
  reach "Moves in when", four `enter` step it to "deployed to", which opens the environment's
  field, and `production` is typed there. The forge then deploys that merge, and the card
  moves to PRODUCTION on its own. No pipeline runs and nothing is merged in the take. The
  settings list is taller than 30 rows and scrolls with the cursor.
- **`tiers.tape`** writes a still, `tiers.png`: Settings, Agents, Tiers, with the three tiers
  `seed.py` saved. Its gif goes to `target/` and is not kept.
- **`search.tape`** is the search clip, shown in `docs/USING.md`: fifteen tickets, `/`, `csv`, `enter`. Its board
  runs TODO off the bottom of the screen, so the card it finds starts out of view.
- **`hands-on.tape`** is the crown take's board with no crown on it, run by the person:
  Shift+Enter starts "Health check", `h` goes back to TODO and Shift+Enter starts "Release
  notes", which raises a decision and lights. `enter` opens its page, `k` and two Enters answer
  it, and `esc` goes back to the board. `l` reaches "Health check", done in REVIEW, and `m`
  twice merges it into DONE while the other agent works on and then ticks. The first `h`
  waits for the started card to land in IN PROGRESS: the cursor follows a card that moves.
- **`crown.tape`** is the crown on the board: five `j` before the take opens walk down TODO to
  "Release 1.0" in CROWN, `^o` crowns it, Shift+Enter
  starts it, it starts an agent on each of two tickets (a bolt runs to each card), and raises
  a hand for the person, so its card lights. It never leaves its column, and its card carries
  no worktree mark: the crown is on the shared checkout.
- **`ticket-page.tape`** is the ticket-page clip, shown in `docs/USING.md`'s section on that
  page and no longer in the README (the other clips stay on the board): `tab` writes a card's
  description, `enter` opens its page, `j j` walks to the note its agent left, `^k` lists that
  note's links and `enter` opens one.
- **`crown-page.tape`** is the crown's own page. `seed.py`
  crowns "Release 1.0" and starts it before the take; its first turn starts a worker on each of
  two tickets and raises a hand for the person, a decision with two choices, so its card is
  lit, in CROWN, when the take opens (three `j` reach it). `enter` opens the page. A worker finishes and wakes the crown: the
  corner counts the news and a bolt runs down to the shin. The crown asks that worker for a
  test, and a bolt runs out from the shin to the crown's newest row. `k` and two Enters answer
  the hand from NEEDS YOU, and `j` goes back to the session for the crown's reply. The other
  worker stays out past the take's end. It is 121 cells wide and 34 rows tall, not 120 by 30: from 121 the page has
  its wider rail and the larger shin.
- **`reddit.tape`** is the first clip for a Reddit post (T-1125): you and the crown on one
  board, all of it on the board. Shift+Enter on a TODO card starts an agent with your words;
  one step right, `^o` crowns the idle agent that read the board, and Shift+Enter on its card
  tells it what to do; it files two tickets, tags one and starts an agent on Custom slugs.
  Your worker raises its hand, its card lights at the top of REVIEW, `k` and Shift+Enter
  answer it there, and the train lands it; the crown's worker asks the crown, the crown
  answers it on its own, the train asks that branch to rebase and lands it, and the crown
  parks its worker. Larger cells than the README's clips, longer holds, an mp4 for Reddit's
  native video upload beside the gif. Its outputs are ignored by git.
- **`prs.tape`** is the second: a board that merges through pull requests, with STAGING and
  PRODUCTION columns, eleven cards and a stand-in GitHub. The crown has two workers out; one
  opens a pull request and the board follows it from IN PROGRESS (pipeline running) to REVIEW
  (green) to STAGING and PRODUCTION as a teammate's merge is deployed; the other's pipeline
  fails, the crown hears it and sends the worker back, the fix goes the same way, and the crown
  parks each merged worker. Nothing is typed until the end: `^h` on the card that just arrived
  lists its pull request, pipeline, review and deployments. Its outputs are ignored by git.

## The agent clip is the real claude

`agent.gif` shows real Claude Code: a clip of an agent's own terminal is not recorded on the
stand-in, however its pane is drawn. The other clips keep the stand-in, because they depend
on its timing: the demo's raised hand, the two hands of the needs-you clip, the hands-on clip's hand and finished turn, the crown's tool
calls, the note on the ticket page, the crown page's wakes, the Reddit clips' beats and the
forge's clock.
`record.sh` refuses a key file for any tape but `agent`.

`MESIMON_DEMO_KEY_FILE` names a file holding one secret and nothing else: a Console API key
(`sk-ant-api…`, sent as `ANTHROPIC_API_KEY`, billing that key's credits) or a token from
`claude setup-token` (`sk-ant-oat…`, sent as `CLAUDE_CODE_OAUTH_TOKEN`, using that
subscription). The API refuses a token sent as a key. The take runs on Sonnet unless `MESIMON_DEMO_MODEL` names another model. The model needs
claude's auto mode: without it (Haiku) claude asks before its first edit and the take stalls.

- **The key rides no command line.** A pane gets the environment the user's login shell exports:
  the daemon runs `$SHELL -l` from a clean environment and reads back what it exports. So
  `record.sh` writes the sandbox a `.profile` (mode 0600) that reads the key with the shell's own
  `read` builtin. The key then sits in the daemon's environment file (0600, under its runtime
  dir) and in claude's environment. Both files go with the sandbox.
- **Nothing of this machine's sign-in is borrowed.** The profile sets `CLAUDE_CONFIG_DIR` to the
  sandbox's `~/.claude`. That gives claude the sandbox's config, and a keychain entry name that no
  sign-in on the machine has made. `record.sh` exports the same variable, so a pane that starts
  before the shell's answer lands does not find your login either. `CLAUDE_CODE_TMPDIR` keeps
  claude's scratch files in the sandbox too.
- **claude's first-run screens are answered before it starts.** `seed.py` writes the sandbox's
  `.claude.json`: onboarding done, the dark theme, the key approved (claude keeps the key's last
  20 characters there), the auto-mode and fast-mode notices seen, and the agent's worktree
  trusted. It writes them once the daemon has finished probing claude for its road, since every
  claude that probe runs writes the same file. A screen left over would stall the take as a SETUP card, so `seed.py` waits for
  claude to take its prompt and stops the take with the pane's text if it does not.
- **Without a key file** the tape runs on the stand-in, free and the same every time, which is
  the way to rehearse it. It writes `agent.gif` as well; do not keep that one.
