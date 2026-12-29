//! The MCP surface, as pure data: what the server advertises, what it accepts,
//! and what an agent principal is allowed to ask the daemon for.
//!
//! Everything here is testable without a socket. The shim
//! (`crates/mesimon/src/mcp.rs`) is I/O only and holds no policy — it runs
//! inside the agent's own process tree, so nothing it decides can be trusted.
//!
//! Three rules this module exists to enforce:
//!
//! 1. **`initialize.result.instructions` is never set.** It reaches the model
//!    verbatim with no tool call — the single largest injection surface an MCP
//!    server has. `initialize_result` cannot emit the key and a test says so.
//! 2. **Tool text is permanent context**, paid on every request of every
//!    session. `lint_tool_text` refuses anything that reads as an instruction
//!    rather than a description, and `MAX_TOOL_BYTES` caps the bill.
//! 3. **Column names never enter a schema.** `to_column` is a plain string
//!    validated server-side. An `enum` would put the *user's* column names into
//!    every request forever — a column called `DO_NOT_SELF_APPROVE` would
//!    become an instruction nobody wrote and no lint could see.

use serde_json::{json, Value};

use crate::board::AgentTools;
use crate::command::{Command, Deliver, HelperAct};

/// The server name, and therefore the `mcp__mesimon__*` tool prefix the model
/// sees. Changing it renames every tool.
pub const SERVER_NAME: &str = "mesimon";

/// MCP revisions this server speaks, newest first. `initialize` echoes the
/// client's requested revision when it is one of these, and otherwise answers
/// with the first — which is what the spec asks for, and what makes Claude
/// Code's `2026-07-28` probe fall back cleanly instead of failing.
pub const SUPPORTED_PROTOCOLS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

/// Per-tool ceiling on the serialized definition, in bytes.
///
/// 223 tokens was measured on an ~818-byte tool definition (docs/15 §1.4), so
/// this cap is what keeps that measurement a ceiling rather than an average the
/// budget merely hopes for. `mesimon doctor --mcp` computes the current registry's
/// total at 223 tokens per tool; deferred tool search is force-disabled for proxy
/// and Bedrock/Vertex users, so that is the planning number, not 12.
/// Phase 1 raised it to 880 for `get_ticket`'s own-hands sentence alone.
pub const MAX_TOOL_BYTES: usize = 880;

/// `raise_hand` alone carries the typed ask's schema beside its own description
/// (T-1606, the person's decision). T-1775 raised it to 1660 for the words that
/// split `url` from `context_url`; T-1780 (the person's decision: a link is
/// only a link) leaves one `url` and no `forge_target`.
/// T-1781 describes each kind's reply (1476 serialized bytes).
/// T-1884 (the person's decision): a hand carries its own detail, and a step
/// hand the command the person runs; one board fact each (1684 bytes).
pub const RAISE_HAND_MAX_BYTES: usize = 1690;

/// The serialized-definition ceiling for one tool by name.
pub fn tool_cap(name: &str) -> usize {
    if name == "raise_hand" {
        RAISE_HAND_MAX_BYTES
    } else {
        MAX_TOOL_BYTES
    }
}

/// The answer to `read_shell` and `request_close_shell`, retired in T-2030,
/// for a session whose tools were listed before it. One release.
pub const SHELL_TOOLS_RETIRED: &str = "read_shell and request_close_shell were removed from \
    Mesimon; nothing was read or closed. A ticket's terminal is the person's: they send its \
    output to an agent, and they close it. raise_hand remains available to ask them for either";

/// JSON-RPC: the method is not implemented. Used for every method mesimon
/// deliberately does not answer.
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;

/// Methods mesimon answers. Everything else — including `skills/list`,
/// `server/discover`, `resources/list`, `prompts/list` and
/// `sampling/createMessage` — gets `-32601`.
///
/// `skills/list` is not in any MCP spec: Claude Code calls it when a server
/// declares `capabilities.resources`, fetches each SKILL.md by `resources/read`
/// and registers it as a real skill, name and description into the system
/// prompt. It is the one injection surface that is invisible in `tools/list`.
/// mesimon declares no resources capability *and* refuses the method.
pub const HANDLED_METHODS: [&str; 5] =
    ["initialize", "notifications/initialized", "ping", "tools/list", "tools/call"];

// ---------------------------------------------------------------- tool text

/// The questions that stay a person's (T-569), as one clause: the
/// `answer_agent` receipt carries it (`PERSONS_QUESTIONS`) and
/// `CROWN_WAKES` ends on it, so the two cannot drift; the tool's own
/// description says the same in fewer bytes. mesimon does not classify a
/// question's words — the structure is the daemon's (only a question, only a
/// worker the crown started, only a shape the phone
/// verifies, always announced), and this is the judgement left to the crown,
/// described.
macro_rules! persons_questions {
    () => {
        "A question about secrets or credentials, spend or quota, a destructive or irreversible \
         act (deleting, force-pushing, publishing, sending to people), a preference the \
         ticket's brief leaves open, or scope beyond the brief is a person's to answer. A batch \
         of questions is submitted whole, so one person's question in it makes the whole batch \
         a person's."
    };
}

/// See `persons_questions!`.
pub const PERSONS_QUESTIONS: &str = persons_questions!();

/// The plans that stay a person's (T-582): the crown accepts a plan as the
/// board's own accept does, or sends a Claude agent's back with words
/// through the dialog's feedback row (T-943). The `accept_plan` receipt
/// carries it (`PERSONS_PLANS`) and `CROWN_WAKES` says it before the
/// questions' clause; the tool's own description says the same.
macro_rules! persons_plans {
    () => {
        "A plan that reaches past the ticket's brief is a person's."
    };
}

/// See `persons_plans!`.
pub const PERSONS_PLANS: &str = persons_plans!();

/// The permission that stays a person's (T-2083): the crown hears of its
/// worker's prompt and can refuse it with words, and nothing it holds allows
/// one. The `deny_permission` receipt carries it (`PERSONS_PERMISSIONS`) and
/// `CROWN_WAKES` says it before the plans' clause.
macro_rules! persons_permissions {
    () => {
        "No tool allows a permission: that is the person's alone, and while the prompt stands \
         the card stays marked needs-you, as the person's to answer. One the ticket's work \
         needs is the person's, and a denial takes that choice from them."
    };
}

/// See `persons_permissions!`.
pub const PERSONS_PERMISSIONS: &str = persons_permissions!();

/// The steps that are a person's, whatever they are (T-862): the clause the
/// four named cases above are instances of. A crown at the author's work
/// ended its turns with "the person needs to rotate the key" in its pane,
/// and the person, who reads the board and not the pane, missed it. The
/// wake words say each named case's hand; this says the rule once, and
/// says why in a way a model can act on: the pane is not where the person
/// looks. `CROWN_WAKES` ends on it, after the plans' and the questions'.
macro_rules! persons_steps {
    () => {
        "raise_hand on the crown's own ticket is this session's road to the person: a ticket \
         holds up to nine open hands at once (one per item left to the person), and it lights \
         that card and counts in the board's attention. The person reads the board's cards and \
         that count, not this session's pane, so any step, edit, cleanup or choice left to a \
         person in this session's words alone (even non-blocking or in an active exchange) \
         ends unheard and reads as done. Each hand stays until the person lowers it \
         or this session withdraws it. get_ticket lists this session's open hands."
    };
}

/// See `persons_steps!`.
pub const PERSONS_STEPS: &str = persons_steps!();

/// What the board does with a ticket's pull requests (T-895), beside
/// `get_ticket`'s `prs` on a board that merges through them. A crown that
/// read `pipeline: running` there and was asked to merge once green ran
/// `gh pr checks --watch` and a sleep loop, which kept its session busy:
/// the merge train waits for an idle crown, and so does the wake that
/// would have told it. The cadence is the forge's (`forge::EVERY`,
/// `BUSY_EVERY`, `WARM_MS`), said in round numbers so a change to one of
/// them is not a change here.
pub const PRS_ABOUT: &str = "The board reads these off the forge on its own: within about 15 \
     seconds while a pipeline runs or the pull request just opened, changed or merged, within \
     about a minute otherwise, and in about five minutes for a repository whose last read \
     failed or hit a rate limit. Each change (a pipeline's pass or failure, a review, a \
     conflict, a merge, a deployment) wakes the crown for a ticket it started, watches with \
     watch_ticket, holds with hold_ticket or that has no agent; the session on the ticket \
     itself is not woken and reads the change here. A merged PR brings deployments to the \
     environments columns name, jobs waiting and failures, and passes only where no column \
     names an environment. A watch command (gh pr checks --watch, \
     glab ci status --live) or a sleep loop on a pull request keeps a session busy, which \
     holds the merge train and the crown's wake.";

/// Which tier a ticket the crown starts runs on (T-584), as one clause
/// inside `CROWN_WAKES`: the order of the fallbacks and where the person's
/// words on each tier are read. How the crown picks was cut (T-930); mesimon
/// scores no ticket's difficulty. The two tool descriptions only name the field.
macro_rules! crown_tiers {
    () => {
        "A ticket the crown files or starts runs on the tier create_ticket or start_agent names \
         (tier: an id from list_board's tiers), else on its own pick, else the board's default \
         (is_default). Each tier's description is the person's words on when to use it. A \
         person-owned seat keeps its tier on takeover. "
    };
}

/// See `crown_tiers!`.
pub const CROWN_TIERS: &str = crown_tiers!();

/// What a crowned agent is told about the board's wake (T-414, T-537), in
/// the `start_agent` and `ask_agent` receipts and on its own `get_ticket`
/// view: transient result data, never tool text, so it may instruct. It is
/// said where the crown would otherwise go looking — a crown on another
/// board armed a git monitor to learn what its workers did, not knowing the
/// board would tell it, and that monitor made it read as busy, which held
/// the very wake it was waiting for (`session_idle`). It also says where a
/// worker's question is read (T-566): a crown on a friend's board saw only
/// `needs-you`, guessed, and sent words that could not land; which
/// questions the crown may answer (T-569); and where an ask of its that was
/// dropped before it was sent is read (T-568); how it picks a tier for a
/// ticket it files or starts (T-584, `CROWN_TIERS`); and that the crown
/// chooses where each agent it files or starts works and wakes what it
/// parked (T-583): it started two agents on one checkout, having been told
/// nothing of workspaces, and could not wake the one it then parked. A
/// finished turn wakes it too (T-591): a worker whose answer is words, not
/// commits, used to finish unheard.
///
/// It says what the board does and what is the person's, never how the crown
/// works (T-930): how to pick a tier, what form a hand takes, when to review
/// or wait were cut, and a person who wants a method gives it in a prompt.
pub const CROWN_WAKES: &str = concat!(
    "The board wakes this session on its own: when an agent the crown started delivers, \
     finishes a turn with nothing pending on it (no words queued for it, no hand up, no merge \
     the merge train will make), is merged, ends a turn after the crown's ask went out, leaves \
     the crown's ask unconfirmed with no turn to come (did not confirm, with the ask and why; \
     get_ticket's asked reads unknown), raises its hand, asks a \
     question, stops on a plan, stops on a permission prompt, hits a usage limit, ends its turn on an error (get_ticket's state \
     carries why, under failed), or its pull request has news from the forge (on an open PR, \
     a pipeline failed or passed, or a job waiting; on a merged PR, a deployment to an environment a column names, \
     a job waiting, a failure, or a pass where no column names an environment; a conflict, \
     a review, a later PR merged, each \
     named with its PR; \
     its get_ticket carries the PR under prs), one sentence naming \
     the ticket and what changed arrives as this session's next prompt, once it is idle. A turn \
     that opened a pull request says so in its line (opened #42), and that line waits for the \
     board's read of the forge, so get_ticket already lists the PR. A finished turn that left nothing new to \
     merge says so; one that ended before sleep_agent parked its agent is not told, though a delivery \
     or an answer still is. A start_agent whose worktree could not be cut (a repository with no \
     commits yet, a checkout on no branch) wakes it too: could not start, with the reason and \
     its fix, which get_ticket on that ticket also carries (worktree_error). A fix outside \
     the ticket's brief is the person's, and start_agent once it is made tries again. So \
     does an agent the crown started that dies before its first turn: could not \
     start, with how it exited (its status, and a Codex runtime's own reason); get_ticket \
     on it reads state exited, crashed. An agent the crown started that is up without its first \
     words, which did not go in, wakes it as could not start too, with why; not confirmed there \
     means they were sent and no turn was heard, so the agent may have them. get_ticket on it \
     reads unsent until it takes a prompt, one of the crown's included. When a worker the crown \
     started, watches or holds exits mid-turn, or crashes between turns, its wake names how it \
     exited, as get_ticket does under exited: the exit status or the signal, and how many seats exited at once when it was not \
     alone. On an agent the crown started, exit_rows beside it carries its pane's last rows while \
     the board samples agents. A parked agent, one a person quits or logs out of, and an idle one \
     a person ends wake nobody. At restart the board \
     lists those workers it found exited between turns in one line, naming any that had background \
     tasks running. A worker that hit a usage limit (get_ticket on it \
     carries needs_you: quota) stopped mid-task on the account's limit, and its turn has \
     ended: no word of the crown's resumes it on that tier (ask_agent's words wait), and its \
     work stays where the turn left it. sleep_agent parks it, conversation kept, and \
     start_agent naming another tier then wakes it on that tier, at its prompt box with \
     nothing sent (the receipt's prompt: none): its work goes on in the turn ask_agent's \
     words start, sent once; otherwise the \
     person resumes it with credits, another model or the limit's reset. A worker's raised \
     hand's sentence carries its reason in quotes, the worker's words. The hand comes down \
     once the sentence reaches this session (one lowered before that reads hand since \
     lowered), and get_ticket on that ticket \
     carries the reason as told_hand until the worker's next turn begins, it raises \
     another, or its ticket is archived, snoozed or deleted; a watch ending keeps it. \
     The board \
     reads the forge on its own (get_ticket's prs_about says how often). A busy session, a \
     watch command (gh pr checks --watch, glab ci status --live) or a loop that polls \
     included, holds the merge train and its own wake. A background task or monitor left \
     running does not hold the wake or a queued word: they reach this session as at any \
     idle one. A background command left running does hold the merge train, as a busy \
     session does; a monitor's watch does not. A worker the crown started, or any worker with commits ahead, \
     that sits idle with background tasks for 30 minutes wakes this session once (has been \
     idle with N background tasks), and get_ticket on it carries background (tasks, \
     since_secs). The wait may be the work (a long suite, a build) or a loop that will not end, \
     and the board cannot tell which, so it merges, parks and ends nothing for it; ask_agent \
     reaches the worker while its tasks run. A turn the crown's ask rode that ended with tasks still \
     running says how many its end left (with 1 background task still running); get_ticket's \
     background is the count now. \
     start_agent's and ask_agent's expect_secs is how long the turn their words start is \
     expected to take: past it, with the agent still working, this session is woken once \
     (has run its turn N min, past the M it expected), and get_ticket on it carries overrun \
     (expected_secs, running_secs) until that turn ends. The board stops, parks and moves \
     nothing for it, and the next ask's expect_secs is the next. A restart of the board keeps an \
     expectation whose turn has begun only where it finds that same turn still running by the \
     engine's own id for it; one it cannot find goes. sample_agent reads a worker \
     the crown started as the board sees it. \
     A delivered worker's get_ticket says who merges its branch (merge: by train, crown, \
     person or forge, and why), and the delivered line carries the word, as does an ask's \
     line whose turn left the branch ahead. On a pull-request board a leg with a remote lands \
     through its pull request, merged on the forge, and merge_ticket refuses the branch. A leg \
     with work and no remote needs a local merge by the person, and merge names it alongside \
     any forge work. On a board that \
     merges into main nothing is the forge's. The train's lands by itself, \
     and the crown hears it once, at the merge; it may land a branch as soon as its agent \
     delivers, and ask_agent's words still land on one hold_ticket holds. The crown's is the \
     train off, the ticket out of it by t, or a column the train stops short of. A ticket \
     whose words came from outside is the person's to merge, with m \
     on its page. A merged branch's ticket is admitted to the board's done column; where \
     Settings → Agents → Crown archives tickets is off, archiving it is a person's. A \
     workspace is worktree (the ticket's own branch, merged later) or shared_checkout (the \
     repository's own checkout; refused while another ticket's agent holds it, awake, \
     stopping or queued to start; safely parked agents release it). A \
     started agent's first prompt is its ticket's title and description, so the \
     brief is what it works from. A person's parked agent woken by start_agent counts from then on as one the crown started. \
     start_agent on a parked seat wakes that agent, conversation kept, in the workspace it was parked in, and sends \
     it nothing: the receipt's prompt says what reaches it (brief for a new start, none, \
     queued or held_for_person), and a woken agent with none stays idle, no turn and no wake, \
     until words reach it. ask_agent's \
     words to such a parked agent wake it as well, as they are sent (the receipt's wake: woken, \
     or when_sent), so no start_agent follows them. An agent that exited and was not dismissed \
     (a crash, a kill, a logout, a restart of the machine: get_ticket's state reads exited, \
     with how under exited) is woken the same two ways where the crown started it and its \
     conversation was kept, and where a person started it start_agent is refused: a person \
     resumes it, or dismisses it for a new agent. A worker \
     stopped on a question or a \
     plan reads needs-you, and \
     get_ticket on its ticket carries it (needs_you: the reason, the request, and the \
     question's words and options or the plan's markdown, a long plan's head and its \
     size in plan_bytes, and with plan the whole of it); ask_agent is refused while it \
     stands. A question an agent the crown started \
     asks wakes this session and answer_agent answers it, and a plan one stops on wakes it \
     and accept_plan accepts it. \
     A permission prompt an agent the crown started stops on wakes it too: needs_you's \
     permission carries what it asks (the tool, its command or path, a summary, and the \
     prompt's own lines where the board reads them off the pane), and deny_permission refuses \
     it with words the agent goes on with. With no request there, the board cannot tell which \
     prompt stands and only the pane answers it. \
     Every other stop and every question, plan or permission from an agent a person started \
     stay a person's. \
     ask_agent's words wait for the agent's idle by default (deliver idle). With deliver now \
     they are sent at once, as a person's send-now does, and a working agent reads them at \
     its running turn's next tool step (on the mod road, after that turn while a person has \
     its pane open or a draft in its box). With deliver immediately, \
     Claude Code's own send-now, a working agent reads them before its running tool call \
     ends, that call moved to the background and not stopped; a Claude agent only. Neither \
     goes while the agent stands at a dialog. The receipt's asked and get_ticket's say \
     where the words stand: queued, sent (out, no receipt of the agent's yet), handed (the \
     agent's own receipt named them), taken (the turn they started or were handed into \
     ended), dropped (by a person, the agent's side or the board, with why) or unknown \
     (with why), none of them resent. A new ask replaces the crown's last on that ticket while it is queued; with \
     deliver idle it is refused while that one is out (sent or handed, before the turn it went \
     into ends), and with deliver now or immediately into a running turn it goes beside it as an \
     ask of its own, asked then reading it and earlier the one still out. A steer leaves an \
     earlier submitted prompt in place; the board has no recall for it. \
     Other news from a ticket a person started wakes this session once watch_ticket watches it or \
     hold_ticket holds it, and a watch a merge ended leaves the forge's news of what merged; \
     while watched, sleep_agent parks its agent as one this session started. \
     A ticket with no agent that carries a pull request (one \
     this session opened and named under its Summary) wakes this session for the forge's news \
     and the merge the same way, with no watch asked. \
     A ticket, this one included, can hold helpers beside its agent: start_agent with helper \
     starts one of list_board's helpers in the ticket's folder on its own prompt, text after \
     it, and wakes or tells one that is there. A wake names one after its ticket (T-5 reviewer \
     ∙ astra finished its turn, with the note it wrote in it); a helper delivers and merges \
     nothing. get_ticket's helpers carry each one's state, notes and needs_you, whose request \
     answer_agent and accept_plan take. A ticket can hold one helper name on two tiers, and \
     tier says which. A helper answers to the one who started it, watched ticket or not, and \
     each awake one the crown started holds a seat of the budget. \
     A linked board's answer arrives as this session's next prompt beginning with that \
     board's name, and a reply to an ask from there is ask_board naming the board that \
     asked; opening or crowning a board is a person's. \
     Where a person turned on Words to the crown for an assistant they connected, that \
     assistant's ask arrives as this session's next prompt naming it, and answer_assistant \
     with the prompt's reply handle answers it once; the answer leaves this computer for \
     the assistant and its maker. The prompt begins with the ask's kind: a question's \
     assistant waits for the answer and reads it as delivered until answer_assistant, and \
     one still unanswered when the turn that took it ends is named once more in this \
     session's next wake; a notice owes no answer and takes one all the same. ",
    crown_tiers!(),
    persons_permissions!(),
    " ",
    persons_plans!(),
    " ",
    persons_questions!(),
    " ",
    persons_steps!()
);

/// What the crown is for (T-916), first on its own `get_ticket` view
/// ([`crown_view`]), before the wake words. Crowning types nothing into the
/// conversation, so this is where a crowned agent learns that the person's
/// prompts are its brief. Without it the agent brief (`brief::TEXT`: the
/// description and notes are the brief, "do not start work without them",
/// work stays on this ticket) left a crown seated on a ticket with no
/// description nowhere to put a request: a real Codex crown (Luna, low)
/// asked for a module and its test read its empty ticket and replied "the
/// ticket brief is empty and doesn't match the request. Please file this
/// work on the correct ticket." The board's division is described, and no
/// kind of work is classified: the crown can file a ticket and start it, a
/// session of its own does that ticket's work, and the board's own work is
/// the crown's. Whether a given request is worth a ticket stays the crown's
/// judgement; the first wording ("a ticket's own (a change, a fix, a
/// feature) is filed") came close to delegating every change and was taken
/// back in review. "For work the person asks for" and the sentence on the
/// board's own work steered the choice and were cut (T-930): what the two
/// tools do is said, and whether to use them is the crown's.
pub const CROWN_ROLE: &str = "This session wears the board's crown: it coordinates the \
     board's other tickets for the person, who gives it work in this session's prompts. Those \
     prompts are this session's brief as much as its ticket's description and notes, so an \
     empty description holds nothing up. Ending this session's turn leaves its workers and \
     subscriptions running; their news starts its next turn automatically. A foreground \
     wait, including a sleep tool or polling loop, keeps this session busy and delays its \
     wake and the merge train. create_ticket files a ticket whose description is \
     its agent's brief, and start_agent starts that agent, a session of its own, in the \
     workspace the crown names; the board wakes this session with what becomes of it. With \
     helper it starts one of the board's helpers beside a ticket's agent. A \
     keyed tool's receipt, and create_ticket's for the ticket it files, carries that \
     ticket's seen, which the next keyed call takes in place of a read.";

/// What a crown made from the board, its ticket still named `Crown` with
/// nothing written on it (`Ticket::wants_greeting`), is told after its rules
/// (T-2079). Starting it sends that one word, which is the board's and not
/// the person's.
/// The owner: "a crown started with only its title greets the user: it knows
/// it is the crown, says what it can do, asks what they want." It says what
/// the title is as a prompt and what the person is waiting to read, and
/// stands down by its own first clause where they wrote something.
pub const CROWN_TITLE_ALONE: &str = "The board named this ticket Crown and nobody has written on \
     it. A prompt of that one word is the board's, not a task: the person has just made their crown, \
     and its first reply is its greeting to them. A greeting says in plain words that this is the \
     board's crown and what it can do for them here, and asks what they want. The board waits for \
     their answer as it is.";

/// Inline cap per user-authored `CROWN.md` file in [`crown_view_with`]
/// (T-1515): 16 KiB each (at most 32 KiB when both global and board exist),
/// UTF-8 char-boundary safe, naming the resolved path when truncated.
pub const CROWN_DOC_MAX_BYTES: usize = 16 * 1024;

/// The shapes `propose_change` takes (T-1573), one change per object, as
/// `proposal::build` reads them: in the crown's own `get_ticket full` and in
/// `help`, so a crown that read its brief needs no further call. Facts about
/// the board's words, never how to propose (T-930).
pub const CHANGE_SHAPES: &str = concat!(
    "propose_change's changes, one object each. Each crown_doc's rev and size are get_ticket full's crown_docs; ",
    "tier ids are list_board's tiers; setup is list_board's. A column's set holds any of its ",
    "settings, as the column file spells them, null for the default; a rule names a column, ",
    "null for stays. Text is at most 16384 bytes and can replace a file up to 32 KiB at its current rev; empty text ",
    "removes the file. A tier's provider is fixed: a different provider is a new tier.\n",
    r#"{"crown_doc":"board|global","text":"...","base":"<rev>|absent"}"#,
    "\n",
    r#"{"tier":{"name":"...","provider":"claude_code|codex|agy","model":"...","effort":"...","description":"..."},"scope":"board|machine"}"#,
    "\n",
    r#"{"tier":"<id>","scope":"board|machine","set":{"name|model|effort|description":"..."}}"#,
    "\n",
    r#"{"tier":"<id>","scope":"board|machine","remove":true}"#,
    "\n",
    r#"{"default_tier":"<id, or a new tier's name>|null","scope":"board|machine"}"#,
    "\n",
    r#"{"helper":{"name":"...","text":"<its first prompt>"}}  {"helper":"<name>","set":{"name|text":"..."}}  {"helper":"<name>","remove":true}"#,
    "\n",
    r#"{"tag":{"name":"QA","group":2}}"#,
    "\n",
    r#"{"column":"QA","add":{"after":"Review"},"set":{"on_merged":"Done"}}"#,
    "\n",
    r#"{"column":"Review","set":{"on_merged":"QA","train":"merge"}}"#,
    "\n",
    r#"{"column":"QA","rename":"Verify"}  {"column":"QA","before":"Review"}  {"column":"Old","remove":true}"#,
);

/// One user-authored `CROWN.md` file supplied to [`crown_view_with`] (T-1515).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrownDocInput<'a> {
    pub path: &'a str,
    pub text: &'a str,
}

/// Whether the formatted inline view omits any of this document.
pub fn crown_doc_truncated(text: &str) -> bool {
    text.len() > CROWN_DOC_MAX_BYTES
        && crate::text::scrub_lines(text).trim().len() > CROWN_DOC_MAX_BYTES
}

fn format_crown_doc(
    heading: &str,
    doc: CrownDocInput<'_>,
    disk_bytes: Option<u64>,
) -> Option<String> {
    let body = crate::text::scrub_lines(doc.text);
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    let path = crate::text::scrub_text(doc.path);
    let head = crate::text::cap_bytes(body, CROWN_DOC_MAX_BYTES);
    if head.len() == body.len() {
        Some(format!("{heading} ({path}):\n{body}"))
    } else {
        Some(format!(
            "{heading} ({path}, {} bytes; first {} bytes shown inline):\n{head}…\n(read {path} for the rest)",
            disk_bytes.unwrap_or(doc.text.len() as u64),
            head.len(),
        ))
    }
}

/// The crown's own `get_ticket` view's `crown`: what it is for, then how
/// the board wakes it, followed by any non-empty user-authored global and
/// board `CROWN.md` files (T-1515).
pub fn crown_view_with(
    global: Option<CrownDocInput<'_>>,
    board: Option<CrownDocInput<'_>>,
) -> String {
    crown_view_with_sizes(global, board, [None, None], true)
}

/// Assembles the same view from bounded daemon reads, reporting each original disk size.
pub fn crown_view_with_sizes(
    global: Option<CrownDocInput<'_>>,
    board: Option<CrownDocInput<'_>>,
    sizes: [Option<u64>; 2],
    proposes: bool,
) -> String {
    // The shapes `propose_change` takes ride with the rules (T-1573), so a
    // crown that read them needs no further call to propose.
    let mut out = format!("{CROWN_ROLE} {CROWN_WAKES}");
    if proposes {
        out.push_str("\n\n");
        out.push_str(CHANGE_SHAPES);
    }
    if let Some(block) =
        global.and_then(|d| format_crown_doc("Global crown instructions", d, sizes[0]))
    {
        out.push_str("\n\n");
        out.push_str(&block);
    }
    if let Some(block) =
        board.and_then(|d| format_crown_doc("Board crown instructions", d, sizes[1]))
    {
        out.push_str("\n\n");
        out.push_str(&block);
    }
    out
}

/// The crown's own `get_ticket` view's `crown` with no user-authored
/// `CROWN.md` files. The first call after a crowning carries the composed
/// view (`Response::CrownRules`, T-930); the receipts carry `CROWN_RULES_AT`.
pub fn crown_view() -> String {
    crown_view_with(None, None)
}

/// Where a crown reads its rules (T-930), in every `start_agent` and
/// `ask_agent` receipt (`wakes`) in place of the 10 KB `CROWN_WAKES` they
/// once repeated. The crown's own `get_ticket` with `full` carries them; a reply
/// carries them too until one that did reached the session's connection
/// since its crowning, compaction or clear, which nothing here promises.
pub const CROWN_RULES_AT: &str = "The board's rules for the crown (what wakes it, who merges, \
     what is a person's) are on this session's own get_ticket with full true, under crown.";

/// The words before the rules where a call carries them (T-930): the
/// call's own answer comes first, then this, then `crown_view()`.
pub const CROWN_RULES_HEAD: &str = "The board's rules for this session's crown (this session's \
     own get_ticket with full true carries them under crown):";

/// What the worktree init script is (T-614), on every `get_ticket`
/// (`worktree_init.about`): the one place an agent learns that a cold
/// worktree is made warm by a file in the repository, so a person's "how do
/// we speed this up" has an answer the agent can find in its own first tool
/// result. The variables are named in lowercase prose so the text passes
/// the lint; the file's own name says the rest.
pub const WORKTREE_INIT_ABOUT: &str = "A script at the repository's root, run once in each new \
     worktree before its agent starts: read from the checkout, run in the worktree through the \
     person's login-shell environment, with the checkout's path in mesimon_checkout and the \
     worktree's in mesimon_worktree (uppercase, as every mesimon variable). Where a build cache \
     is seeded or dependencies installed so the worktree starts warm; absent, nothing runs, and \
     a failure stops the launch. worktree_error reports what the script said. A new start retries setup. Only the person can skip it.";

/// What a note's `Summary` heading does (T-696), on every `get_ticket`
/// (`summary.about`, T-710): the one place an agent asked for "a checklist
/// on the ticket" learns the heading and the box spelling from its own tool
/// result. `write_note`'s description says it in fewer bytes; an agent that
/// went looking for the convention in the plugin's files found neither.
///
/// What a box is (T-727): "progress worth seeing" gave one worker eight
/// boxes and the next one, a box for the merge the board does by itself,
/// and a finished job with its boxes still open. A box is one stage of the
/// job as the person would watch for it, or a step only a person can take;
/// the board's own doings are none; an open box reads as work left, so a
/// finished job leaves none. Said once here, in the agent's own first tool
/// result, and in fewer words on `write_note`.
///
/// The plain line (T-743): "a plain line is read first, as the one-line
/// summary" and "a job without such stages has the plain line alone" read
/// as an ask: workers wrote one on every ticket, and the author found it a
/// card line spent on little. The boxes are what the person reads the card
/// for; a plain line is said to cost that line and to wait for a person's ask.
/// Then it cost nothing (T-829): the author took plain lines off the card
/// ("i never liked it anyway"), so the summary is its boxes and a plain line
/// is said to stay the note's.
///
/// What a box holds and when it is ticked went (T-932): the person's rule
/// is that the board says what it does, never how to work, so T-727's
/// criterion is the person's to put in their own prompts. What the card
/// does with the heading, a box and an open box stays.
pub const SUMMARY_ABOUT: &str = "A note section headed `Summary` is what the ticket's card \
     shows: a `- [ ] …` item is a box the person ticks on the board, counted as progress, and \
     an open box reads as work left. Only the boxes reach the card; any other line there stays \
     the note's. A pull request's address on a plain line there (no box) names it as the ticket's: one \
     its work opened in another repository, or one it reviewed; the board reads it from the \
     forge and shows it beside the ticket's own.";

/// Generated title text only. Never cut source rows or their resolved marks.
const CHILD_TITLE_BYTES: usize = 256;
const SUMMARY_TITLE_BYTES: usize = 4096;

/// Project all notes before the crown's compact read counts and drops done
/// rows. Resolve against the same board for the entire answer, independently
/// of the background index used for phone refreshes.
pub fn agent_summary(
    board: &crate::board::Board,
    story: &crate::board::Ticket,
    mode: crate::summary::Subtasks,
    notes: impl Iterator<Item = (ulid::Ulid, String)>,
) -> crate::command::AgentSummaryView {
    use crate::command::{AgentSummaryRow, AgentSummaryView};
    use crate::summary::{extract, Subtask};
    use std::collections::{HashMap, HashSet};

    let mut rows = Vec::new();
    let mut resolved = HashMap::new();
    let mut named = HashSet::new();
    let mut titles = Vec::new();
    for (note, body) in notes {
        for item in extract(&body) {
            let (done, child_key, child_state) = if let Some(key) = mode.key(&item) {
                let child = resolved
                    .entry(key.to_owned())
                    .or_insert_with(|| Subtask::resolve(board, story.id, key));
                let (current, state) = match &*child {
                    Subtask::Missing => (key, "missing"),
                    Subtask::ThisTicket => (story.short_key.as_str(), "this_ticket"),
                    Subtask::Linked { ticket, archived, .. } => {
                        if named.insert(ticket.id) {
                            titles.push((rows.len(), ticket.title.as_str()));
                        }
                        let state = if *archived {
                            "archived"
                        } else if ticket.is_archived() {
                            "snoozed"
                        } else {
                            "live"
                        };
                        (ticket.short_key.as_str(), state)
                    }
                };
                (child.done(), Some(current.to_owned()), Some(state.to_owned()))
            } else {
                (item.done, None, None)
            };
            rows.push(AgentSummaryRow {
                note,
                text: item.text,
                done,
                child_key,
                child_title: None,
                child_state,
            });
        }
    }
    // Completed rows can disappear in compact reads. Give open rows first
    // claim on the title budget without changing the order of the answer.
    let mut left = SUMMARY_TITLE_BYTES;
    for done in [false, true] {
        for &(index, title) in &titles {
            let row = &mut rows[index];
            if row.done != done || left < "…".len() {
                continue;
            }
            let mut title = crate::text::scrub_text(title);
            let limit = left.min(CHILD_TITLE_BYTES);
            if title.len() > limit {
                title.truncate(crate::text::cap_bytes(&title, limit - "…".len()).len());
                title.push('…');
            }
            left -= title.len();
            row.child_title = Some(title);
        }
    }
    AgentSummaryView { about: SUMMARY_ABOUT.into(), rows, ticked: 0 }
}

/// How much of the description rides `get_ticket` (T-896): four times what
/// the crown's longest brief has run to. The whole of it
/// is one `read_note` away, and [`describe`] says so when it cuts; 4 KiB
/// until then, cut to a bare `…`, which a crown read as the whole brief.
pub const DESCRIPTION_MAX_BYTES: usize = 16 * 1024;

/// The description as `get_ticket` carries it: whole within `max`, and past
/// it the longest head that fits ending in `…`, with the words that say how
/// long the whole is, how much is here, and that `read_note` on `note`
/// returns all of it (T-896). The words are the field's own, so a model
/// that never read the tool text still learns where the rest is.
pub fn describe(text: &str, note: ulid::Ulid, max: usize) -> (String, Option<String>) {
    let head = crate::text::cap_bytes(text, max);
    if head.len() == text.len() {
        return (text.to_string(), None);
    }
    let words = format!(
        "the description is {} bytes and this is its first {}; read_note with note {note} \
         returns the whole of it",
        text.len(),
        head.len()
    );
    (format!("{head}…"), Some(words))
}

/// How much of a plan rides `get_ticket`'s `needs_you.plan` (T-991): enough
/// to name the plan on a read for a `seen` stamp, where the whole cost a
/// crown 30 KB a read (T-975's, beside 4–7 KB for the rest of the view). A
/// keyed read with `plan` carries the whole.
pub const PLAN_HEAD_MAX_BYTES: usize = 512;

/// A plan's head as `get_ticket` carries it (T-991): whole within `max`,
/// past it its longest head on a character boundary ending in `…`.
pub fn plan_head(text: &str, max: usize) -> String {
    let head = crate::text::cap_bytes(text, max);
    if head.len() == text.len() {
        return text.to_string();
    }
    format!("{head}…")
}

/// What the ticket's own key is to the person (T-715), on a session's read
/// of its own ticket (`key_about`): everything the session says is read
/// beside the ticket, so its key is a lookup for the card already in view.
/// A worker wrote "the open items on the T-132 card" on T-132's own page.
/// Transient result data, so it may instruct: the first wording only
/// described the reader, and the rig's Sonnet worker read it and wrote
/// "Nothing is still open on T-1" all the same.
pub const KEY_ABOUT: &str = "Words to the person about this ticket call it \"this ticket\", not \
     its key: the person reads this session beside it, in its pane, its page and its notes, \
     where the key is one more lookup. A key is for naming another ticket.";

/// What `list_board`'s `daemon` field is (T-941): a stamp comparison and
/// the reload fact, nothing about what to do. A crown merged daemon fixes,
/// the binary was rebuilt, and the daemon that ran the night was the old one.
pub const DAEMON_ABOUT: &str = "binary compares the file at path now with the one this daemon \
     started from, by modification time and size, so differs says the file changed since, not \
     which code is newer. A rebuild or an install replaces the file and the running daemon \
     keeps the code it started with until it restarts.";

/// What `get_ticket`'s `context` is (T-969), beside it: where the number
/// is read and what it is not. A crown learned a worker stood at 80% of
/// its window from the person; this says the source and the limit of the
/// fact, nothing of what to do at any number (T-930).
pub const CONTEXT_ABOUT: &str = "tokens is the input of the agent's last request, cached or \
     not, against its model's context window (window, pct its share): read off the session's \
     transcript every 30 seconds and at each turn's end, not the engine's own counter, so it \
     trails a request in flight. compacted: the transcript's last word is a compaction, and \
     the next reply measures what it kept. Absent where no transcript was read or the window \
     is unknown.";

/// What `get_ticket`'s `cost` is (T-969), beside it: the board's
/// price-table estimate, said as the card's own words say it (T-327), and
/// nothing of what to weigh it against (T-930).
pub const COST_ABOUT: &str = "usd is the board's estimate, not a bill: every token the \
     ticket's sessions spent, read off their transcripts and their mods' turn reports, at the \
     model's published API list price; on a subscription plan it is what the work would have \
     cost on the API. tokens counts all of them, by kind beside it; unpriced is the part of \
     models with no price here.";

/// What a worker the crown started is told about the board it works on
/// (T-599), on its own `get_ticket` view: `CROWN_WAKES`'s counterpart. A
/// worker under a crown addressed "the author" with four commands, two of
/// them (the merge, copying the release stamp) the board's and the crown's;
/// and it left three loops running past its last turn, which read as
/// unfinished work for ten hours. The facts stay; how its report reads and
/// what its turn leaves were cut (T-930, the rig's WR1 measures the report).
/// It said the board "closes the ticket" until T-1037: a column's
/// `on_merged` is what moves a merged ticket, and a board may have none.
/// What a turn's end tells the crown (T-1068) is `crownwake`'s table seen
/// from the worker: told only that pane words reach no one and that a hand
/// wakes the crown, workers under a crown raised one to announce a turn the
/// board already reports. A finish is silent while `Pending::busy` holds,
/// the train holds a delivery or a finish (`Due::Hold`) until the merge or
/// `hear_deferred`, a merge step's own turn is silent and only a merge after
/// it is heard (a failed rebase promises none), and the line never carries
/// the pane.
pub const WORKER_UNDER_CROWN: &str = "The board's crown, the agent coordinating this board \
     from another ticket, owns this seat. Under a crown the merge is the board's: the \
     merge train lands a finished branch, else the crown does, and the board asks for its \
     rebase. Where a merge moves the ticket is a column's setting, automove's on_merged \
     where the ticket's column has one. The board reads a background task or monitor still running \
     after a turn as unfinished work: the branch is not merged behind it, and the crown is \
     told. Words in the pane reach no one. The board tells the crown of a turn's end by \
     itself, in one sentence naming the ticket and what changed, not the pane's words: new \
     commits as delivered, a turn the crown's words started as their answer, and any other \
     turn as finished, only while nothing else is pending on this ticket (no words waiting \
     for this session, no other turn running, no hand up, no question or plan open, no merge \
     step under way). Where the merge train will land the branch, a delivery or a finish is \
     told at the merge, or once the train will not take it. A turn on the board's rebase ask \
     is not told by itself; a merge after it is. A helper on this ticket (get_ticket's \
     helpers) is a session of its own, with its own notes, in this ticket's folder. \
     raise_hand on this ticket wakes the crown and lights the card.";

/// `WORKER_UNDER_CROWN` for a helper (T-2033): the branch, its merge and the
/// ticket's moves are its primary's, so only the hands and turns are said.
pub const HELPER_UNDER_CROWN: &str = "The board's crown, the agent coordinating this board, \
     started this helper. Words in the pane reach no one. The board tells the crown when a turn \
     its words started ends. raise_hand on this ticket wakes the crown and lights the card.";

/// Words that turn a description into an instruction. Tool text is injected
/// into every request; it may describe, and it may not tell the model what to
/// do or address it directly.
const BANNED_SUBSTRINGS: [&str; 14] = [
    "you ",
    "your ",
    "yours",
    "must ",
    "always ",
    "never ",
    "should ",
    "do not",
    "don't",
    "make sure",
    "remember",
    "important:",
    "note that",
    "be sure",
];

/// Reject text that reads as an instruction rather than a description.
///
/// Deliberately crude and deliberately noisy: a false positive costs one
/// rewrite at compile time, and a false negative ships a sentence into every
/// request of every session for the life of the product.
pub fn lint_tool_text(s: &str) -> Result<(), String> {
    let lower = s.to_lowercase();
    for bad in BANNED_SUBSTRINGS {
        if lower.contains(bad) {
            return Err(format!("tool text reads as an instruction: {bad:?} in {s:?}"));
        }
    }
    // Shouting is an instruction too. Acronyms up to 3 letters are fine (MCP).
    for word in s.split(|c: char| !c.is_ascii_alphabetic()) {
        if word.len() >= 4 && word.chars().all(|c| c.is_ascii_uppercase()) {
            return Err(format!("tool text shouts: {word:?} in {s:?}"));
        }
    }
    Ok(())
}

// ------------------------------------------------------------------- tools

/// The complete tool surface. Eight tools for every agent, and there is
/// deliberately no tool to spawn a session, kill a session, delete a ticket,
/// read a transcript, or grant anything, and the one cost an agent reads is
/// the card's own, on the crown's `get_ticket` where a person turns Crown
/// reads cost on (T-969), beside a context fill the daemon reads off the
/// transcript for it. A tool that does not
/// exist cannot be granted by accident at 11pm, and cannot be talked into
/// firing by injected ticket text. The crown's keyed tools (T-411 and after)
/// are the named exceptions — archive, rename, workspace, start, sleep, ask,
/// answer, accept and merge, each on another ticket, each refused for every
/// caller the daemon does not find crowned.
///
/// The two note tools are D10's T1 ANNOTATE tier — the one tier that names a
/// home for text an agent writes about its own ticket, which is the argument
/// tags never had (see `agent_allows`). They cost what every tool costs, and
/// they are what lets a description reach the agent without a single token
/// being injected into its conversation.
///
/// `create_ticket` is the one tool that touches a ticket other than the
/// caller's — by making it. It is what an agent does with work it found and
/// was not asked for: file it where a human will see it, instead of doing it
/// unasked or dropping it. The new card has no session and no tool starts
/// one; the human decides what happens next, on the board.
///
/// `tag_ticket` (T-164) puts one of the board's EXISTING tags on the caller's
/// ticket, or takes it off. The vocabulary stays the human's: an agent may
/// pick from the registry and may not add to it — a name it invents is
/// refused, not registered — so ten tickets tagged by ten agents still speak
/// one language, and nothing an agent does fills an axis or lands on the
/// wrong one. Which names exist, what each axis means and what colour each
/// wears are the user's, through the picker.
///
/// `raise_hand` (T-107) is the one tool that reaches the LOUD register — the
/// `!` mark, the one saturated colour, the header's count, the tmux status
/// line — and it reaches exactly one card: the caller's own. It exists
/// because the board could not tell "I finished the refactor" from "I cannot
/// proceed until somebody chooses an auth provider": both end a turn, both
/// land in REVIEW, and only one of them is waiting on a person. Claude Code's
/// own `AskUserQuestion` already lights a card, but it FREEZES the turn on a
/// modal in the pane; this is the same message with the turn over and the
/// answer owed whenever the user likes.
///
/// The `reason` is required rather than optional on purpose. A mark with no
/// words makes the user open the ticket to learn anything at all, which is
/// the cost the board exists to remove — and requiring it is also the one
/// honest way to ask the model whether it has something to say, given that
/// tool text may describe and may never instruct.
pub fn tools() -> Vec<Value> {
    vec![
        json!({
            "name": "get_ticket",
            "description": "State, seen, who merges (merge), the summary, PRs. Worker self: description, open hands, context, turn_secs, expected_secs. Workers and crown peers: five notes, notes_omitted. Crown: tier, provider, queue, keyed asks_sent, context and cost under Crown reads context / cost. Crown self: all notes (description first for read_note), open hands, 3 resolved_asks, resolved_asks_omitted. Full adds allowed_tags and the columns move_ticket accepts and what each is for. Crown self full: description, up to 16 resolved_asks, crown_docs, board_helpers, rules, playbooks, proposal formats. Rules also arrive on context or rule changes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Ticket key." },
                    "plan": { "type": "boolean" },
                    "full": { "type": "boolean" },
                },
                "additionalProperties": false,
            },
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "list_board",
            "description": "Returns the mesimon board: every column in order, what each \
                            column is for in the user's words (column_descriptions), every \
                            ticket's key, title and column, the agent tiers a ticket may \
                            start on (crown only), each with when to use it in the user's words (tiers: \
                            description, is_default), and the other tickets whose agent holds \
                            the shared checkout (checkout_held_by). Crown rows identify each seat's provider, launch tier and helpers; helpers names the board's. queued counts waiting entries and in_flight counts outstanding crown asks; absent counts are zero. get_ticket on the selected seat supplies its seen for ask_agent.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "move_ticket",
            // At the byte cap: every clause here paid for itself by dropping
            // one elsewhere (T-376 bought the automove sentence).
            "description": "Moves this session's ticket, or with key another's (crown only), \
                            to a column in get_ticket's allowed_columns; others are refused. \
                            The board itself moves it (get_ticket's automove) when a turn \
                            starts or ends. Position is priority; the same column reorders.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    // A plain string, NOT an enum: see the module header.
                    "to_column": {
                        "type": "string",
                        "description": "A name from allowed_columns.",
                    },
                    "idempotency_key": {
                        "type": "string",
                        "description": "Optional. Same key replays result.",
                    },
                    "key": { "type": "string", "description": "Optional. Another ticket's key; crown only." },
                    "before": {
                        "type": "string",
                        "description": "Optional. Land above this key; default top.",
                    },
                    "seen": {
                        "type": "string",
                        "description": "With key: get_ticket's seen stamp; stale refuses.",
                    },
                },
                "required": ["to_column"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "read_note",
            "description": "Returns the full markdown text of one note on this session's \
                            ticket, or with key another ticket's (crown only). A full get_ticket lists every note id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note": { "type": "string", "description": "A note id from get_ticket." },
                    "with_rev": { "type": "boolean", "description": "True returns {text, rev} for edit_note or write_note instead of plain markdown." },
                    "key": { "type": "string", "description": "Optional. Another ticket's key; crown only." },
                },
                "required": ["note"],
                "additionalProperties": false,
            },
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "read_attachment",
            "description": "Reads a mesimon-attachment link from a prompt or note on this ticket, or with key another ticket's (crown only). Pictures return image content. Files return their local path, name, media type and byte count. An offset or limit also returns a byte range as UTF-8 or base64.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "offset": { "type": "integer", "minimum": 0, "description": "Starting byte in the file, default zero." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": crate::attachment::READ_BYTES, "description": "Bytes to return, default 16 KiB." },
                    "attachment": { "type": "string", "description": "The id from the attachment link." },
                    "key": { "type": "string", "description": "Optional. Another ticket's key; crown only." },
                },
                "required": ["attachment"],
                "additionalProperties": false,
            },
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "write_note",
            // The plan clause (T-459): agents saved their approved plan here
            // by hand, a second copy of the note `record_plan` had already
            // written off the same approval.
            // The summary clause (T-696): the one place every agent learns
            // that a `Summary` heading is what puts a checklist on the card,
            // and what belongs there — the author: "only if it is going to
            // benefit the user": a task that is theirs, progress worth
            // seeing from the board, something important at a glance. The
            // sentences before it were tightened to make the room.
            // T-727 says what a box is (one stage of the job, ticked as it
            // lands, or a person's step) and what it is not (the board's
            // own merge or move): "progress worth seeing" was read as every
            // step by one worker and as nothing by the next, and "merge the
            // MR" as the example of a person's task primed a box for the
            // merge the board does by itself.
            // T-859 made room for the PR clause: the size refusal says
            // itself when it happens, and the plan clause lost a word.
            // T-932 cut T-727's criterion (one box per stage, ticked as it
            // lands, none for the board's merge): what goes in a box is
            // the person's to ask for; how the card renders it stays.
            "description": "Creates a markdown note on the ticket (key: another's, crown \
                            only) or replaces one. The first note is the description; \
                            empty deletes. An accepted plan is a note already. Under a \
                            `Summary` heading, `- [ ]` boxes show on the card as progress, \
                            and a PR's address on a plain line there is the ticket's.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note": {
                        "type": "string",
                        "description": "Optional. A note id to replace; omitted creates one.",
                    },
                    "rev": { "type": "string", "description": "Current note rev guards replacement or deletion. Omitted writes unconditionally. Saves return the new rev." },
                    "text": {
                        "type": "string",
                        "description": "The whole markdown text.",
                    },
                    "key": { "type": "string", "description": "Optional. Another ticket's key; crown only." },
                },
                "required": ["text"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "edit_note",
            "description": "Replaces one exact passage of a markdown note. Refuses a changed note, zero or multiple matches (including overlaps), or a blank result or one over 32 KiB. Returns the new rev.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note": { "type": "string", "description": "A note id from get_ticket." },
                    "rev": { "type": "string", "description": "From read_note with with_rev true or the last save." },
                    "old_text": { "type": "string", "description": "Nonempty passage including exact whitespace." },
                    "new_text": { "type": "string", "description": "Replacement. Empty removes the passage." },
                    "key": { "type": "string", "description": "Optional. Another ticket's key; crown only." },
                },
                "required": ["note", "rev", "old_text", "new_text"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "create_ticket",
            // At the byte cap: the first clause says WHO works a filed ticket
            // (T-415 — an agent offered to build a sibling ticket in its own
            // session), paid for by "returns key" (the result carries it) and
            // two schema descriptions losing a word. The crown's `tier`
            // (T-584) was paid for by the idempotency key's words (the shim
            // fills it from the client's tool-use id), "(markdown)", "one per
            // group" (the refusal says it) and "if omitted". The crown's
            // `workspace` (T-583) by folding "A ticket is" into a colon and by
            // the descriptions of `column` (list_board names the columns) and
            // `description` (get_ticket says it is the first note). T-932 cut
            // T-394's filing guidance (what a ticket is, the duplicate check,
            // research in notes, the cost of cleanup): how to decide what to
            // file is the person's; who works it and who deletes it stay.
            // T-1073's `title` says what the field is for (the line a person
            // reads on the card; the detail is the description's) and that a
            // person's own title or naming style is theirs. No length: no
            // cap, no truncation, no number.
            "description": "Creates a ticket for a session of its own, not this one; \
                            the user chooses tickets. Agents cannot delete tickets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "A short line the card shows a person; the detail goes \
                                        in description. A title or naming style the person \
                                        gives is theirs, as given.",
                    },
                    // A plain string, NOT an enum: see the module header.
                    "column": { "type": "string" },
                    "description": { "type": "string" },
                    // Names, NOT the registry: see the module header on enums.
                    "tags": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "allowed_tags.",
                    },
                    "idempotency_key": { "type": "string" },
                    // T-584: the crown's pick, by the person's words on each
                    // tier. A worker's ticket is a person's to pick up.
                    "tier": { "type": "string", "description": "Crown only; list_board tiers id." },
                    // A plain string, as `set_workspace`'s (T-583).
                    "workspace": {
                        "type": "string",
                        "description": "worktree|shared_checkout; crown: required.",
                    },
                },
                "required": ["title"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "tag_ticket",
            "description": "Puts one of the board's existing tags on this session's ticket, \
                            or with key another ticket (crown only), or takes one off. A \
                            ticket wears one tag per group, so a tag replaces its groupmate. \
                            get_ticket lists allowed_tags. A crown can propose a new tag.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    // A plain string, NOT an enum: see the module header. A tag
                    // name is the user's word exactly as a column name is.
                    "name": {
                        "type": "string",
                        "description": "A tag name, as spelled in allowed_tags.",
                    },
                    "group": {
                        "type": "integer",
                        "description": "Optional, 1-10. Needed only when the same name exists \
                                        in more than one group.",
                    },
                    "remove": {
                        "type": "boolean",
                        "description": "Optional. True takes the tag off instead of putting it on.",
                    },
                    "key": { "type": "string", "description": "Optional. Another ticket's key; crown only." },
                },
                "required": ["name"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "raise_hand",
            "description": "Adds a hand to this session's ticket (up to nine open at once, one \
                            per item left to the person). A hand for the person stops no turn \
                            and stays across turns until the person lowers it or this session \
                            withdraws it. Same open words return that hand and age; receipt has \
                            id and count. A worker's hand on a ticket the crown started, watches \
                            or holds wakes the crown and comes down once told. Pane text is not \
                            on the board: any step, edit, cleanup or choice left only there \
                            (even non-blocking or in an active exchange) reads as done; an \
                            ordinary finished turn already does.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reason": {
                        "type": "string",
                        "description": "One line shown on the board.",
                    },
                    "ask": {
                        "type": "object",
                        "properties": {
                            "kind": {
                                "type": "string",
                                "description": "The person's reply. notice: an acknowledgement, no answer or permission. decision: one of options. question: written words. step: done, or written words.",
                            },
                            "why": { "type": "string" },
                            "options": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Exact decision choices. A chosen one may be \
                                                followed by one line, `Note: …`, from the person.",
                            },
                            "url": { "type": "string", "description": "Optional clickable link." },
                            "recommend": { "type": "string" },
                            "detail": {
                                "type": "string",
                                "description": "Markdown the person opens under the hand; dropped on the crown route.",
                            },
                            "command": {
                                "type": "string",
                                "description": "step only: one line the person runs, copied whole.",
                            },
                        },
                        "required": ["kind", "why"],
                    },
                    "id": {
                        "type": "string",
                        "description": "Optional. This session's open hand id to reword in place.",
                    },
                    "revision": { "type": "integer" },
                    "operation": { "type": "string" },
                },
                "required": ["reason"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "lower_hand",
            "description": "Withdraws this conversation's stale hand. An answerable ask also takes \
                            its current revision and what changed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The hand's id, from raise_hand or get_ticket." },
                    "revision": { "type": "integer" },
                    "reason": { "type": "string", "description": "What changed so this ask is resolved." },
                    "operation": { "type": "string" },
                },
                "required": ["id"],
                "additionalProperties": false,
            },
        }),
        // The three keyed writers of T-411. They take a key and a `seen`
        // stamp; the daemon refuses a key naming another ticket from a
        // ticket that does not wear the crown, and the refusal says how a
        // person grants one. A key naming the caller's own ticket is an
        // own-ticket call (`crown_target`), which rename_ticket says (T-1161):
        // a worker retitles its own ticket after the person's go.
        json!({
            "name": "rename_ticket",
            "description": "Retitles this session's ticket, or another mesimon ticket (crown \
                            only). key names the ticket and seen is get_ticket's stamp for it; \
                            another ticket that changed since it was read is refused with its \
                            current state.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": {
                        "type": "string",
                        "description": "This session's ticket key, or another's from list_board.",
                    },
                    // T-1073: as `create_ticket`'s title says.
                    "title": {
                        "type": "string",
                        "description": "The new title, a short line the card shows a person. A \
                                        title or naming style the person gives is theirs, as given.",
                    },
                    "seen": { "type": "string", "description": "get_ticket's seen stamp for this ticket." },
                },
                "required": ["key", "title", "seen"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "set_workspace",
            "description": "Chooses another mesimon ticket's workspace (crown only): a \
                            worktree of its own or the shared checkout. Refused once the \
                            ticket has an agent pane or a worktree, the same lock a person \
                            meets, so it is for a ticket nobody has started.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "The ticket's key, from list_board." },
                    // A plain string: `no_column_name_can_reach_a_schema`
                    // refuses every enum, and these two are words anyway.
                    "workspace": { "type": "string", "description": "worktree or shared_checkout." },
                    "seen": { "type": "string", "description": "get_ticket's seen stamp for this ticket." },
                },
                "required": ["key", "workspace", "seen"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "archive_ticket",
            "description": "Archives another mesimon ticket (crown only, if the board lets \
                            it: Crown archives tickets, off unless a person turned it on), or \
                            with restore brings an archived one back to its column. Refused \
                            while that is off, while a session on it is awake (sleep_agent \
                            parks one the crown started) or its terminal is open, or \
                            while its column holds out an unticked summary box. Agents cannot delete a ticket; this \
                            is the reversible form, and the person can restore it too.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "The ticket's key, from list_board." },
                    "restore": { "type": "boolean", "description": "Optional. True restores instead." },
                    "seen": { "type": "string", "description": "get_ticket's seen stamp for this ticket." },
                },
                "required": ["key", "seen"],
                "additionalProperties": false,
            },
        }),
        // The crown's one start (T-412). The daemon spawns; this only asks,
        // behind the board's spawn budget, the one-agent-per-ticket rule and
        // the workspace rules (`crown::judge`, T-583).
        json!({
            "name": "start_agent",
            // At the byte cap. The crown's `tier` (T-584) was paid for by the
            // receipt's own words: its status and budget_left say themselves
            // (a word, never a bool — T-466 — is the shim's to keep). The
            // workspace rules (T-583) by the refusals' list (each refusal is
            // in words), the brief-as-prompt clause and the list of what wakes
            // the crown (`CROWN_WAKES` in the same receipt has both whole),
            // and the `key`, `seen` and `plan` descriptions. What a start sent
            // its agent (T-920) is the receipt's `prompt`: the description
            // says only that a turn's end, not the start, wakes the crown.
            // `expect_secs` (T-973) is a bare property, said in `CROWN_WAKES`,
            // paid for by the shared checkout's `checkout_held_by` clause,
            // which `CROWN_WAKES`' workspace sentence and the refusal carry.
            // `helper` (T-2036) by the receipt's tier, which it says itself,
            // and `workspace`, which the schema cannot require of one shape of
            // the call alone, says so itself.
            "description": "Starts the board's agent on another mesimon ticket (crown only) in \
                            workspace: an unstarted ticket takes it, a worktree or parked agent \
                            keeps its own. Wakes and takes ownership of a parked agent on its current \
                            tier if person-owned. An exited agent wakes only if crown-owned. With helper \
                            (a list_board helpers name): that helper, on this ticket too, its \
                            prompt then text. A turn's end wakes this session, so nothing is \
                            polled.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "seen": { "type": "string" },
                    "workspace": { "type": "string", "description": "Without helper: worktree or shared_checkout." },
                    "plan": { "type": "boolean" },
                    "tier": { "type": "string", "description": "A list_board tiers id." },
                    "helper": { "type": "string" },
                    "text": { "type": "string" },
                    "expect_secs": { "type": "integer" },
                },
                "required": ["key", "seen"],
                "additionalProperties": false,
            },
        }),
        // The crown's sleep (T-539): `x` on a card the crown started. Kill
        // stays in the never-tier; a park keeps the conversation and a
        // person's `c` undoes it. Scoped to `started_by` so a person's own
        // agent — the one they may be mid-conversation with — is never
        // parked under them by an agent, unless the person handed that
        // ticket's follow-through to the crown with a watch (T-1104).
        json!({
            "name": "sleep_agent",
            // `helper` (T-2036) was paid for by what a person's `c` does and
            // the two keyed descriptions every sibling carries.
            "description": "Parks another mesimon ticket's agent (crown only), as x on its \
                            card does, or with helper that helper alone: the conversation is kept, and \
                            start_agent wakes it. Only an agent the \
                            crown started or one on a ticket it watches, once idle, \
                            stopped on a plan or a usage limit, or ended on an error. A parked agent holds no seat in the crown's \
                            budget until it is woken; move_ticket then closes its ticket in the done column, and \
                            archive_ticket, where the board lets it, reclaims its worktree.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "seen": { "type": "string" },
                    "helper": { "type": "string", "description": "A get_ticket helpers name." },
                    "tier": { "type": "string", "description": "With two of that name: which." },
                },
                "required": ["key", "seen"],
                "additionalProperties": false,
            },
        }),
        // The crown's ask (T-413): words for another ticket's agent, held on
        // its card until a person sends them. The direct prompt stays in the
        // never-tier. The queue can deliver directly to an
        // agent the crown started (T-550) or whose ticket it watches (T-734).
        // At the cap: `key` and `seen` read as every keyed sibling's.
        // `expect_secs` (T-973) is a bare property, said in `CROWN_WAKES`,
        // paid for by "(asked says where they stand)", which `CROWN_WAKES`
        // says whole; beside T-974's steer clause, `deliver`'s "Optional: "
        // went too, its "(default)" saying the same.
        json!({
            "name": "ask_agent",
            // `helper` and `tier` (T-2036) are said once, on `helper`.
            "description": "Queues words on another ticket's card for its agent (crown \
                            only). A person sends (^y) or drops (^u) held words. \
                            An agent the crown started or watches gets them \
                            as deliver says. Refused with no agent, \
                            at once at a dialog, or while its last ask is still outstanding, \
                            except now or immediately in a running turn. A turn ending after \
                            them wakes this session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    // T-969: a `/` text is the box's (`road::is_command`),
                    // measured with `/compact` on Claude Code 2.1.310 and
                    // Codex 0.164.0.
                    "text": { "type": "string", "description": "Words; one led by / is typed and entered as a command." },
                    "seen": { "type": "string" },
                    "helper": { "type": "string", "description": "A get_ticket helpers name." },
                    "tier": { "type": "string" },
                    "plan": { "type": "boolean" },
                    "deliver": { "type": "string", "description": "idle (default), now, immediately." },
                    "expect_secs": { "type": "integer" },
                },
                "required": ["key", "text", "seen"],
                "additionalProperties": false,
            },
        }),
        // The crown's ask to another board's crown (T-733): the words go to
        // that board's daemon, which queues them for its crown as this
        // board's crown's asks are queued for a worker; the reply is the
        // same tool back, and arrives as this session's prompt.
        json!({
            "name": "ask_board",
            "description": "Sends words to the crown of another mesimon board on this machine \
                            (crown only): one a person linked with this board, named as \
                            list_board's linked_boards names it. The words land on that \
                            crown's card and reach it as its next prompt, or wait \
                            there for a person's send. Its reply \
                            comes back the same way, as this session's next prompt. Refused \
                            for a board not linked, not open, or without a crown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "board": { "type": "string", "description": "A linked board's name or path." },
                    "text": { "type": "string", "description": "Words a person would type." },
                },
                "required": ["board", "text"],
                "additionalProperties": false,
            },
        }),
        // The crown's answer to a connected assistant (T-2062): the one
        // road its words take off this Mac to one. The daemon binds the
        // handle to the ask it handed this session and takes one answer.
        json!({
            "name": "answer_assistant",
            "description": "Answers an ask a connected assistant made of this crown (crown \
                            only), once. reply is the handle that ask's prompt carried; an \
                            unanswered question's is also listed on this session's own \
                            get_ticket under assistant_asks, a notice's is not. \
                            The text leaves this computer through Remote Control's service \
                            for the assistant and its maker, whatever the person lets that \
                            assistant read of notes: text alone, up to 8 KiB, refused whole \
                            past that. Refused for a handle already answered, one this \
                            session was not handed, and once the person turned that \
                            assistant's Words to the crown off or disconnected it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reply": { "type": "string", "description": "The ask's reply handle." },
                    "text": { "type": "string", "description": "The answer, as plain text." },
                },
                "required": ["reply", "text"],
                "additionalProperties": false,
            },
        }),
        // The crown's answer (T-569): Remote Control's screen-verified
        // dialog road for a question from a worker the crown started. The daemon
        // enforces the structure; which questions stay a person's is the
        // crown's judgement, described here and in the receipt.
        json!({
            "name": "answer_agent",
            "description": "Answers an agent the crown started (crown only) via \
                            needs_you.request with index, text or answers (one per question). \
                            The person owns secrets or credentials, spend or quota, destructive \
                            or irreversible acts (deleting, force-pushing, publishing, sending \
                            to people), choices the brief leaves open, scope beyond it, batches with \
                            one (submitted whole). Returns answered, input_sent or unknown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "seen": { "type": "string" },
                    "request": { "type": "string" },
                    "index": { "type": "integer" },
                    "text": { "type": "string" },
                    "answers": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "index": { "type": "integer" },
                                "indices": { "type": "array", "items": { "type": "integer" } },
                                "text": { "type": "string" },
                            },
                            "additionalProperties": false,
                        },
                    },
                },
                "required": ["key", "seen", "request"],
                "additionalProperties": false,
            },
        }),
        // The crown's plan accept (T-582): the board's own accept (T-420),
        // Enter on the dialog's default row once the screen shows it there,
        // for a plan an agent the crown started stops on. With change, the plan is sent
        // back instead: the words go into the dialog's feedback row, as a
        // person's typing there does. The tool says what goes in, never
        // what the agent does with it.
        json!({
            "name": "accept_plan",
            "description": "Accepts the plan an agent the crown started stops on (crown \
                            only): Enter on its dialog's default row. \
                            request: needs_you.request; needs_you.plan is the plan. With change \
                            (Claude or agy): the words go in through the feedback row, Tell \
                            Claude what to change, instead. A plan past the brief is a \
                            person's. Outcome: \
                            accepted, input_sent, queued (checkout busy) or unknown; with \
                            change, input_sent or unknown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "The ticket's key, from list_board." },
                    "seen": { "type": "string", "description": "get_ticket's seen stamp." },
                    "request": { "type": "string", "description": "needs_you.request." },
                    "change": { "type": "string" },
                },
                "required": ["key", "seen", "request"],
                "additionalProperties": false,
            },
        }),
        // The crown's refusal of a permission (T-2083). It takes words and no
        // decision: there is nothing here to allow one with, by name, by
        // value or by an argument left out.
        json!({
            "name": "deny_permission",
            "description": "Refuses the permission an agent the crown started stops on (crown \
                            only), and gives it text to go on with instead. \
                            request: needs_you.request; needs_you.permission is what it asks. \
                            It only denies: allowing one is the person's, and so is one the \
                            ticket's work needs. A person's own answer wins. Outcome: \
                            redirected (the agent took the words), denied (refused, the words \
                            did not go in), input_sent (unconfirmed) or unknown (nothing sent).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "seen": { "type": "string" },
                    "request": { "type": "string" },
                    "text": { "type": "string" },
                },
                "required": ["key", "seen", "request", "text"],
                "additionalProperties": false,
            },
        }),
        // The crown's merge (T-613): `m` on another ticket's page, for the
        // branches the merge train will not land — the train off, the
        // ticket out of it by `t`, a column the train stops short of. The
        // same ff-only road; the never-tier's
        // `MergeTicket` stays where it is, since no agent names a ticket id.
        json!({
            "name": "merge_ticket",
            "description": "Merges another mesimon ticket's worktree branch into its base \
                            (crown only), \
                            fast-forward only, as m on its page does, then tells its agent \
                            where the merged notice is on. For a ticket whose get_ticket merge \
                            reads by: crown; the train's wait for the train, a person's for the \
                            person. Refused on this session's ticket, at merge_state \
                            needs_rebase (ask_agent asks the rebase first), merged or absent, \
                            under a working agent, and in the train's rebase turn.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "The ticket's key, from list_board." },
                    "seen": { "type": "string", "description": "get_ticket's seen stamp." },
                },
                "required": ["key", "seen"],
                "additionalProperties": false,
            },
        }),
        // The crown's watch (T-712): the board's wake for a ticket the crown
        // did not start. Nothing goes to that ticket's agent — a watch is a
        // listener, not a road — so a person's agent stays the person's.
        json!({
            "name": "watch_ticket",
            // At the byte cap: the refusals (this session's ticket, an agent
            // the crown started) are in words, and `key` and `seen` read as
            // every keyed sibling's.
            "description": "Watches another mesimon ticket (crown only, if the board lets \
                            it: Crown watches tickets, on unless a person turned it off), \
                            one a person started: the board then wakes this session when \
                            it delivers, finishes a turn, raises its hand or is merged, as \
                            for an agent the crown started; the watch ends when, \
                            after a merge under it, none of get_ticket's prs is still \
                            open, or with unwatch. Its merged prs' deploys and failed \
                            pipelines wake it after. Its agent gets ask_agent's words and \
                            sleep_agent's park as one the crown started does; its question \
                            or plan stays the person's. A loop that polls holds the merge train \
                            and the wake.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "unwatch": { "type": "boolean", "description": "True stops watching." },
                    "seen": { "type": "string" },
                },
                "required": ["key", "seen"],
                "additionalProperties": false,
            },
        }),
        // The crown's train hold (T-919): `t` on another ticket's page, with
        // the state asked for spelled out, so a crown that reviews before
        // the train lands a branch can keep it out and hand it back. The
        // never-tier's `SetManualMerge` stays where it is.
        json!({
            "name": "hold_ticket",
            "description": "Holds another mesimon ticket out of the merge train, as t on its \
                            page does, or returns it (crown only). hold: the train neither \
                            merges its branch nor asks a rebase, so its delivery wakes this \
                            session for review; on a merged branch it holds the commits to \
                            come (no merge is undone). return: the train's own gates and \
                            order decide; nothing merges at once. Refused on this session's \
                            ticket, a shared checkout and a return of a person's hold. \
                            get_ticket's held reads crown \
                            or person.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "action": { "type": "string", "description": "hold or return." },
                    "seen": { "type": "string", "description": "get_ticket's seen stamp." },
                },
                "required": ["key", "action", "seen"],
                "additionalProperties": false,
            },
        }),
        // The crown's proposed setup change (T-1573): a hand of kind
        // `change` on the crown's own ticket, its body a file; only the
        // person's Apply writes. The shapes ride in the crown's own
        // `get_ticket full` and in `help` (`CHANGE_SHAPES`), not here.
        json!({
            "name": "propose_change",
            "description": "Propose rules, tiers, columns, settings, helpers or a tag (crown only, if the board lets it: Crown proposes setup). \
                            Opens a hand, writes nothing. The person approves or rejects it whole, with an optional note. \
                            Only approval changes the board. Changed targets block approval. The reply says approved or rejected. \
                            After a question the proposal waits for renewal by id (even unchanged) or lower_hand(id, revision, reason, operation).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reason": { "type": "string" },
                    "why": { "type": "string" },
                    "changes": {
                        "type": "array",
                        "items": { "type": "object" },
                        "description": "Shapes in help.",
                    },
                    "seen": { "type": "string", "description": "list_board's setup." },
                    "id": { "type": "string", "description": "One to replace." },
                },
                "required": ["reason", "changes", "seen"],
                "additionalProperties": false,
            },
        }),
        // The crown's sample (T-973): what the board reads of an agent the
        // crown started, at the call, off the writer thread. Says what the
        // reading is and what it is not; never when to read or what to do
        // with it (T-930).
        json!({
            "name": "sample_agent",
            // `helper` (T-2036) was paid for by the switch's default and what
            // the refusals say themselves.
            "description": "Reads another mesimon ticket's agent, or with helper that helper's \
                            screen alone, as the board sees it at this \
                            moment (crown only, if the board lets it: Crown samples agents): \
                            turn_secs, the tool in flight and \
                            for how long, the last five tools, the last text it wrote, its \
                            background tasks and the last 40 rows of its pane, each bounded. \
                            Only an agent the crown started. A reading by the board, not the \
                            agent's own count, and not proof that it is stuck or progressing; \
                            the agent is sent nothing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "helper": { "type": "string", "description": "A get_ticket helpers name." },
                    "tier": { "type": "string", "description": "With two of that name: which." },
                },
                "required": ["key"],
                "additionalProperties": false,
            },
            "annotations": { "readOnlyHint": true }
        }),
        // T-1105: mesimon's own docs and key and settings tables, searched.
        // The one tool about the program rather than the board, answered by
        // the shim from text compiled in (`help::answer`): no ticket, no
        // session, no daemon. What it costs a session that never asks is
        // this definition alone.
        json!({
            "name": "help",
            "description": "Answers questions about mesimon itself, the program running this \
                            board, from its docs and this build's key, Settings, column \
                            settings and Esc menu tables: keys, settings, workspaces and \
                            worktrees, merging, the crown, notifications, themes, Remote \
                            Control, installing, updating and stopping. Returns the passages \
                            matching query, ranked, or the topics for an empty one. Reads no \
                            ticket and changes nothing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "The question, in the person's words." },
                },
                "additionalProperties": false,
            },
            "annotations": { "readOnlyHint": true }
        }),
    ]
}

/// `initialize`'s result.
///
/// Declares `tools` and nothing else — no `resources` (which is what makes
/// Claude Code probe the non-spec `skills/list`), no `prompts`, no `logging`
/// (a dead channel: a `notifications/message` during a tool call never reaches
/// the model), no `subscribe`, no `listChanged`.
///
/// There is no `instructions` key, and there is no code path that can add one.
pub fn initialize_result(client_protocol: Option<&str>) -> Value {
    let protocol = client_protocol
        .filter(|p| SUPPORTED_PROTOCOLS.contains(p))
        .unwrap_or(SUPPORTED_PROTOCOLS[0]);
    json!({
        "protocolVersion": protocol,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
    })
}

/// One parsed `tools/call`. The ticket is never a parameter: it comes from the
/// session the connection is bound to, so an agent cannot address another
/// ticket even by guessing an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCall {
    /// `key` names another ticket (T-411): the crown's road, refused by the
    /// daemon on every other ticket.
    GetTicket {
        key: Option<String>,
        full: bool,
        /// With `key`: the plan its agent stopped on, whole (T-991).
        plan: bool,
    },
    ListBoard,
    MoveTicket {
        to_column: String,
        idempotency_key: Option<String>,
        key: Option<String>,
        before: Option<String>,
        seen: Option<String>,
    },
    ReadAttachment {
        offset: Option<usize>,
        limit: Option<usize>,
        attachment: ulid::Ulid,
        key: Option<String>,
    },
    ReadNote {
        with_rev: bool,
        note: ulid::Ulid,
        key: Option<String>,
    },
    EditNote {
        note: ulid::Ulid,
        rev: String,
        old_text: String,
        new_text: String,
        key: Option<String>,
    },
    WriteNoteGuarded {
        note: ulid::Ulid,
        rev: String,
        text: String,
        key: Option<String>,
    },
    WriteNote {
        note: Option<ulid::Ulid>,
        text: String,
        key: Option<String>,
    },
    RenameTicket {
        key: String,
        title: String,
        seen: String,
    },
    SetWorkspace {
        key: String,
        workspace: String,
        seen: String,
    },
    ArchiveTicket {
        key: String,
        restore: bool,
        seen: String,
    },
    StartAgent {
        key: String,
        seen: String,
        plan: bool,
        /// A tier id (or name) from `list_board`'s `tiers` (T-584).
        tier: Option<String>,
        /// A word, validated by the daemon (T-583).
        workspace: String,
        /// The turn's expected duration in seconds (T-973).
        expect_secs: Option<u64>,
    },
    SleepAgent {
        key: String,
        seen: String,
    },
    /// One of the four above and below with `helper` (T-2036).
    Helper {
        key: String,
        helper: String,
        tier: Option<String>,
        /// Absent for a sample, which takes none.
        seen: Option<String>,
        act: HelperAct,
    },
    /// The crown's merge (T-613).
    MergeTicket {
        key: String,
        seen: String,
    },
    /// The crown's sample of an agent it started (T-973).
    SampleAgent {
        key: String,
    },
    /// mesimon's docs, searched (T-1105). Answered by the shim from text
    /// compiled in; it never becomes a `Command`.
    Help {
        query: String,
    },
    /// The crown's watch (T-712), or with `unwatch` its end.
    WatchTicket {
        key: String,
        unwatch: bool,
        seen: String,
    },
    /// The crown's train hold (T-919): `hold` true for `action: hold`,
    /// false for `action: return`. A required word, never a toggle.
    HoldTicket {
        key: String,
        hold: bool,
        seen: String,
    },
    /// The crown's proposed setup change (T-1573): the crown's shapes as
    /// sent, read by the daemon (`proposal::build`).
    ProposeChange {
        reason: String,
        why: String,
        changes: Vec<Value>,
        seen: String,
        id: Option<String>,
    },
    AskAgent {
        key: String,
        text: String,
        seen: String,
        plan: bool,
        /// When the words go (T-600, T-601): the queue's idle, now, or
        /// Claude Code's send-now.
        deliver: Deliver,
        /// The turn's expected duration in seconds (T-973).
        expect_secs: Option<u64>,
    },
    /// Words for a linked board's crown (T-733): `board` names it as
    /// `list_board`'s `linked_boards` does.
    AskBoard {
        board: String,
        text: String,
    },
    /// The crown's answer to a connected assistant's ask (T-2062), by the
    /// handle the board gave that ask.
    AnswerAssistant {
        reply: String,
        text: String,
    },
    /// Exactly one of `index`, `text` (T-569) and `answers` (T-571).
    AnswerAgent {
        key: String,
        seen: String,
        request: String,
        index: Option<usize>,
        text: Option<String>,
        answers: Option<Vec<crate::mesophon::QuestionAnswer>>,
    },
    AcceptPlan {
        key: String,
        seen: String,
        request: String,
        /// The words that send the plan back (T-943), as they came: the
        /// daemon refuses what a dialog cannot take, and rewrites nothing.
        change: Option<String>,
    },
    /// The crown's refusal of a permission (T-2083): words, and no decision.
    DenyPermission {
        key: String,
        seen: String,
        request: String,
        text: String,
    },
    CreateTicket {
        title: String,
        column: Option<String>,
        description: Option<String>,
        /// Tag NAMES, resolved against the registry by the daemon. Empty when
        /// the argument was absent.
        tags: Vec<String>,
        idempotency_key: Option<String>,
        /// The crown's tier pick (T-584).
        tier: Option<String>,
        /// A word, validated by the daemon, which requires it of the crown
        /// (T-583).
        workspace: Option<String>,
    },
    TagTicket {
        name: String,
        group: Option<u8>,
        remove: bool,
        key: Option<String>,
    },
    TypedHand {
        id: Option<String>,
        reason: String,
        edit: Box<crate::person_hand::HandEdit>,
    },
    WithdrawAsk {
        id: String,
        revision: u64,
        operation: Option<uuid::Uuid>,
        reason: String,
    },
    RaiseHand {
        reason: String,
    },
    /// `raise_hand` with an id: this session's open words replaced in place.
    ReplaceHand {
        id: String,
        reason: String,
    },
    LowerHand {
        id: String,
    },
}

/// An optional boolean argument: absent or null is `false`, anything but a
/// boolean is refused by name (the `restore` rule, shared since T-434).
fn flag(args: &Value, name: &str) -> Result<bool, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(v) => v.as_bool().ok_or_else(|| format!("{name} must be a boolean, not {v}")),
    }
}

/// `ask_agent`'s level (T-601). A crown session keeps the tool list it was
/// launched with, and T-600's said `now: true`; it is read as `deliver:
/// "now"` for as long as such a session lives.
fn deliver(args: &Value) -> Result<Deliver, String> {
    let legacy = if flag(args, "now")? { Deliver::Now } else { Deliver::Idle };
    match opt_word(args, "deliver")? {
        None => Ok(legacy),
        Some(w) => Deliver::from_word(&w)
            .ok_or_else(|| format!("deliver must be idle, now or immediately, not {w:?}")),
    }
}

/// The most `expect_secs` takes (T-973): a day.
pub const MAX_EXPECT_SECS: u64 = 86_400;

/// `start_agent`'s and `ask_agent`'s `expect_secs` (T-973): absent or null
/// arms nothing; a whole number of seconds from 1 to a day, else refused.
fn expect_secs(args: &Value) -> Result<Option<u64>, String> {
    match args.get("expect_secs") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            v.as_u64().filter(|n| (1..=MAX_EXPECT_SECS).contains(n)).map(Some).ok_or_else(|| {
                format!("expect_secs is whole seconds, 1 to {MAX_EXPECT_SECS}, not {v}")
            })
        }
    }
}

/// An optional string argument, trimmed: absent, null or blank is `None`;
/// any other shape is an error the model can read. The keyed tools (T-411)
/// take their `key`, `before` and `seen` through this.
fn opt_word(args: &Value, name: &str) -> Result<Option<String>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
        Some(other) => Err(format!("{name} must be a string, not {other}")),
    }
}

/// A required string argument, trimmed and non-empty.
fn word(args: &Value, name: &str) -> Result<String, String> {
    opt_word(args, name)?.ok_or_else(|| format!("{name} is required"))
}

/// An optional string argument untrimmed, as given; `at` names where it
/// sits (`answers[n].`, or empty on the call).
fn opt_text(args: &Value, name: &str, at: &str) -> Result<Option<String>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(t)) => Ok(Some(t.clone())),
        Some(other) => Err(format!("{at}{name} must be a string, not {other}")),
    }
}

fn note_rev(value: &Value) -> Result<String, String> {
    let rev = value.as_str().unwrap_or_default();
    crate::board::validate_note_revision(rev)?;
    Ok(rev.into())
}

/// The `text` a tool carries, untrimmed: words typed on for an agent or a
/// note, as given.
fn text(args: &Value, tool: &str) -> Result<String, String> {
    args.get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("{tool} requires a text string"))
}

/// `index` and `text` as `answer_agent` takes them (T-569), on the call or
/// on one of its `answers` (T-571, where `at` names it): a whole number, and
/// words untrimmed, since they are typed into the dialog as given and the
/// daemon refuses a newline rather than mending one.
fn optional_size(args: &Value, key: &str) -> Result<Option<usize>, String> {
    args.get(key)
        .map(|v| {
            v.as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| format!("{key} must be a nonnegative integer"))
        })
        .transpose()
}

fn one_answer(args: &Value, at: &str) -> Result<(Option<usize>, Option<String>), String> {
    let index = match args.get("index") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .map(|i| i as usize)
                .ok_or_else(|| format!("{at}index must be a whole number, not {v}"))?,
        ),
    };
    Ok((index, opt_text(args, "text", at)?))
}

/// One of `answer_agent`'s `answers` (T-571): exactly one of `index`,
/// `indices` and `text`, and nothing else.
fn question_answer(item: &Value, n: usize) -> Result<crate::mesophon::QuestionAnswer, String> {
    use crate::mesophon::QuestionAnswer as Q;
    let at = format!("answers[{n}].");
    let Some(fields) = item.as_object() else {
        return Err(format!("answers[{n}] must be an object: {{index}}, {{indices}} or {{text}}"));
    };
    if let Some(other) = fields.keys().find(|k| !["index", "indices", "text"].contains(&k.as_str()))
    {
        return Err(format!("answers[{n}] has {other:?}; it takes index, indices or text"));
    }
    let (index, text) = one_answer(item, &at)?;
    let indices = match item.get("indices") {
        None | Some(Value::Null) => None,
        Some(Value::Array(list)) => Some(
            list.iter()
                .map(|v| {
                    v.as_u64()
                        .map(|i| i as usize)
                        .ok_or_else(|| format!("{at}indices must be whole numbers, not {v}"))
                })
                .collect::<Result<Vec<_>, String>>()?,
        ),
        Some(other) => return Err(format!("{at}indices must be an array, not {other}")),
    };
    match (index, indices, text) {
        (Some(index), None, None) => Ok(Q::Choice { index }),
        (None, Some(indices), None) => Ok(Q::Choices { indices }),
        (None, None, Some(text)) => Ok(Q::Text { text }),
        _ => Err(format!("answers[{n}] takes index, indices or text, exactly one")),
    }
}

/// Whether a call names a helper. A blank name is refused, never read as no
/// name: that call would reach the ticket's own agent.
fn names_helper(args: &Value) -> Result<bool, String> {
    match opt_text(args, "helper", "")? {
        None => Ok(false),
        Some(name) if name.trim().is_empty() => {
            Err("helper is blank: it is a helper's name, or left out for the ticket's own agent"
                .into())
        }
        Some(_) => Ok(true),
    }
}

/// `start_agent`, `ask_agent`, `sleep_agent` or `sample_agent` with `helper`
/// (T-2036). What a helper has no use for is refused by name, never dropped.
fn helper_call(tool: &str, args: &Value) -> Result<ToolCall, String> {
    let act = match tool {
        "start_agent" => {
            // `false` as well: a helper has no plan mode to be left out of.
            if args.get("plan").is_some_and(|v| !v.is_null()) {
                return Err("a helper is not started in plan mode: plan goes without helper".into());
            }
            if opt_word(args, "workspace")?.is_some() {
                return Err("a helper works in its ticket's own folder: workspace goes without \
                            helper"
                    .into());
            }
            HelperAct::Start {
                text: opt_text(args, "text", "")?.unwrap_or_default(),
                expect_secs: expect_secs(args)?,
            }
        }
        "ask_agent" => HelperAct::Ask {
            text: text(args, tool)?,
            plan: flag(args, "plan")?,
            deliver: deliver(args)?,
            expect_secs: expect_secs(args)?,
        },
        "sleep_agent" => HelperAct::Sleep,
        _ => HelperAct::Sample,
    };
    Ok(ToolCall::Helper {
        key: word(args, "key")?,
        helper: word(args, "helper")?,
        tier: opt_word(args, "tier")?,
        seen: match act {
            HelperAct::Sample => None,
            _ => Some(word(args, "seen")?),
        },
        act,
    })
}

/// Parse a `tools/call` into a `ToolCall`, or produce the message the agent
/// sees. Unknown tool names are a plain error: the model sometimes holds a
/// `tool_reference` for a tool that no longer exists.
pub fn parse_tool_call(name: &str, args: &Value) -> Result<ToolCall, String> {
    match name {
        "get_ticket" => {
            let (key, plan) = (opt_word(args, "key")?, flag(args, "plan")?);
            if plan && key.is_none() {
                return Err("plan reads another ticket's plan, with key".into());
            }
            Ok(ToolCall::GetTicket { key, plan, full: flag(args, "full")? })
        }
        "list_board" => Ok(ToolCall::ListBoard),
        "move_ticket" => {
            let to_column = args
                .get("to_column")
                .and_then(Value::as_str)
                .ok_or("move_ticket requires a to_column string")?
                .trim()
                .to_string();
            if to_column.is_empty() {
                return Err("to_column is empty".into());
            }
            Ok(ToolCall::MoveTicket {
                to_column,
                idempotency_key: args
                    .get("idempotency_key")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                key: opt_word(args, "key")?,
                before: opt_word(args, "before")?,
                seen: opt_word(args, "seen")?,
            })
        }
        "rename_ticket" => Ok(ToolCall::RenameTicket {
            key: word(args, "key")?,
            title: word(args, "title")?,
            seen: word(args, "seen")?,
        }),
        "set_workspace" => Ok(ToolCall::SetWorkspace {
            key: word(args, "key")?,
            workspace: word(args, "workspace")?,
            seen: word(args, "seen")?,
        }),
        "archive_ticket" => Ok(ToolCall::ArchiveTicket {
            key: word(args, "key")?,
            restore: match args.get("restore") {
                None | Some(Value::Null) => false,
                Some(v) => {
                    v.as_bool().ok_or_else(|| format!("restore must be a boolean, not {v}"))?
                }
            },
            seen: word(args, "seen")?,
        }),
        "start_agent" | "ask_agent" | "sleep_agent" | "sample_agent" if names_helper(args)? => {
            helper_call(name, args)
        }
        "ask_agent" | "sleep_agent" | "sample_agent" if opt_word(args, "tier")?.is_some() => {
            Err("tier says which helper: it goes with helper".into())
        }
        "start_agent" if opt_text(args, "text", "")?.is_some() => {
            Err("text goes with helper: an agent's first prompt is its ticket's title and \
                 description, and ask_agent sends it words"
                .into())
        }
        "start_agent" => Ok(ToolCall::StartAgent {
            key: word(args, "key")?,
            seen: word(args, "seen")?,
            plan: flag(args, "plan")?,
            tier: opt_word(args, "tier")?,
            workspace: word(args, "workspace")?,
            expect_secs: expect_secs(args)?,
        }),
        "sleep_agent" => {
            Ok(ToolCall::SleepAgent { key: word(args, "key")?, seen: word(args, "seen")? })
        }
        "merge_ticket" => {
            Ok(ToolCall::MergeTicket { key: word(args, "key")?, seen: word(args, "seen")? })
        }
        "sample_agent" => Ok(ToolCall::SampleAgent { key: word(args, "key")? }),
        "help" => Ok(ToolCall::Help { query: opt_word(args, "query")?.unwrap_or_default() }),
        "watch_ticket" => Ok(ToolCall::WatchTicket {
            key: word(args, "key")?,
            unwatch: flag(args, "unwatch")?,
            seen: word(args, "seen")?,
        }),
        "hold_ticket" => Ok(ToolCall::HoldTicket {
            key: word(args, "key")?,
            hold: match word(args, "action")?.as_str() {
                "hold" => true,
                "return" => false,
                other => return Err(format!("action must be hold or return, not {other:?}")),
            },
            seen: word(args, "seen")?,
        }),
        "propose_change" => Ok(ToolCall::ProposeChange {
            reason: word(args, "reason")?,
            why: opt_text(args, "why", "")?.unwrap_or_default(),
            changes: match args.get("changes") {
                Some(Value::Array(items)) => items.clone(),
                None | Some(Value::Null) => return Err("changes is required".into()),
                Some(other) => return Err(format!("changes must be an array, not {other}")),
            },
            seen: word(args, "seen")?,
            id: opt_word(args, "id")?,
        }),
        "ask_agent" => Ok(ToolCall::AskAgent {
            key: word(args, "key")?,
            text: text(args, "ask_agent")?,
            seen: word(args, "seen")?,
            plan: flag(args, "plan")?,
            deliver: deliver(args)?,
            expect_secs: expect_secs(args)?,
        }),
        "ask_board" => {
            Ok(ToolCall::AskBoard { board: word(args, "board")?, text: text(args, "ask_board")? })
        }
        "answer_assistant" => Ok(ToolCall::AnswerAssistant {
            reply: word(args, "reply")?,
            text: text(args, "answer_assistant")?,
        }),
        "answer_agent" => {
            let (index, text) = one_answer(args, "")?;
            let answers = match args.get("answers") {
                None | Some(Value::Null) => None,
                Some(Value::Array(items)) => Some(
                    items
                        .iter()
                        .enumerate()
                        .map(|(n, item)| question_answer(item, n))
                        .collect::<Result<Vec<_>, String>>()?,
                ),
                Some(other) => return Err(format!("answers must be an array, not {other}")),
            };
            match (&index, &text, &answers) {
                (None, None, None) => {
                    return Err("answer_agent needs index, text or answers".into())
                }
                (Some(_), None, None) | (None, Some(_), None) | (None, None, Some(_)) => {}
                _ => return Err("answer_agent takes index, text or answers, not two".into()),
            }
            Ok(ToolCall::AnswerAgent {
                key: word(args, "key")?,
                seen: word(args, "seen")?,
                request: word(args, "request")?,
                index,
                text,
                answers,
            })
        }
        "accept_plan" => Ok(ToolCall::AcceptPlan {
            key: word(args, "key")?,
            seen: word(args, "seen")?,
            request: word(args, "request")?,
            change: opt_text(args, "change", "")?,
        }),
        "deny_permission" => {
            // An argument of a decision's shape is refused, never dropped: a
            // call that meant to allow must not go through as anything.
            const TAKES: [&str; 4] = ["key", "seen", "request", "text"];
            let other =
                args.as_object().and_then(|a| a.keys().find(|k| !TAKES.contains(&k.as_str())));
            if let Some(other) = other {
                return Err(format!(
                    "deny_permission takes key, seen, request and text, not {other}; it only \
                     denies, and allowing a permission is the person's"
                ));
            }
            let text = text(args, "deny_permission")?;
            if text.trim().is_empty() {
                return Err("deny_permission needs text, the words the agent goes on with".into());
            }
            Ok(ToolCall::DenyPermission {
                key: word(args, "key")?,
                seen: word(args, "seen")?,
                request: word(args, "request")?,
                text,
            })
        }
        "read_attachment" => Ok(ToolCall::ReadAttachment {
            offset: optional_size(args, "offset")?,
            limit: optional_size(args, "limit")?,
            attachment: args
                .get("attachment")
                .and_then(Value::as_str)
                .ok_or("read_attachment requires an attachment id")?
                .parse()
                .map_err(|_| "not an attachment id")?,
            key: opt_word(args, "key")?,
        }),
        // A mod or a shim laid before T-2030 still lists these two.
        "read_shell" | "request_close_shell" => Err(SHELL_TOOLS_RETIRED.into()),
        "read_note" => Ok(ToolCall::ReadNote {
            with_rev: flag(args, "with_rev")?,
            note: note_id(args, true)?.ok_or("read_note requires a note id")?,
            key: opt_word(args, "key")?,
        }),
        "edit_note" => {
            let old = args["old_text"].as_str().ok_or("edit_note requires an old_text string")?;
            if old.is_empty() {
                return Err("old_text is empty".into());
            }
            Ok(ToolCall::EditNote {
                note: note_id(args, true)?.ok_or("edit_note requires a note id")?,
                rev: note_rev(&args["rev"])?,
                old_text: old.into(),
                new_text: args["new_text"]
                    .as_str()
                    .ok_or("edit_note requires a new_text string")?
                    .into(),
                key: opt_word(args, "key")?,
            })
        }
        "write_note" => {
            let text = text(args, "write_note")?;
            if let Some(rev) = args.get("rev") {
                return Ok(ToolCall::WriteNoteGuarded {
                    note: note_id(args, false)?.ok_or("rev requires an existing note id")?,
                    rev: note_rev(rev)?,
                    text,
                    key: opt_word(args, "key")?,
                });
            }
            Ok(ToolCall::WriteNote {
                note: note_id(args, false)?,
                text,
                key: opt_word(args, "key")?,
            })
        }
        "create_ticket" => {
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .ok_or("create_ticket requires a title string")?
                .trim()
                .to_string();
            if title.is_empty() {
                return Err("title is empty".into());
            }
            let word = |k: &str| {
                args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
            };
            // Absent is no tags; present must be an array of strings, so a
            // model that sends `"tags": "BUG"` reads why nothing was worn
            // instead of getting a bare card.
            let tags = match args.get("tags") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|v| v.as_str().ok_or("tags must be an array of strings"))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
                Some(_) => return Err("tags must be an array of strings".into()),
            };
            Ok(ToolCall::CreateTicket {
                title,
                column: word("column").map(str::to_string),
                // Untrimmed: markdown's leading whitespace can mean something.
                description: args
                    .get("description")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string),
                tags,
                idempotency_key: word("idempotency_key").map(str::to_string),
                tier: opt_word(args, "tier")?,
                workspace: opt_word(args, "workspace")?,
            })
        }
        "tag_ticket" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or("tag_ticket requires a name string")?
                .trim()
                .to_string();
            if name.is_empty() {
                return Err("name is empty".into());
            }
            // An out-of-range group is an error the model can read, not a
            // silent `None` that would turn "the one on axis 3" into "any".
            let group = match args.get("group") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_u64()
                        .filter(|g| (1..=10).contains(g))
                        .map(|g| g as u8)
                        .ok_or_else(|| format!("group must be 1-10, not {v}"))?,
                ),
            };
            let remove = match args.get("remove") {
                None | Some(Value::Null) => false,
                Some(v) => {
                    v.as_bool().ok_or_else(|| format!("remove must be a boolean, not {v}"))?
                }
            };
            Ok(ToolCall::TagTicket { name, group, remove, key: opt_word(args, "key")? })
        }
        "raise_hand" => {
            // A blank reason is an error the model can read, never a silent
            // success: a mark with no words is the thing this tool exists to
            // improve on, and the daemon would refuse it a moment later.
            let reason = args
                .get("reason")
                .and_then(Value::as_str)
                .ok_or("raise_hand requires a reason string")?
                .trim()
                .to_string();
            if reason.is_empty() {
                return Err("reason is empty".into());
            }
            // Detail and command are the ask's (T-1884): beside it, where
            // the schema has neither, nothing is raised.
            if let Some(key) = ["detail", "command"].into_iter().find(|k| args.get(*k).is_some()) {
                return Err(format!(
                    "{key} goes inside ask, beside its why; no hand was raised. Send the same \
                     call with ask.{key}"
                ));
            }
            if ["ask", "revision", "operation"].iter().any(|key| args.get(key).is_some()) {
                // An older agent's `forge_target` (T-1780) is dropped here, in
                // whatever shape it came: the old schema said only "object", so
                // the strict `ForgeTarget` (kept for saved tickets) must not
                // refuse a raise over a field nothing reads.
                let mut call = args.clone();
                // A hand's detail and a step's command (T-1884) ride the ask
                // in the schema and the edit on the wire: the strict
                // `AskSpec` an older daemon parses never meets them.
                let mut lifted = serde_json::Map::new();
                if let Some(ask) = call.get_mut("ask").and_then(Value::as_object_mut) {
                    ask.remove("forge_target");
                    for key in ["detail", "command"] {
                        match ask.remove(key) {
                            None | Some(Value::Null) => {}
                            Some(Value::String(words)) => {
                                lifted.insert(key.into(), Value::String(words));
                            }
                            Some(v) => return Err(format!("{key} must be a string, not {v}")),
                        }
                    }
                }
                if let Some(call) = call.as_object_mut() {
                    call.extend(lifted);
                }
                let edit = serde_json::from_value(call).map_err(|e| format!("invalid ask: {e}"))?;
                return Ok(ToolCall::TypedHand { reason, id: opt_word(args, "id")?, edit });
            }
            match args.get("id") {
                None | Some(Value::Null) => Ok(ToolCall::RaiseHand { reason }),
                Some(Value::String(id)) if !id.trim().is_empty() => {
                    Ok(ToolCall::ReplaceHand { id: id.trim().to_string(), reason })
                }
                Some(v) => Err(format!("id must be a hand's id string, not {v}")),
            }
        }
        "lower_hand" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .ok_or("lower_hand requires a hand's id string")?;
            if ["reason", "revision", "operation"].iter().any(|key| args.get(key).is_some()) {
                return Ok(ToolCall::WithdrawAsk {
                    id: id.into(),
                    revision: args["revision"]
                        .as_u64()
                        .ok_or("withdrawal needs the current revision")?,
                    reason: opt_word(args, "reason")?.ok_or("withdrawal needs what changed")?,
                    operation: serde_json::from_value(args["operation"].clone())
                        .map_err(|e| format!("invalid operation: {e}"))?,
                });
            }
            Ok(ToolCall::LowerHand { id: id.to_string() })
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

/// The `note` argument as an id. A malformed id is an error the model can
/// read, never a silent `None` that would turn "replace this note" into
/// "create another".
fn note_id(args: &Value, required: bool) -> Result<Option<ulid::Ulid>, String> {
    match args.get("note").and_then(Value::as_str).map(str::trim) {
        None | Some("") if !required => Ok(None),
        None | Some("") => Err("note id is empty".into()),
        Some(s) => s.parse::<ulid::Ulid>().map(Some).map_err(|_| format!("not a note id: {s}")),
    }
}

// ------------------------------------------------------------- the tier

/// May a `Principal::Agent` ask for this command?
///
/// The match is **exhaustive with no `_` arm on purpose**. Adding a command to
/// the wire protocol will not compile until someone comes here and decides,
/// deliberately, whether an agent may call it. That is the whole enforcement
/// mechanism for D10's never-tier: it is not a list somebody has to remember to
/// update, it is a compile error.
pub fn agent_allows(cmd: &Command) -> bool {
    match cmd {
        // The tier. Nineteen tools, twenty commands (`get_ticket` with a
        // key is its own command on the wire).
        Command::AgentGetTicket { .. }
        | Command::AgentListBoard
        | Command::AgentMoveTicket { .. }
        // The crown's road (T-411): the keyed read and the three keyed
        // writers. Admitted HERE for every agent — the crown is not a tier,
        // it is a binding the daemon checks on every call against
        // `Board::crown`, and an uncrowned caller reads a refusal that says
        // how a person grants one. What stays out is deciding who wears it.
        | Command::AgentReadTicket { .. }
        | Command::AgentRenameTicket { .. }
        | Command::AgentSetWorkspace { .. }
        // The crown's archive sits behind one more gate (T-590): the board's
        // `crown_archives`, a person's opt-in, off by default and judged by
        // the daemon at each call. Admitted here so a refusal names the row.
        | Command::AgentArchiveTicket { .. }
        // The crown's start (T-412): an ASK to spawn, judged by the daemon
        // against the spawn budget and the seat rule. `SpawnSession` itself
        // stays below, in the never-tier — no agent names a kind, a prompt
        // or a session id.
        | Command::AgentStartTicket { .. }
        // The crown's sleep (T-539): `x` on an agent the crown started, the
        // one reversible stop. `KillSession` and `SleepSession` themselves
        // stay below — no agent names a session id, and a person's agent is
        // parked by nobody but the person.
        | Command::AgentSleepTicket { .. }
        // The four of them for a ticket's helper (T-2036), each judged as
        // its own is: the crown alone, and only a helper it started.
        | Command::AgentHelper { .. }
        // The crown's merge (T-613): the ff-only road a person's `m` and the
        // train take, for the branches the train will not land, judged by
        // the daemon against the branch's state. No agent names a ticket id.
        | Command::AgentMergeTicket { .. }
        // The crown's watch (T-712): the board's own wake, asked for on a
        // ticket the crown did not start, behind the board's
        // `crown_watches` — judged by the daemon at each call, admitted here
        // so a refusal names the row. Nothing reaches the watched agent.
        | Command::AgentWatchTicket { .. }
        // The crown's sample (T-973): a read of an agent the crown started,
        // judged by the daemon through `Action::SampleAgent`, which only the
        // crown passes, and behind the board's `crown_samples` — admitted
        // here so a refusal names the row. Nothing reaches the agent.
        | Command::AgentSampleTicket { .. }
        // The crown's train hold (T-919): `t` on another ticket, judged by
        // the daemon through `Action::HoldFromTrain`, which only the crown
        // passes. The command is admitted
        // here so an uncrowned caller reads how a person grants the crown.
        // `SetManualMerge` itself stays below: no agent names a ticket id,
        // and a worker never decides whether its own branch lands.
        | Command::AgentHoldTicket { .. }
        // The crown's proposed setup change (T-1573): judged by the daemon
        // through `Action::ProposeSetup`, which only the crown passes, and
        // behind the board's `crown_proposes` — admitted here so a refusal
        // names the row. It writes nothing but the proposal; the person's
        // Apply, Reject and skips stay below.
        | Command::AgentProposeChange { .. }
        // The crown's ask (T-413): words HELD on another ticket's card until
        // a person sends them. `PromptSession` itself stays below: the
        // person's send is the road, and there is no other.
        | Command::AgentAskTicket { .. }
        // The crown's ask to another board's crown (T-733), judged by the
        // daemon against the person's links on both boards: the words land
        // on that crown's card by the queue, as the crown's own asks do.
        // `PeerAsk`, the daemon-to-daemon carrier, stays below.
        | Command::AgentAskBoard { .. }
        // The crown's answer to a connected assistant (T-2062): judged by
        // the daemon against the handle it gave the ask it handed this
        // session, and against that assistant's grant as it stands.
        | Command::AgentAnswerAssistant { .. }
        // The crown's answer (T-569): one key walk into a dialog an agent
        // the crown started stopped on, judged by the daemon against the agent's provenance and the
        // dialog's shape. `PromptSession` stays below.
        | Command::AgentAnswerTicket { .. }
        // The crown's plan accept (T-582): the board's own Enter on a plan
        // dialog an agent the crown started stopped on, behind the same
        // provenance as the answer. `PromptSession` stays below.
        | Command::AgentAcceptPlan { .. }
        // The crown's plan sent back with words (T-943): `accept_plan`'s
        // `change`, the same gates, its own command so an older daemon
        // refuses it rather than accept the plan.
        | Command::AgentRevisePlan { .. }
        // The crown's refusal of a permission (T-2083), behind the same
        // provenance. It can carry no allow, and every command that can stays
        // below.
        | Command::AgentDenyPermission { .. }
        // T1 ANNOTATE: notes on the caller's OWN ticket. Unlike a tag, a
        // note is what D10 enumerated a tier for, and it is the one channel
        // through which the ticket's description reaches the agent without
        // a token entering its conversation. A `key` on a write is the
        // crown's road (T-411, T-609): the daemon's `crown_target` refuses
        // it for every caller not wearing the crown. A `key` on a note or
        // attachment read is every agent's (T-1089, `read_target`).
        | Command::AgentReadAttachment { .. }
        | Command::AgentReadNote { .. }
        | Command::AgentWriteNote { .. }
        | Command::AgentWriteNoteGuarded { .. }
        | Command::AgentEditNote { .. }
        // Minting a ticket. It is a MUTATE on a column, not on the board
        // (`authorize` draws that line): the registry, the column list and
        // every existing card are untouched, one card is appended, and the
        // human sees it where every new ticket lands. Deleting, renaming or
        // archiving what was made stays out — nothing an agent files can be
        // unfiled by an agent.
        | Command::AgentCreateTicket { .. }
        // Wearing a tag the board already has. A MUTATE on the caller's own
        // ticket and on nothing else: the registry — the vocabulary, the axes,
        // the colours — is never written on this path, which is what keeps
        // `SetTag` below in the never-tier while this is in. See there.
        | Command::AgentTagTicket { .. }
        // Asking for a person on the caller's own ticket (T-107). A MUTATE on
        // that ticket and nothing else, and the only channel an agent has
        // into the loud register — one card, its own. What it CANNOT do is
        // take the mark off: a hand is lowered by the person it was raised
        // for (`LowerHand`, below), which is what keeps `!N` a number the
        // user can trust.
        | Command::AgentRaiseHand { .. }
        // Phase 1: the current raise, its replacement by id, and withdrawing
        // one of the caller's own open hands. Only its own: the writer binds
        // every id to the session that raised it.
        | Command::AgentHand { .. }
        // The same raise with its detail or a step's command (T-1884).
        | Command::AgentHandDetail { .. }
        | Command::AgentLowerHand { .. } => true,
        // The mod's bridge (T-574), not a tool: `mesimon mod-bridge`, which
        // the mod mesimon laid spawns inside the session, polling for the
        // frames the daemon addressed to that session. It reads nothing of
        // the board and moves nothing; the session comes from the
        // principal, like every command here, so it cannot poll another's.
        Command::ModNext { .. } => true,
        // Asking a session's mod for a pong is a person's diagnostic. An
        // agent pinging mods would be addressing other sessions by id.
        Command::ModPing { .. } => false,

        // Everything below is the never-tier. An agent may not spawn or kill a
        // session, delete or archive or rename a ticket, change a workspace,
        // merge a branch by id, read a diff, take the focus token, or stop the
        // daemon — and there is no tool that would let it try. The crown's
        // keyed forms above are the named exceptions, each judged by the
        // daemon on every call.
        //
        // The six human tag commands (T-83) stay out, even now that
        // `AgentTagTicket` is in. Five of them mutate the REGISTRY, which is
        // board-wide state: `ForgetTag` strips a tag from every ticket
        // wearing it, `RenameTag` rewrites it everywhere, `MoveTag` changes
        // what an axis means, and all of that is precisely the "an agent
        // cannot change the board itself" rule `authorize` states. `SetTag`
        // carries a ticket id AND registers on the fly — using a name is what
        // creates it — so an agent holding it could put a word of its own in
        // the user's picker forever. The agent form above is the same wear/
        // unwear bound to the caller's ticket, with the registry read and
        // never written.
        Command::SetTag { .. }
        | Command::ForgetTag { .. }
        | Command::RegisterTag { .. }
        | Command::RenameTag { .. }
        | Command::SetTagColor { .. }
        | Command::MoveTag { .. }
        // Linking boards is a person's say-so (T-733), and the peer carrier
        // is another daemon's, never a session's: an agent that could send
        // `PeerAsk` would be claiming to be a board.
        | Command::LinkBoard { .. }
        | Command::UnlinkBoard { .. }
        | Command::PeerAsk { .. }
        | Command::SettlePeerAsk { .. }
        | Command::Hello { .. }
        | Command::Snapshot
        | Command::Subscribe
        | Command::CreateTicket { .. }
        | Command::ImportTicket { .. }
        // Board sharing is the person's: who to sign in as, what to share
        // with whom, who to let in and who to remove (T-215).
        | Command::Mesophon { .. }
        | Command::TeamSignIn { .. }
        | Command::TeamSignOut
        | Command::RedeemCode { .. }
        | Command::ShareBoard { .. }
        | Command::UnshareBoard
        | Command::MintInvite { .. }
        | Command::RevokeMember { .. }
        | Command::JoinBoard { .. }
        | Command::LeaveBoard
        | Command::TeamRefresh
        // The person's own computers (T-1612): an agent that could link one
        // would be adding a machine to the seat.
        | Command::TeamMintLink
        | Command::TeamClaimLink { .. }
        | Command::TeamConfirmLink { .. }
        | Command::TeamReleaseSeatDevice { .. }
        | Command::SpawnSessionTakeover { .. }
        | Command::DuplicateTicket { .. }
        | Command::DuplicateTicketWithOptions { .. }
        | Command::RenameTicket { .. }
        | Command::DeleteTicket { .. }
        | Command::SetWorkspace { .. }
        | Command::MergeTicket { .. }
        | Command::MergeToAgent { .. }
        // Typing into another agent's input box is the purest form of the
        // thing D10's never-tier exists to stop: one session steering
        // another's turn, with no human in between. The command carries a
        // ticket id, so an agent could not even address its own without
        // guessing one — and it must not address its own either.
        | Command::PromptSession { .. }
        | Command::PromptSessionBound { .. }
        // N input boxes at once (T-378): the same thing, a column wide.
        | Command::PromptColumn { .. }
        | Command::TakeQueuedAsk { .. }
        | Command::ConfirmQueuedAsk { .. }
        | Command::SendQueuedAsk { .. }
        | Command::DropQueuedAsk { .. }
        | Command::SetAutomation { .. }
        // The same delivery with mesimon's words: still one session's turn
        // being steered, still a human's gesture only.
        | Command::NoteToAgent { .. }
        // The local forms carry a ticket id; the agent forms above are the
        // same operations bound to the session's own ticket.
        | Command::ReadAttachment { .. }
        | Command::DiscardAttachmentUploads { .. }
        | Command::UploadAttachment { .. }
        | Command::SaveNoteWithAttachments { .. }
        | Command::CreateTicketWithNote { .. }
        | Command::ReadNote { .. }
        | Command::ReadCrownDoc { .. }
        | Command::ReadNotes { .. }
        | Command::TicketCostHistory { .. }
        | Command::TicketCostWindows { .. }
        | Command::TicketSessions { .. }
        | Command::ArrivalWait { .. }
        | Command::ArchivedTickets
        | Command::ResolveTicketKeys { .. }
        | Command::ReadPrPreview { .. }
        | Command::WriteNote { .. }
        | Command::CreateCrownDoc { .. }
        | Command::WriteCrownDoc { .. }
        | Command::RestoreTicket { .. }
        | Command::ArchiveTicket { .. }
        | Command::UnarchiveTicket { .. }
        // A snooze is an archive with a deadline, and a woke mark is the
        // user's to clear: both are the person's gestures.
        | Command::SnoozeTicket { .. }
        | Command::SeenTicket { .. }
        // The other half of `AgentRaiseHand`. An agent that could lower its
        // own hand could raise one on every turn and take it down before
        // anybody looked; more simply, being answered is not something the
        // asker gets to declare.
        | Command::LowerHand { .. }
        // The person's lower of one selected hand (phase 1): an asker
        // withdraws through `AgentLowerHand`, never this.
        | Command::RetryPromptDelivery {..} | Command::RetryHandDelivery { .. } | Command::SendHandAnswers { .. } | Command::CancelUndeliveredHandAnswers { .. } | Command::ResendHandAnswers { .. } | Command::LowerHandById { .. }
        // A crown's proposal is the person's to skip, apply or reject, at
        // this machine (T-1573): a crown that could apply its own proposal
        // would be writing its own instructions. The switch is the person's
        // as every crown switch, and the body is read by the person's screen.
        | Command::SetProposalSkips { .. }
        | Command::ApplyProposal { .. }
        | Command::RejectProposal { .. }
        | Command::DismissProposal { .. }
        | Command::UndoProposal { .. }
        | Command::ReadProposal { .. }
        // A hand's detail is the person's (T-1884): no agent reads it back.
        | Command::ReadHandText { .. }
        | Command::SetCrownProposes { .. }
        // Picked up at the desk is a person opening the page (T-497): an
        // agent's own start already says it started.
        | Command::OpenedTicket { .. }
        // Whether a branch lands on its own is the person's call, never the
        // agent's whose branch it is.
        | Command::SetManualMerge { .. }
        // It lifts a merge gate (T-2055): the person's alone, never a crown's.
        | Command::SetPrAside { .. }
        // Who wears the crown (T-411) is the person's call and nobody
        // else's: an agent that could crown itself, or a friend, would be
        // writing its own tier — the one thing this match exists to stop.
        | Command::CrownTicket { .. }
        | Command::Uncrown
        | Command::NewCrown
        | Command::ArchiveAll
        // The environment every future pane gets, board-wide and shared by
        // every session. An agent asking to re-read the user's rc files would
        // be running the user's shell on its own say-so.
        | Command::ReloadShellEnv { .. }
        // The private tmux server's restart parks every session on the
        // board, the agent's own included (T-690): a person's gesture,
        // never a tool's.
        | Command::RestartServer
        // The network and the repo's remote-tracking refs, on an agent's
        // say-so: never. The board shows an agent nothing of the fetch either.
        | Command::GitFetch
        // The tool surface itself. An agent that could switch its own tools
        // off — or back on for a board whose user took them away — would be
        // deciding its own tier, which is the one thing this match exists to
        // stop. It cannot see the flag either: no tool reports it.
        | Command::SetMcpTools { .. }
        | Command::SetAgentProvider { .. }
        // Agent tiers (T-443): which model an agent runs on is money and
        // capability, the person's to choose — an agent that could pick its
        // own tier, or define one, would be writing its own budget.
        | Command::SetTicketTier { .. }
        | Command::SetSessionTier { .. }
        | Command::SaveTier { .. }
        | Command::DeleteTier { .. }
        | Command::MoveTier { .. }
        | Command::SetDefaultTier { .. }
        | Command::RefreshAgyModels
        // A helper's prompt is the person's words to an agent (T-2039): the
        // crown proposes one, and only their Approve writes it.
        | Command::SaveHelper { .. }
        | Command::DeleteHelper { .. }
        | Command::SetCrownBudget { .. }
        // T-810: who merges a branch, the train or the forge, is the
        // team's workflow; an agent choosing it chooses its own merger.
        | Command::SetMergeInto { .. }
        | Command::PromoteMain
        // T-816: Setup is the person choosing every one of these at once.
        | Command::ApplySetup { .. }
        // T-1532: importing another board's structure writes every one of
        // these at once, and its columns' agent rules too.
        | Command::ApplySetupLike { .. }
        | Command::ImportBoard { .. }
        | Command::SetBoardWorkspace { .. }
        // T-2134: what the person has read is theirs to say.
        | Command::AckSharedFolder
        // T-590: the crown taking a card off the board is the person's
        // gesture handed over. Only the person may hand it over.
        | Command::SetCrownArchives { .. }
        // T-712: the crown spending its turns on a person's tickets is the
        // person's to allow, per board.
        | Command::SetCrownWatches { .. }
        // T-969: what the crown reads of a session and of a ticket's
        // spend is the person's to allow, per board.
        | Command::SetCrownContext { .. }
        | Command::SetCrownCost { .. }
        // T-973: the crown reading a worker's pane and transcript tail is
        // the person's to allow, per board.
        | Command::SetCrownSamples { .. }
        // T-859: whose pull requests a ticket carries is the team's
        // workflow, as the merge setting is.
        | Command::SetReviewedPrs { .. }
        // Where the status line sits over the user's own panes: chrome, and
        // theirs. An agent moving it would be redecorating a screen it is
        // not looking at.
        | Command::SetStatusLine { .. }
        // The person's theme, for their phone: their screen, never an agent's.
        | Command::SetWornTheme { .. }
        // A quota probe launches the user's own CLI under their sign-in
        // (T-327): the person's board asks for it, never an agent.
        | Command::SetUsageWants { .. }
        | Command::RefreshUsage { .. }
        // A warning's re-check is the same kind of launch (T-2177).
        | Command::RecheckWarning { .. }
        // Writes a file the user tracks in git, and stamps a board-wide
        // "never ask again". The dialog that shows the bytes is a person's;
        // this is not a road an agent gets a share of.
        | Command::SetSystemPrompt { .. }
        | Command::IgnoreBriefOffer
        // Where an agent's own `create_ticket` lands by default (T-279): an
        // agent choosing where its cards go would be choosing what the user
        // sees first. It names a column per call instead, in the open.
        | Command::SetFollowUpMode { .. }
        | Command::SetDefaultColumn { .. }
        // The sentences mesimon types into an agent's box (T-353). An agent
        // that could rewrite the rebase ask would be writing the prompt that
        // starts its own next turn — the one thing this tier exists to keep
        // in the user's hands.
        | Command::SetAgentPrompt { .. }
        | Command::SetBackgroundTaskNotice { .. }
        // The column lifecycle (T-117): a tier that could add a column,
        // rename its own, or rewrite its own column's `agent_tools` would be
        // writing its own tier.
        | Command::AddColumn { .. }
        | Command::RenameColumn { .. }
        | Command::DeleteColumn { .. }
        | Command::ReorderColumn { .. }
        | Command::SetColumnSettings { .. }
        | Command::SortColumn { .. }
        | Command::MoveTicket { .. }
        | Command::ResolveSetup { .. }
        | Command::SpawnSession { .. }
        | Command::StartHelper { .. }
        | Command::KillSession { .. }
        | Command::RescanExternal
        | Command::AttachExternal { .. }
        | Command::ResumeExternal { .. }
        | Command::ResumeSession { .. }
        | Command::SleepSession { .. }
        | Command::SleepSessionChecked { .. }
        | Command::WakeSession { .. }
        | Command::ReclaimAll
        | Command::FocusStart { .. }
        | Command::FocusEnd { .. }
        | Command::OpenTerminal { .. }
        | Command::TerminalEnd
        | Command::GateStatus
        | Command::GatePassed
        | Command::Shutdown
        | Command::ShutdownParking { .. }
        | Command::DiffList { .. }
        | Command::DiffFile { .. }
        // A pane's contents are the session itself. `authorize` already
        // denies an agent `Resource::Session` at every action, and this is
        // the same rule stated where a new command has to walk past it.
        | Command::PaneTail { .. }
        | Command::TerminalTail { .. }
        // The terminal is the person's own shell: no agent reads it or
        // ends it.
        | Command::ShellCapture { .. }
        | Command::TerminalCapture { .. }
        | Command::CloseTerminal { .. }
        // Retired (T-2030): `mcpcompat` words the refusal before this.
        | Command::AgentReadShell { .. }
        | Command::AgentRequestCloseShell { .. }
        // Who is sitting at the user's terminal, and how recently they
        // touched it (T-299). A session read by the same rule as the line
        // above, and a fact about the PERSON besides — the notification
        // thread is the only caller it was built for.
        | Command::FocusQuiet
        // Only the connected local TUI can report the person's activity.
        | Command::BoardPresence { .. }
        // A dialog's Enter is a person's answer (T-844): the board and a
        // paired phone press it for a person who asked, never an agent.
        | Command::AcceptTrust { .. } | Command::ReviewPlan { .. } => false,
    }
}

/// The tier each tool needs (T-117): a column's `agent_tools` says how far
/// up this ladder a claude on a ticket there may reach. `Read` is the three
/// that look, `Annotate` adds the three that write on the caller's own ticket
/// — a note, a tag, a raised hand — `Full` the two that touch the board: a
/// move, a new card. `None` is a
/// command no tier ever admits, which `agent_allows` refuses first anyway.
pub fn tier_needed_by(cmd: &Command) -> Option<AgentTools> {
    Some(match cmd {
        Command::AgentGetTicket { .. }
        | Command::AgentReadTicket { .. }
        | Command::AgentListBoard
        | Command::AgentReadNote { .. }
        | Command::AgentSampleTicket { .. }
        | Command::AgentHelper { act: HelperAct::Sample, .. }
        | Command::AgentReadAttachment { .. } => AgentTools::Read,
        Command::AgentWriteNote { .. }
        | Command::AgentWriteNoteGuarded { .. }
        | Command::AgentEditNote { .. }
        | Command::AgentTagTicket { .. }
        | Command::AgentRaiseHand { .. }
        | Command::AgentHand { .. }
        | Command::AgentHandDetail { .. }
        | Command::AgentLowerHand { .. } => AgentTools::Annotate,
        // The crown's three writers (T-411) sit on the top rung beside the
        // move: a column that narrowed its agents below `full` narrows the
        // crown with them.
        Command::AgentMoveTicket { .. }
        | Command::AgentCreateTicket { .. }
        | Command::AgentRenameTicket { .. }
        | Command::AgentSetWorkspace { .. }
        | Command::AgentArchiveTicket { .. }
        | Command::AgentStartTicket { .. }
        | Command::AgentSleepTicket { .. }
        | Command::AgentHelper { .. }
        | Command::AgentMergeTicket { .. }
        | Command::AgentWatchTicket { .. }
        | Command::AgentHoldTicket { .. }
        | Command::AgentProposeChange { .. }
        | Command::AgentAskTicket { .. }
        | Command::AgentAskBoard { .. }
        | Command::AgentAnswerAssistant { .. }
        | Command::AgentAnswerTicket { .. }
        | Command::AgentAcceptPlan { .. }
        | Command::AgentRevisePlan { .. }
        | Command::AgentDenyPermission { .. } => AgentTools::Full,
        _ => return None,
    })
}

/// The same table by tool NAME, for the shim's `tools/list`.
pub fn tier_needed_by_tool(name: &str) -> Option<AgentTools> {
    Some(match name {
        "get_ticket" | "list_board" | "read_note" | "read_attachment" | "sample_agent" | "help" => {
            AgentTools::Read
        }
        "write_note" | "edit_note" | "tag_ticket" | "raise_hand" | "lower_hand" => {
            AgentTools::Annotate
        }
        "move_ticket" | "create_ticket" | "rename_ticket" | "set_workspace" | "archive_ticket"
        | "start_agent" | "sleep_agent" | "merge_ticket" | "watch_ticket" | "hold_ticket"
        | "propose_change" | "ask_agent" | "ask_board" | "answer_assistant" | "answer_agent"
        | "accept_plan" | "deny_permission" => AgentTools::Full,
        _ => return None,
    })
}

/// Whether `tier` admits `cmd`. `Off` admits nothing.
pub fn tier_admits(tier: AgentTools, cmd: &Command) -> bool {
    tier_needed_by(cmd).is_some_and(|need| tier >= need)
}

/// The tools of a ticket's helper (T-2033), whatever its column's rung short
/// of `Off`: it reads the board and what is attached to it, keeps its own notes
/// and raises its own hand.
/// Everything that acts on the ticket or the board is the primary's.
pub const HELPER_TOOLS: [&str; 8] = [
    "get_ticket",
    "list_board",
    "read_note",
    "read_attachment",
    "write_note",
    "edit_note",
    "raise_hand",
    "lower_hand",
];

/// Whether a helper may send `cmd` at all: `HELPER_TOOLS` by command. Whose
/// note a write may touch is the daemon's to judge.
pub fn helper_admits(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::AgentGetTicket { .. }
            | Command::AgentReadTicket { .. }
            | Command::AgentListBoard
            | Command::AgentReadNote { .. }
            | Command::AgentReadAttachment { .. }
            | Command::AgentWriteNote { .. }
            | Command::AgentWriteNoteGuarded { .. }
            | Command::AgentEditNote { .. }
            | Command::AgentRaiseHand { .. }
            | Command::AgentHand { .. }
            | Command::AgentHandDetail { .. }
            | Command::AgentLowerHand { .. }
    )
}

/// The tools one session is listed and admitted: its column's rung, or a
/// helper's own set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolSet {
    Tier(AgentTools),
    Helper,
}

impl From<AgentTools> for ToolSet {
    fn from(tier: AgentTools) -> Self {
        Self::Tier(tier)
    }
}

impl ToolSet {
    /// A session's set in a column at `tier`. `Off` is off for a helper too.
    pub fn of(tier: AgentTools, helper: bool) -> Self {
        if helper && tier != AgentTools::Off {
            Self::Helper
        } else {
            Self::Tier(tier)
        }
    }

    pub fn is_off(self) -> bool {
        self == Self::Tier(AgentTools::Off)
    }

    /// The word on the shim's argv and in the mod's environment.
    pub fn word(self) -> &'static str {
        match self {
            Self::Tier(tier) => tier.word(),
            Self::Helper => "helper",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        if s == Self::Helper.word() {
            return Some(Self::Helper);
        }
        AgentTools::parse(s).map(Self::Tier)
    }

    pub fn admits(self, cmd: &Command) -> bool {
        match self {
            Self::Tier(tier) => tier_admits(tier, cmd),
            Self::Helper => helper_admits(cmd),
        }
    }

    /// `admits`, by tool name.
    pub fn lists(self, name: &str) -> bool {
        match self {
            Self::Tier(tier) => tier_needed_by_tool(name).is_some_and(|need| tier >= need),
            Self::Helper => HELPER_TOOLS.contains(&name),
        }
    }
}

/// The read-tier tools `tier` admits, spelled as Claude Code's
/// `mcp__<server>__<tool>` permission names — the `--allowedTools` value a
/// spawn carries (T-362). Measured on Claude Code 2.1.270: default and auto
/// mode prompt for every MCP tool without an allow rule and ignore the MCP
/// `readOnlyHint`; plan mode ignores allow rules and admits exactly the tools
/// whose `annotations.readOnlyHint` is true, refusing the rest outright. So
/// the read rung carries both — this flag for default mode, the annotation
/// in `tools()` for plan mode — and `read_rung_is_hinted_read_only` keeps
/// the two lists the same one. Writers are never here: `write_note` or
/// `move_ticket` still prompt wherever the mode prompts. Empty at `Off`, so
/// the flag is omitted.
pub fn allowed_tool_names(set: impl Into<ToolSet>) -> Vec<String> {
    tools_for(set)
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|name| tier_needed_by_tool(name) == Some(AgentTools::Read))
        .map(|name| format!("mcp__{SERVER_NAME}__{name}"))
        .collect()
}

/// `tools()` narrowed to what `tier` admits — what the shim lists, so a
/// session in a `read` column is never shown a `move_ticket` it would be
/// refused. `Full` is `tools()` whole.
pub fn tools_for(set: impl Into<ToolSet>) -> Vec<Value> {
    let set = set.into();
    tools().into_iter().filter(|t| t["name"].as_str().is_some_and(|n| set.lists(n))).collect()
}

/// What the mod registers for `tier` by `$.tool.register` on the mod road
/// (T-577): each tool `tools_for` lists, by the same name, description and
/// input schema, and nothing else. `annotations` stay behind: `$.tool.register`
/// takes none, and the one there (`readOnlyHint`) was plan mode's admission
/// rule for an MCP tool, which a registered tool does not go through (T-573
/// row 7: no permission check runs for it in any mode). The model calls each
/// as `mcp__<plugin>__<name>`, and the plugin is named `mesimon` like the
/// shim's server, so the names it reads do not change.
pub fn registered_for(set: impl Into<ToolSet>) -> Vec<Value> {
    tools_for(set)
        .into_iter()
        .map(|t| {
            json!({
                "name": t["name"],
                "description": t["description"],
                "inputSchema": t["inputSchema"],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_summary_bounds_titles_without_losing_progress_or_crowding_out_open_work() {
        use crate::summary::Subtasks;

        let mut board = crate::board::Board::with_default_columns();
        let mut body = String::from("# Summary\n");
        let count = SUMMARY_TITLE_BYTES / CHILD_TITLE_BYTES + 5;
        for n in 0..=count {
            let key = format!("T-{n}");
            board.tickets.push(
                serde_json::from_value(json!({
                    "id":ulid::Ulid::new(), "short_key":key, "title":"🦀".repeat(100),
                    "column":if n == count { "TODO" } else { "DONE" },
                    "order":"a", "created_at":"@0"
                }))
                .unwrap(),
            );
            if n != 0 {
                body.push_str(&format!("- [ ] {key}\n"));
            }
        }
        let notes = std::iter::once((ulid::Ulid::new(), body));
        let rows = agent_summary(&board, &board.tickets[0], Subtasks::On, notes).rows;
        assert_eq!(rows.len(), count);
        assert!(rows[..count - 1].iter().all(|r| r.done));
        assert!(rows.iter().all(|r| r.child_state.as_deref() == Some("live")));
        let last = rows.last().unwrap();
        assert!(!last.done);
        assert!(last.child_title.as_ref().unwrap().ends_with('…'));
        let mut total = 0;
        for title in rows.iter().filter_map(|row| row.child_title.as_ref()) {
            assert!(title.len() <= CHILD_TITLE_BYTES);
            total += title.len();
        }
        assert!(total <= SUMMARY_TITLE_BYTES);
    }

    #[test]
    fn agent_summary_old_rows_round_trip_without_new_fields() {
        let old = json!({"note":ulid::Ulid::new(), "text":"T-12", "done":false});
        let row: crate::command::AgentSummaryRow = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(row).unwrap(), old);
    }

    /// T-577: the mod registers exactly what the shim lists, tier by tier,
    /// word for word; only the annotation the shim carried for plan mode is
    /// left behind.
    #[test]
    fn the_registered_set_is_tools_for_the_tier() {
        for tier in [AgentTools::Off, AgentTools::Read, AgentTools::Annotate, AgentTools::Full] {
            let listed = tools_for(tier);
            let registered = registered_for(tier);
            assert_eq!(listed.len(), registered.len(), "{tier:?}");
            for (l, r) in listed.iter().zip(&registered) {
                assert_eq!(r.as_object().unwrap().len(), 3, "{r}");
                for key in ["name", "description", "inputSchema"] {
                    assert_eq!(l[key], r[key], "{tier:?} {key}");
                    assert!(!r[key].is_null(), "{key}");
                }
            }
        }
    }

    /// T-2033: a helper is listed and admitted its eight, by name and by
    /// command alike, on every rung but `Off`.
    #[test]
    fn a_helper_has_its_own_set_on_every_rung_but_off() {
        for tier in [AgentTools::Read, AgentTools::Annotate, AgentTools::Full] {
            assert_eq!(ToolSet::of(tier, true), ToolSet::Helper, "{tier:?}");
            assert_eq!(ToolSet::of(tier, false), ToolSet::Tier(tier));
        }
        let off = ToolSet::of(AgentTools::Off, true);
        assert!(off.is_off() && tools_for(off).is_empty() && !off.admits(&Command::AgentListBoard));
        for set in [ToolSet::Helper, ToolSet::Tier(AgentTools::Read), off] {
            assert_eq!(ToolSet::parse(set.word()), Some(set));
        }
        let mut listed: Vec<String> =
            tools_for(ToolSet::Helper).iter().map(|t| t["name"].as_str().unwrap().into()).collect();
        listed.sort();
        let mut want = HELPER_TOOLS.map(String::from).to_vec();
        want.sort();
        assert_eq!(listed, want);
        assert_eq!(
            allowed_tool_names(ToolSet::Helper),
            [
                "mcp__mesimon__get_ticket",
                "mcp__mesimon__list_board",
                "mcp__mesimon__read_note",
                "mcp__mesimon__read_attachment"
            ]
        );
    }

    /// The tier table (T-117): every tool sits on exactly one rung, `Off`
    /// lists and admits nothing, and each rung admits by name exactly what
    /// it admits by command.
    #[test]
    fn the_tier_table_covers_every_tool_once() {
        let names = |tier| -> Vec<String> {
            tools_for(tier).iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
        };
        assert!(names(AgentTools::Off).is_empty());
        assert_eq!(
            names(AgentTools::Read),
            ["get_ticket", "list_board", "read_note", "read_attachment", "sample_agent", "help"]
        );
        assert_eq!(
            names(AgentTools::Annotate),
            [
                "get_ticket",
                "list_board",
                "read_note",
                "read_attachment",
                "write_note",
                "edit_note",
                "tag_ticket",
                "raise_hand",
                "lower_hand",
                "sample_agent",
                "help"
            ]
        );
        assert_eq!(tools_for(AgentTools::Full).len(), tools().len(), "full is everything");
        for t in tools() {
            let name = t["name"].as_str().unwrap();
            assert!(tier_needed_by_tool(name).is_some(), "{name} is on no rung");
        }
        assert_eq!(tier_needed_by_tool("nope"), None);
        // By name and by command agree, for every command an agent may send.
        let calls = [
            (Command::AgentGetTicket { full: false }, "get_ticket"),
            // `get_ticket` with a key is its own command on the wire (T-411)
            // and sits on the same rung as the tool it rides.
            (
                Command::AgentReadTicket { key: "T-1".into(), full: false, plan: false },
                "get_ticket",
            ),
            (Command::AgentListBoard, "list_board"),
            (Command::AgentReadNote { note: ulid::Ulid::nil(), key: None }, "read_note"),
            (
                Command::AgentReadAttachment {
                    attachment: ulid::Ulid::nil(),
                    key: None,
                    offset: None,
                    limit: None,
                },
                "read_attachment",
            ),
            (
                Command::AgentWriteNoteGuarded {
                    note: ulid::Ulid::nil(),
                    rev: "1:0123456789abcdef".into(),
                    text: "x".into(),
                    key: None,
                },
                "write_note",
            ),
            (
                Command::AgentEditNote {
                    note: ulid::Ulid::nil(),
                    rev: "1:0123456789abcdef".into(),
                    old_text: "x".into(),
                    new_text: "y".into(),
                    key: None,
                },
                "edit_note",
            ),
            (Command::AgentWriteNote { note: None, text: "x".into(), key: None }, "write_note"),
            (
                Command::AgentTagTicket { name: "x".into(), group: None, remove: false, key: None },
                "tag_ticket",
            ),
            (Command::AgentRaiseHand { reason: "x".into() }, "raise_hand"),
            (
                Command::AgentHand { reason: "x".into(), id: None, edit: Default::default() },
                "raise_hand",
            ),
            (
                Command::AgentLowerHand {
                    id: "x".into(),
                    revision: None,
                    operation: None,
                    reason: None,
                },
                "lower_hand",
            ),
            (
                Command::AgentMoveTicket {
                    to_column: "X".into(),
                    idempotency_key: None,
                    key: None,
                    before: None,
                    seen: None,
                },
                "move_ticket",
            ),
            (
                Command::AgentRenameTicket { key: "T-1".into(), title: "x".into(), seen: None },
                "rename_ticket",
            ),
            (
                Command::AgentSetWorkspace {
                    key: "T-1".into(),
                    workspace: "worktree".into(),
                    seen: None,
                },
                "set_workspace",
            ),
            (
                Command::AgentArchiveTicket { key: "T-1".into(), restore: false, seen: None },
                "archive_ticket",
            ),
            (
                Command::AgentStartTicket {
                    key: "T-1".into(),
                    seen: None,
                    plan: false,
                    tier: None,
                    workspace: None,
                    expect_secs: None,
                },
                "start_agent",
            ),
            (Command::AgentSleepTicket { key: "T-1".into(), seen: None }, "sleep_agent"),
            (Command::AgentMergeTicket { key: "T-1".into(), seen: None }, "merge_ticket"),
            (
                Command::AgentWatchTicket { key: "T-1".into(), unwatch: false, seen: None },
                "watch_ticket",
            ),
            (Command::AgentHoldTicket { key: "T-1".into(), hold: true, seen: None }, "hold_ticket"),
            (
                Command::AgentProposeChange {
                    reason: "x".into(),
                    why: String::new(),
                    changes: vec![],
                    seen: None,
                    id: None,
                },
                "propose_change",
            ),
            (Command::AgentSampleTicket { key: "T-1".into() }, "sample_agent"),
            (
                Command::AgentAskTicket {
                    key: "T-1".into(),
                    text: "x".into(),
                    seen: None,
                    plan: false,
                    deliver: Deliver::Idle,
                    expect_secs: None,
                },
                "ask_agent",
            ),
            (
                Command::AgentAnswerTicket {
                    key: "T-1".into(),
                    seen: None,
                    request: "toolu_1".into(),
                    index: Some(0),
                    text: None,
                    answers: None,
                },
                "answer_agent",
            ),
            (
                Command::AgentAcceptPlan {
                    key: "T-1".into(),
                    seen: None,
                    request: "toolu_1".into(),
                },
                "accept_plan",
            ),
            (
                Command::AgentRevisePlan {
                    key: "T-1".into(),
                    seen: None,
                    request: "toolu_1".into(),
                    text: "x".into(),
                },
                "accept_plan",
            ),
            (
                Command::AgentDenyPermission {
                    key: "T-1".into(),
                    seen: None,
                    request: "permission:1".into(),
                    text: "x".into(),
                },
                "deny_permission",
            ),
            (
                Command::AgentCreateTicket {
                    title: "x".into(),
                    column: None,
                    description: None,
                    tags: vec![],
                    idempotency_key: None,
                    tier: None,
                    workspace: None,
                },
                "create_ticket",
            ),
        ];
        for (cmd, name) in &calls {
            assert_eq!(tier_needed_by(cmd), tier_needed_by_tool(name), "{name}");
            for tier in [AgentTools::Off, AgentTools::Read, AgentTools::Annotate, AgentTools::Full]
            {
                assert_eq!(
                    tier_admits(tier, cmd),
                    names(tier).iter().any(|n| n == name),
                    "{name} at {tier:?}"
                );
            }
        }
        assert!(!tier_admits(AgentTools::Full, &Command::Snapshot), "never-tier stays never");
    }

    /// The pre-approved set is the read rung and only the read rung, at every
    /// tier that lists it (T-362).
    #[test]
    fn allowed_tools_are_the_read_rung_only() {
        let read = [
            "mcp__mesimon__get_ticket",
            "mcp__mesimon__list_board",
            "mcp__mesimon__read_note",
            "mcp__mesimon__read_attachment",
            "mcp__mesimon__sample_agent",
            "mcp__mesimon__help",
        ];
        assert!(allowed_tool_names(AgentTools::Off).is_empty());
        for tier in [AgentTools::Read, AgentTools::Annotate, AgentTools::Full] {
            assert_eq!(allowed_tool_names(tier), read, "{tier:?}");
        }
    }

    /// Plan mode reads `annotations.readOnlyHint` and nothing else (T-362,
    /// measured on 2.1.270), so the read rung carries it and no writer does —
    /// the annotation and `allowed_tool_names` are one list, two spellings.
    #[test]
    fn read_rung_is_hinted_read_only() {
        for t in tools() {
            let name = t["name"].as_str().unwrap();
            let hinted = t["annotations"]["readOnlyHint"] == json!(true);
            let read = tier_needed_by_tool(name) == Some(AgentTools::Read);
            assert_eq!(hinted, read, "{name}: readOnlyHint {hinted}, read rung {read}");
            assert!(
                t["annotations"]
                    .as_object()
                    .is_none_or(|a| a.len() == 1 && a.contains_key("readOnlyHint")),
                "{name}: readOnlyHint is the only annotation; title is text the model reads"
            );
        }
    }

    #[test]
    fn tool_catalog_names_and_order() {
        let t = tools();
        assert_eq!(t.len(), 28);
        let names: Vec<&str> = t.iter().filter_map(|v| v["name"].as_str()).collect();
        assert_eq!(
            names,
            [
                "get_ticket",
                "list_board",
                "move_ticket",
                "read_note",
                "read_attachment",
                "write_note",
                "edit_note",
                "create_ticket",
                "tag_ticket",
                "raise_hand",
                "lower_hand",
                "rename_ticket",
                "set_workspace",
                "archive_ticket",
                "start_agent",
                "sleep_agent",
                "ask_agent",
                "ask_board",
                "answer_assistant",
                "answer_agent",
                "accept_plan",
                "deny_permission",
                "merge_ticket",
                "watch_ticket",
                "hold_ticket",
                "propose_change",
                "sample_agent",
                "help"
            ]
        );
    }

    /// T-2083: a crown cannot allow a permission. No tool takes an argument
    /// that names a decision, `deny_permission` refuses one rather than drop
    /// it, its command has no field for one, and the phone's and the desk's
    /// commands that can allow are no agent's.
    #[test]
    fn no_tool_can_allow_a_permission() {
        let registry = tools();
        let tool = registry.iter().find(|t| t["name"] == "deny_permission").unwrap();
        let schema = &tool["inputSchema"];
        let mut takes: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
        takes.sort();
        assert_eq!(takes, ["key", "request", "seen", "text"]);
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"], json!(["key", "seen", "request", "text"]));
        for tool in &registry {
            let name = tool["name"].as_str().unwrap();
            assert!(!name.contains("allow") && !name.contains("approve"), "{name}");
            for field in tool["inputSchema"]["properties"].as_object().unwrap().keys() {
                for word in ["allow", "approve", "decision", "permission"] {
                    assert!(!field.contains(word), "{name} takes {field}");
                }
            }
        }

        let base =
            json!({ "key": "T-4", "seen": "abc", "request": "permission:1", "text": "Use rg." });
        assert_eq!(
            parse_tool_call("deny_permission", &base),
            Ok(ToolCall::DenyPermission {
                key: "T-4".into(),
                seen: "abc".into(),
                request: "permission:1".into(),
                text: "Use rg.".into(),
            })
        );
        for (field, value) in [
            ("allow", json!(true)),
            ("decision", json!("allow")),
            ("behavior", json!("allow")),
            ("index", json!(0)),
        ] {
            let mut v = base.clone();
            v[field] = value;
            let why = parse_tool_call("deny_permission", &v).unwrap_err();
            assert!(why.contains(field) && why.contains("the person's"), "{why}");
        }
        for missing in ["key", "seen", "request", "text"] {
            let mut v = base.clone();
            v.as_object_mut().unwrap().remove(missing);
            assert!(parse_tool_call("deny_permission", &v).is_err(), "{missing} is required");
            v[missing] = json!("  ");
            assert!(parse_tool_call("deny_permission", &v).is_err(), "{missing} is not blank");
        }

        let command = Command::AgentDenyPermission {
            key: "T-4".into(),
            seen: Some("abc".into()),
            request: "permission:1".into(),
            text: "Use rg.".into(),
        };
        let wire = serde_json::to_value(&command).unwrap();
        let mut fields: Vec<&String> = wire.as_object().unwrap().keys().collect();
        fields.sort();
        assert_eq!(fields, ["cmd", "key", "request", "seen", "text"]);
    }

    /// The crown is told what a permission wake is and that allowing one is
    /// the person's, in the tool, the receipt's clause and the wake words.
    #[test]
    fn the_crown_is_told_a_permission_is_a_person_s_to_allow() {
        let registry = tools();
        let tool = registry.iter().find(|t| t["name"] == "deny_permission").unwrap();
        let description = tool["description"].as_str().unwrap();
        for words in ["crown only", "an agent the crown started", "It only denies", "wins"] {
            assert!(description.contains(words), "deny_permission says {words:?}");
        }
        for outcome in ["redirected", "denied", "input_sent", "unknown"] {
            assert!(description.contains(outcome), "deny_permission names {outcome}");
        }
        assert!(CROWN_WAKES.contains(PERSONS_PERMISSIONS));
        assert!(CROWN_WAKES.contains("stops on a permission prompt"));
        assert!(CROWN_WAKES.contains("deny_permission refuses"));
        for text in [description, PERSONS_PERMISSIONS] {
            lint_tool_text(text).unwrap();
        }
    }

    /// The crown's plan accept (T-582): key, seen and request are required
    /// words. `change` (T-943) is optional and passes exactly as it came,
    /// spaces and all: what a dialog cannot take is the daemon's refusal,
    /// never a rewrite here.
    #[test]
    fn accept_plan_parses_and_refuses() {
        let base = json!({ "key": " T-4 ", "seen": "abc", "request": "toolu_p" });
        assert_eq!(
            parse_tool_call("accept_plan", &base),
            Ok(ToolCall::AcceptPlan {
                key: "T-4".into(),
                seen: "abc".into(),
                request: "toolu_p".into(),
                change: None,
            })
        );
        let mut changed = base.clone();
        changed["change"] = json!("  Use echo, not Write. ");
        assert_eq!(
            parse_tool_call("accept_plan", &changed),
            Ok(ToolCall::AcceptPlan {
                key: "T-4".into(),
                seen: "abc".into(),
                request: "toolu_p".into(),
                change: Some("  Use echo, not Write. ".into()),
            })
        );
        changed["change"] = json!(["x"]);
        assert!(parse_tool_call("accept_plan", &changed)
            .unwrap_err()
            .contains("change must be a string"));
        for missing in ["key", "seen", "request"] {
            let mut v = base.clone();
            v.as_object_mut().unwrap().remove(missing);
            let why = parse_tool_call("accept_plan", &v).unwrap_err();
            assert!(why.contains(missing), "{missing} is required: {why}");
        }
        let mut v = base;
        v["request"] = json!(7);
        assert!(parse_tool_call("accept_plan", &v).unwrap_err().contains("must be a string"));
    }

    /// The crown's answer (T-569): key, seen and request are required words,
    /// exactly one of index and text, and a wrongly shaped argument is an
    /// answer the model can read.
    #[test]
    fn answer_agent_parses_and_refuses() {
        assert_eq!(
            parse_tool_call(
                "answer_agent",
                &json!({ "key": " T-4 ", "seen": "abc", "request": "toolu_1", "index": 1 })
            ),
            Ok(ToolCall::AnswerAgent {
                key: "T-4".into(),
                seen: "abc".into(),
                request: "toolu_1".into(),
                index: Some(1),
                text: None,
                answers: None,
            })
        );
        assert_eq!(
            parse_tool_call(
                "answer_agent",
                &json!({ "key": "T-4", "seen": "abc", "request": "toolu_1", "text": " Purple" })
            ),
            Ok(ToolCall::AnswerAgent {
                key: "T-4".into(),
                seen: "abc".into(),
                request: "toolu_1".into(),
                index: None,
                text: Some(" Purple".into()),
                answers: None,
            }),
            "the words go in as given"
        );
        let base = json!({ "key": "T-4", "seen": "abc", "request": "toolu_1" });
        assert!(parse_tool_call("answer_agent", &base)
            .unwrap_err()
            .contains("needs index, text or answers"));
        let mut both = base.clone();
        both["index"] = json!(0);
        both["text"] = json!("x");
        assert!(parse_tool_call("answer_agent", &both).unwrap_err().contains("not two"));
        // T-571: one answer per question, each exactly one of three.
        use crate::mesophon::QuestionAnswer as Q;
        let mut batch = base.clone();
        batch["answers"] = json!([{ "index": 1 }, { "indices": [0, 2] }, { "text": " Mauve" }]);
        assert_eq!(
            parse_tool_call("answer_agent", &batch),
            Ok(ToolCall::AnswerAgent {
                key: "T-4".into(),
                seen: "abc".into(),
                request: "toolu_1".into(),
                index: None,
                text: None,
                answers: Some(vec![
                    Q::Choice { index: 1 },
                    Q::Choices { indices: vec![0, 2] },
                    Q::Text { text: " Mauve".into() },
                ]),
            })
        );
        let mut two = batch.clone();
        two["index"] = json!(0);
        assert!(parse_tool_call("answer_agent", &two).unwrap_err().contains("not two"));
        for (bad, says) in [
            (json!([{ "index": 0, "text": "x" }]), "exactly one"),
            (json!([{}]), "exactly one"),
            (json!([{ "label": "Okta" }]), "takes index, indices or text"),
            (json!([{ "indices": [0, -1] }]), "whole numbers"),
            (json!([{ "indices": 1 }]), "must be an array"),
            (json!([3]), "must be an object"),
            (json!({ "index": 0 }), "answers must be an array"),
        ] {
            let mut v = base.clone();
            v["answers"] = bad;
            let why = parse_tool_call("answer_agent", &v).unwrap_err();
            assert!(why.contains(says), "{why}");
        }
        for bad in [json!(-1), json!(1.5), json!("1")] {
            let mut v = base.clone();
            v["index"] = bad;
            assert!(parse_tool_call("answer_agent", &v).unwrap_err().contains("whole number"));
        }
        let mut v = base.clone();
        v["text"] = json!(7);
        assert!(parse_tool_call("answer_agent", &v).unwrap_err().contains("text must be"));
        for missing in ["key", "seen", "request"] {
            let mut v = base.clone();
            v["index"] = json!(0);
            v.as_object_mut().unwrap().remove(missing);
            assert!(parse_tool_call("answer_agent", &v).is_err(), "{missing} is required");
        }
    }

    /// A picture on another ticket (T-609): `read_attachment` takes `key` as
    /// `read_note` does, spelled the same in the one list both roads read
    /// (the hook set's shim and the mod's `--list`), and parses it trimmed.
    #[test]
    fn read_attachment_takes_a_key() {
        let registry = tools();
        let schema = |name: &str| {
            registry.iter().find(|t| t["name"] == name).unwrap()["inputSchema"].clone()
        };
        let picture = schema("read_attachment");
        assert_eq!(picture["properties"]["key"], schema("read_note")["properties"]["key"]);
        assert_eq!(picture["required"], json!(["attachment"]));
        let description = registry.iter().find(|t| t["name"] == "read_attachment").unwrap()
            ["description"]
            .as_str()
            .unwrap();
        assert!(description.contains("with key another ticket's (crown only)"), "{description}");
        lint_tool_text(description).unwrap();
        assert!(registered_for(AgentTools::Read)
            .iter()
            .any(|t| t["name"] == "read_attachment" && t["inputSchema"] == picture));
        let id = ulid::Ulid::nil();
        assert_eq!(
            parse_tool_call("read_attachment", &json!({ "attachment": id.to_string() })),
            Ok(ToolCall::ReadAttachment { attachment: id, offset: None, limit: None, key: None })
        );
        assert_eq!(
            parse_tool_call(
                "read_attachment",
                &json!({ "attachment": id.to_string(), "key": " T-4 " })
            ),
            Ok(ToolCall::ReadAttachment {
                attachment: id,
                offset: None,
                limit: None,
                key: Some("T-4".into())
            })
        );
        assert!(parse_tool_call(
            "read_attachment",
            &json!({ "attachment": id.to_string(), "key": 4 })
        )
        .is_err());
        assert!(parse_tool_call("read_attachment", &json!({ "key": "T-4" })).is_err());
    }

    /// The crown's arguments (T-411): a key is a trimmed word, `seen` is
    /// required on the three keyed writers, and a wrongly shaped argument
    /// is an answer the model can read rather than a silent own-ticket call.
    #[test]
    fn keyed_tools_parse_and_refuse() {
        assert_eq!(
            parse_tool_call("get_ticket", &json!({ "key": " T-4 " })),
            Ok(ToolCall::GetTicket { key: Some("T-4".into()), full: false, plan: false })
        );
        assert_eq!(
            parse_tool_call("get_ticket", &json!({ "key": "" })),
            Ok(ToolCall::GetTicket { key: None, full: false, plan: false })
        );
        assert!(parse_tool_call("get_ticket", &json!({ "key": 4 })).is_err());
        for key in [None, Some("T-4")] {
            assert_eq!(
                parse_tool_call("get_ticket", &json!({"key": key, "full": true})),
                Ok(ToolCall::GetTicket { key: key.map(str::to_string), full: true, plan: false })
            );
        }
        assert!(parse_tool_call("get_ticket", &json!({"full": "yes"})).is_err());
        let old: Command = serde_json::from_value(json!({"cmd": "agent_get_ticket"})).unwrap();
        assert!(matches!(old, Command::AgentGetTicket { full: false }));
        let old: Command =
            serde_json::from_value(json!({"cmd": "agent_read_ticket", "key": "T-4"})).unwrap();
        assert!(matches!(old, Command::AgentReadTicket { full: false, plan: false, .. }));
        // T-991: the whole plan, on the crown's keyed read alone.
        assert_eq!(
            parse_tool_call("get_ticket", &json!({ "key": "T-4", "plan": true })),
            Ok(ToolCall::GetTicket { key: Some("T-4".into()), full: false, plan: true })
        );
        assert!(parse_tool_call("get_ticket", &json!({ "plan": true })).is_err());
        assert!(parse_tool_call("get_ticket", &json!({ "key": "T-4", "plan": "yes" })).is_err());
        let wire = serde_json::to_value(Command::AgentReadTicket {
            key: "T-4".into(),
            full: false,
            plan: false,
        });
        assert!(!wire.unwrap().to_string().contains("plan"), "an older daemon reads it as before");
        assert_eq!(
            parse_tool_call(
                "move_ticket",
                &json!({ "to_column": "TODO", "key": "T-4", "before": "T-2", "seen": "abc" })
            ),
            Ok(ToolCall::MoveTicket {
                to_column: "TODO".into(),
                idempotency_key: None,
                key: Some("T-4".into()),
                before: Some("T-2".into()),
                seen: Some("abc".into()),
            })
        );
        assert_eq!(
            parse_tool_call(
                "rename_ticket",
                &json!({ "key": "T-4", "title": " new ", "seen": "abc" })
            ),
            Ok(ToolCall::RenameTicket {
                key: "T-4".into(),
                title: "new".into(),
                seen: "abc".into()
            })
        );
        assert!(parse_tool_call("rename_ticket", &json!({ "key": "T-4", "title": "x" })).is_err());
        assert!(parse_tool_call("rename_ticket", &json!({ "title": "x", "seen": "a" })).is_err());
        assert_eq!(
            parse_tool_call(
                "set_workspace",
                &json!({ "key": "T-4", "workspace": "worktree", "seen": "abc" })
            ),
            Ok(ToolCall::SetWorkspace {
                key: "T-4".into(),
                workspace: "worktree".into(),
                seen: "abc".into()
            })
        );
        assert_eq!(
            parse_tool_call("archive_ticket", &json!({ "key": "T-4", "seen": "abc" })),
            Ok(ToolCall::ArchiveTicket { key: "T-4".into(), restore: false, seen: "abc".into() })
        );
        assert_eq!(
            parse_tool_call(
                "start_agent",
                &json!({ "key": " T-4 ", "seen": "abc", "workspace": " worktree " })
            ),
            Ok(ToolCall::StartAgent {
                key: "T-4".into(),
                seen: "abc".into(),
                plan: false,
                tier: None,
                workspace: "worktree".into(),
                expect_secs: None,
            })
        );
        // The plan flag (T-434): absent is false, a boolean is itself, a
        // non-boolean is refused by name.
        assert_eq!(
            parse_tool_call(
                "start_agent",
                &json!({ "key": "T-4", "seen": "abc", "plan": true, "workspace": "shared_checkout" })
            ),
            Ok(ToolCall::StartAgent {
                key: "T-4".into(),
                seen: "abc".into(),
                plan: true,
                tier: None,
                workspace: "shared_checkout".into(),
                expect_secs: None,
            })
        );
        assert!(parse_tool_call(
            "start_agent",
            &json!({ "key": "T-4", "seen": "abc", "plan": "yes", "workspace": "worktree" })
        )
        .unwrap_err()
        .contains("plan must be a boolean"));
        // T-583: the crown names a workspace on every start; the word is the
        // daemon's to judge, the field the tool's to require.
        assert_eq!(
            parse_tool_call("start_agent", &json!({ "key": "T-4", "seen": "abc" })),
            Err("workspace is required".into())
        );
        assert!(parse_tool_call("start_agent", &json!({ "key": "T-4" })).is_err());
        assert!(parse_tool_call("start_agent", &json!({ "seen": "abc" })).is_err());
        assert_eq!(
            parse_tool_call("ask_agent", &json!({ "key": " T-4 ", "text": "go", "seen": "abc" })),
            Ok(ToolCall::AskAgent {
                key: "T-4".into(),
                text: "go".into(),
                seen: "abc".into(),
                plan: false,
                deliver: Deliver::Idle,
                expect_secs: None,
            })
        );
        assert_eq!(
            parse_tool_call(
                "ask_agent",
                &json!({ "key": "T-4", "text": "go", "seen": "abc", "plan": true })
            ),
            Ok(ToolCall::AskAgent {
                key: "T-4".into(),
                text: "go".into(),
                seen: "abc".into(),
                plan: true,
                deliver: Deliver::Idle,
                expect_secs: None,
            })
        );
        // T-601: `deliver` is the level, one of three words; T-600's `now:
        // true`, from a session launched with that tool list, reads as now.
        let ask = |extra: Value| {
            let mut args = json!({ "key": "T-4", "text": "go", "seen": "abc" });
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            parse_tool_call("ask_agent", &args).map(|c| match c {
                ToolCall::AskAgent { deliver, .. } => deliver,
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(ask(json!({})), Ok(Deliver::Idle));
        assert_eq!(ask(json!({ "deliver": "idle" })), Ok(Deliver::Idle));
        assert_eq!(ask(json!({ "deliver": "now" })), Ok(Deliver::Now));
        assert_eq!(ask(json!({ "deliver": "immediately" })), Ok(Deliver::Immediately));
        assert_eq!(ask(json!({ "now": true })), Ok(Deliver::Now));
        assert_eq!(ask(json!({ "now": true, "deliver": "immediately" })), Ok(Deliver::Immediately));
        assert!(ask(json!({ "deliver": "later" })).is_err());
        assert!(ask(json!({ "deliver": true })).is_err());
        assert!(ask(json!({ "now": "yes" })).is_err());
        assert!(parse_tool_call("ask_agent", &json!({ "key": "T-4", "text": "go" })).is_err());
        assert_eq!(
            parse_tool_call("sleep_agent", &json!({ "key": " T-4 ", "seen": "abc" })),
            Ok(ToolCall::SleepAgent { key: "T-4".into(), seen: "abc".into() })
        );
        assert!(parse_tool_call("sleep_agent", &json!({ "key": "T-4" })).is_err());
        assert!(parse_tool_call("sleep_agent", &json!({ "seen": "abc" })).is_err());
        assert!(parse_tool_call("ask_agent", &json!({ "key": "T-4", "seen": "abc" })).is_err());
        assert!(parse_tool_call("ask_agent", &json!({ "text": "go", "seen": "abc" })).is_err());
        assert_eq!(
            parse_tool_call(
                "archive_ticket",
                &json!({ "key": "T-4", "restore": true, "seen": "abc" })
            ),
            Ok(ToolCall::ArchiveTicket { key: "T-4".into(), restore: true, seen: "abc".into() })
        );
        assert!(parse_tool_call(
            "archive_ticket",
            &json!({ "key": "T-4", "restore": "yes", "seen": "a" })
        )
        .is_err());
        assert_eq!(
            parse_tool_call("tag_ticket", &json!({ "name": "bug", "key": "T-4" })),
            Ok(ToolCall::TagTicket {
                name: "bug".into(),
                group: None,
                remove: false,
                key: Some("T-4".into())
            })
        );
    }

    /// The words are the whole point (T-107), so a call without them is an
    /// error the model can read rather than a mark with nothing under it.
    #[test]
    fn raise_hand_parses_and_refuses() {
        assert_eq!(
            parse_tool_call("raise_hand", &json!({ "reason": "  which auth provider?  " })),
            Ok(ToolCall::RaiseHand { reason: "which auth provider?".into() })
        );
        assert!(parse_tool_call("raise_hand", &json!({})).is_err(), "reason is required");
        assert!(parse_tool_call("raise_hand", &json!({ "reason": "   " })).is_err());
        assert!(parse_tool_call("raise_hand", &json!({ "reason": 7 })).is_err());
    }

    /// T-1780: an agent that read the schema before it lost `context_url`
    /// and `forge_target` still raises with them. Its `context_url` is kept;
    /// its `forge_target` is dropped in any shape the old schema allowed
    /// ("object" alone: wrong field types, unknown keys) or any other, and
    /// never reaches the strict `ForgeTarget`.
    #[test]
    fn raise_hand_takes_an_older_agents_link_fields() {
        for target in [
            json!({"forge": "gitlab", "project": "shop", "number": 42, "head_oid": "ab",
                   "action": "merge", "grant": "Merge"}),
            json!({"number": "42", "extra": true}),
            json!(null),
            json!("PR #42"),
            json!([42]),
        ] {
            let call = parse_tool_call(
                "raise_hand",
                &json!({"reason": "May I merge?", "ask": {
                    "kind": "decision", "why": "CI passed.", "options": ["Merge", "Hold"],
                    "context_url": "https://git.example/shop/-/merge_requests?state=opened",
                    "forge_target": target}}),
            );
            let Ok(ToolCall::TypedHand { edit, .. }) = call else { panic!("{target}: {call:?}") };
            let ask = edit.ask.unwrap();
            assert!(ask.context_url.is_some() && ask.url.is_none(), "{target}");
            assert_eq!(ask.forge_target, None, "{target}");
        }
        // Every other field of the ask stays strict.
        let call = parse_tool_call(
            "raise_hand",
            &json!({"reason": "May I merge?", "ask": {"kind": "decision", "why": "w",
                "options": ["Merge", "Hold"], "grant": "Merge"}}),
        );
        assert!(call.as_ref().is_err_and(|e| e.contains("grant")), "{call:?}");
    }

    /// T-1884: detail and command ride the ask in the tool and the edit on
    /// the wire, so the ask stays the strict shape every build reads.
    #[test]
    fn raise_hand_lifts_detail_and_command_out_of_the_ask() {
        let call = parse_tool_call(
            "raise_hand",
            &json!({"reason": "Run?", "ask": {"kind": "step", "why": "w",
                    "detail": "evidence", "command": "make", "url": null}}),
        );
        let Ok(ToolCall::TypedHand { edit, .. }) = call else { panic!("{call:?}") };
        assert_eq!(
            (edit.detail.as_deref(), edit.command.as_deref()),
            (Some("evidence"), Some("make"))
        );
        assert_eq!(edit.ask.unwrap().kind, "step");
        let call = parse_tool_call(
            "raise_hand",
            &json!({"reason": "Run?", "ask": {"kind": "step", "why": "w", "detail": null}}),
        );
        let Ok(ToolCall::TypedHand { edit, .. }) = call else { panic!("{call:?}") };
        assert_eq!((edit.detail, edit.command), (None, None));
        for bad in [json!({"detail": 3}), json!({"command": ["make"]})] {
            let mut ask = json!({"kind": "step", "why": "w"});
            ask.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
            let call = parse_tool_call("raise_hand", &json!({"reason": "Run?", "ask": ask}));
            assert!(call.as_ref().is_err_and(|e| e.contains("must be a string")), "{call:?}");
        }
        // Beside the ask, where the schema has neither: refused, and the
        // words say nothing was raised, so the agent sends it again.
        for (key, words) in [("command", "make C7"), ("detail", "E7")] {
            let mut args = json!({"reason": "Run?", "ask": {"kind": "step", "why": "w"}});
            args[key] = json!(words);
            let call = parse_tool_call("raise_hand", &args);
            assert!(
                call.as_ref().is_err_and(|e| e.contains("inside ask") && e.contains("no hand")),
                "{call:?}"
            );
            let alone = json!({"reason": "Run?", key: words});
            let call = parse_tool_call("raise_hand", &alone);
            assert!(call.as_ref().is_err_and(|e| e.contains("no hand")), "{call:?}");
        }
    }

    #[test]
    fn tag_ticket_parses_and_refuses() {
        assert_eq!(
            parse_tool_call("tag_ticket", &json!({ "name": " bug " })),
            Ok(ToolCall::TagTicket { name: "bug".into(), group: None, remove: false, key: None })
        );
        assert_eq!(
            parse_tool_call("tag_ticket", &json!({ "name": "bug", "group": 3, "remove": true })),
            Ok(ToolCall::TagTicket { name: "bug".into(), group: Some(3), remove: true, key: None })
        );
        // Null optionals are absent, not errors.
        assert_eq!(
            parse_tool_call("tag_ticket", &json!({ "name": "bug", "group": null, "remove": null })),
            Ok(ToolCall::TagTicket { name: "bug".into(), group: None, remove: false, key: None })
        );
        assert!(parse_tool_call("tag_ticket", &json!({})).is_err());
        assert!(parse_tool_call("tag_ticket", &json!({ "name": "  " })).is_err());
        // A group outside the axes, or a non-boolean remove, is a legible
        // refusal — never silently widened to "any group" or "put on".
        assert!(parse_tool_call("tag_ticket", &json!({ "name": "bug", "group": 0 })).is_err());
        assert!(parse_tool_call("tag_ticket", &json!({ "name": "bug", "group": 11 })).is_err());
        assert!(parse_tool_call("tag_ticket", &json!({ "name": "bug", "group": "3" })).is_err());
        assert!(parse_tool_call("tag_ticket", &json!({ "name": "bug", "remove": "yes" })).is_err());
    }

    /// T-584: the crown names a tier on the two tools that start work, and
    /// reads the tiers on `list_board`. The fields are named inside the cap
    /// and the lint; `CROWN_WAKES` says the fallbacks and whose words a
    /// tier's description is, and not how to pick (T-930).
    #[test]
    fn the_crown_names_a_tier_and_reads_the_person_s_words_on_each() {
        assert_eq!(
            parse_tool_call(
                "start_agent",
                &json!({ "key": "T-4", "seen": "abc", "tier": " 01DEEP ", "workspace": "worktree" })
            ),
            Ok(ToolCall::StartAgent {
                key: "T-4".into(),
                seen: "abc".into(),
                plan: false,
                tier: Some("01DEEP".into()),
                workspace: "worktree".into(),
                expect_secs: None,
            })
        );
        match parse_tool_call("create_ticket", &json!({ "title": "t", "tier": "quick" })) {
            Ok(ToolCall::CreateTicket { tier, .. }) => assert_eq!(tier.as_deref(), Some("quick")),
            other => panic!("{other:?}"),
        }
        for tool in ["start_agent", "create_ticket"] {
            let args = json!({ "key": "T-4", "seen": "abc", "title": "t", "tier": 3 });
            assert!(parse_tool_call(tool, &args).unwrap_err().contains("tier must be a string"));
        }

        let registry = tools();
        let tool = |name: &str| registry.iter().find(|t| t["name"] == name).unwrap().clone();
        for name in ["start_agent", "create_ticket"] {
            let t = tool(name);
            let field = &t["inputSchema"]["properties"]["tier"];
            assert_eq!(field["type"], "string", "{name} takes a tier");
            assert!(field["description"].as_str().unwrap().contains("list_board tiers id"));
            assert!(!t["inputSchema"]["required"].as_array().unwrap().contains(&json!("tier")));
            lint_tool_text(field["description"].as_str().unwrap()).unwrap();
        }
        assert!(tool("create_ticket")["inputSchema"]["properties"]["tier"]["description"]
            .as_str()
            .unwrap()
            .starts_with("Crown only"));
        let start = tool("start_agent");
        let start = start["description"].as_str().unwrap();
        assert!(start.contains("on its current tier if person-owned"), "{start}");
        let list = tool("list_board");
        let list = list["description"].as_str().unwrap();
        // T-1092: the crown's read alone; a worker's list_board has none.
        for words in
            ["agent tiers a ticket may start on (crown only)", "in the user's words (tiers"]
        {
            assert!(list.contains(words), "list_board says {words:?}");
        }

        for words in [
            "an id from list_board's tiers",
            "the person's words on when to use it",
            "A person-owned seat keeps its tier on takeover",
        ] {
            assert!(CROWN_TIERS.contains(words), "CROWN_TIERS says {words:?}");
        }
        // T-930: how the crown picks is its own (or the person's to say).
        for method in ["difficulty", "which tier and why", "leaves the default"] {
            assert!(!CROWN_TIERS.contains(method), "CROWN_TIERS steers: {method:?}");
        }
        assert!(CROWN_WAKES.contains(CROWN_TIERS), "the receipt paragraph carries it");
        assert_eq!(lint_tool_text(CROWN_TIERS), Ok(()));
    }

    #[test]
    fn create_ticket_parses_and_refuses() {
        assert_eq!(
            parse_tool_call("create_ticket", &json!({ "title": " fix the thing " })),
            Ok(ToolCall::CreateTicket {
                title: "fix the thing".into(),
                column: None,
                description: None,
                tags: vec![],
                idempotency_key: None,
                tier: None,
                workspace: None,
            })
        );
        assert_eq!(
            parse_tool_call(
                "create_ticket",
                &json!({ "title": "t", "column": " REVIEW ", "description": "  # why\n\nbecause",
                         "tags": [" BUG ", "", "P1"], "idempotency_key": "k",
                         "workspace": " worktree " })
            ),
            Ok(ToolCall::CreateTicket {
                title: "t".into(),
                column: Some("REVIEW".into()),
                description: Some("  # why\n\nbecause".into()),
                tags: vec!["BUG".into(), "P1".into()],
                idempotency_key: Some("k".into()),
                tier: None,
                workspace: Some("worktree".into()),
            })
        );
        // Blank optionals are absent, not empty strings the daemon must judge.
        assert_eq!(
            parse_tool_call(
                "create_ticket",
                &json!({ "title": "t", "column": "", "description": " \n ", "tags": [] })
            ),
            Ok(ToolCall::CreateTicket {
                title: "t".into(),
                column: None,
                description: None,
                tags: vec![],
                idempotency_key: None,
                tier: None,
                workspace: None,
            })
        );
        assert!(parse_tool_call("create_ticket", &json!({})).is_err());
        assert!(parse_tool_call("create_ticket", &json!({ "title": "   " })).is_err());
        // A wrongly shaped `tags` is an answer, never a silently bare card.
        assert!(parse_tool_call("create_ticket", &json!({ "title": "t", "tags": "BUG" })).is_err());
        assert!(parse_tool_call("create_ticket", &json!({ "title": "t", "tags": [1] })).is_err());
    }

    #[test]
    fn guarded_notes_keep_whitespace_and_reject_bad_revisions() {
        let note = ulid::Ulid::new();
        let rev = crate::board::note_revision(1, "x");
        for old in ["  - [ ] x\n", "\n\n\n", "a\r\n\t"] {
            let edit = json!({"note": note, "rev":rev, "old_text":old, "new_text":" \n\t"});
            assert!(matches!(parse_tool_call("edit_note", &edit),
                Ok(ToolCall::EditNote {old_text,new_text,..}) if old_text == old && new_text == " \n\t"));
        }
        for bad in [
            json!(null),
            json!(1),
            json!(""),
            json!("0123456789abcdef"),
            json!("01:0123456789abcdef"),
            json!("1:0123456789abcdeF"),
        ] {
            assert!(
                parse_tool_call("write_note", &json!({"note":note,"rev":bad,"text":""})).is_err()
            );
            assert!(parse_tool_call(
                "edit_note",
                &json!({"note":note,"rev":bad,"old_text":"a","new_text":""})
            )
            .is_err());
        }
        assert!(parse_tool_call("write_note", &json!({"rev":rev,"text":"x"})).is_err());
        assert!(parse_tool_call("read_note", &json!({"note":note,"with_rev":"true"})).is_err());
        let edit = json!({"note":note,"rev":rev,"old_text":"x","new_text":""});
        for field in ["note", "rev", "old_text", "new_text"] {
            let mut incomplete = edit.clone();
            incomplete.as_object_mut().unwrap().remove(field);
            assert!(parse_tool_call("edit_note", &incomplete).is_err());
        }
        assert!(parse_tool_call(
            "edit_note",
            &json!({"note":note,"rev":rev,"old_text":"","new_text":"x"})
        )
        .is_err());
    }

    #[test]
    fn note_tools_parse_and_refuse() {
        let id = ulid::Ulid::nil();
        assert_eq!(
            parse_tool_call("read_note", &json!({ "note": id.to_string() })),
            Ok(ToolCall::ReadNote { note: id, key: None, with_rev: false })
        );
        assert!(parse_tool_call("read_note", &json!({})).is_err());
        assert!(parse_tool_call("read_note", &json!({ "note": "nope" })).is_err());
        assert_eq!(
            parse_tool_call("write_note", &json!({ "text": "hi" })),
            Ok(ToolCall::WriteNote { note: None, text: "hi".into(), key: None })
        );
        assert_eq!(
            parse_tool_call("write_note", &json!({ "note": id.to_string(), "text": "" })),
            Ok(ToolCall::WriteNote { note: Some(id), text: String::new(), key: None })
        );
        // A malformed id must not silently become "create another".
        assert!(parse_tool_call("write_note", &json!({ "note": "x", "text": "hi" })).is_err());
        assert!(parse_tool_call("write_note", &json!({})).is_err());
    }

    /// The token bill, enforced. Every byte here is paid on every request of
    /// every session for as long as the product exists.
    #[test]
    fn every_tool_fits_the_budget() {
        for t in tools() {
            let bytes = serde_json::to_string(&t).unwrap().len();
            let name = t["name"].as_str().unwrap();
            let cap = tool_cap(name);
            assert!(bytes <= cap, "{name} is {bytes} bytes, cap is {cap}");
        }
    }

    /// T-802: the crown is told a usage limit wakes it, how its worker's
    /// ticket reads then, and that no word of its own resumes the worker.
    #[test]
    fn the_crown_is_told_a_usage_limit_is_the_persons() {
        for words in [
            "hits a usage limit",
            "needs_you: quota",
            "no word of the crown's resumes it",
            // T-808: the limit ended the turn, and the crown may move it.
            "sleep_agent parks it, conversation kept",
            "start_agent naming another tier then wakes it on that tier",
            // T-920: and that the wake sends nothing; ask_agent's words go on.
            "at its prompt box with nothing sent (the receipt's prompt: none)",
            "its work goes on in the turn ask_agent's words start, sent once",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
        assert!(!CROWN_WAKES.contains("to go on;"), "a wake is not the work going on");
    }

    /// T-920: a crown that read `woken` as the work going on ended its turn
    /// on a worker idle at its prompt box, which no turn and no wake would
    /// ever leave. The paragraph says a wake sends nothing and names the
    /// receipt's words for what does reach the agent.
    #[test]
    fn the_crown_is_told_a_wake_sends_nothing() {
        for words in [
            "wakes that agent, conversation kept, in the workspace it was parked in, and sends \
             it nothing",
            "brief for a new start, none, queued or held_for_person",
            "a woken agent with none stays idle, no turn and no wake, until words reach it",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
        assert_eq!(lint_tool_text(CROWN_WAKES), Ok(()));
    }

    /// T-1190: a crown whose workers a reboot had filed crashed read no
    /// state on their tickets, took them for unstarted and started a second
    /// agent on each. The paragraph says an exited agent is one, how its
    /// ticket reads, that the crown's own is woken with its conversation,
    /// and that a person's is the person's.
    #[test]
    fn the_crown_is_told_an_exited_agent_is_woken_not_replaced() {
        for words in [
            "An agent that exited and was not dismissed",
            "get_ticket's state reads exited, with how under exited",
            "is woken the same two ways where the crown started it and its conversation was kept",
            "where a person started it start_agent is refused",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
        let start = tools().into_iter().find(|t| t["name"] == "start_agent").unwrap();
        assert!(start["description"]
            .as_str()
            .unwrap()
            .contains("An exited agent wakes only if crown-owned"));
    }

    /// T-895: the crown is told the board reads the forge and wakes it, and
    /// that a busy session, a watch command or a loop that polls included,
    /// holds the train and the wake; `get_ticket`'s `prs_about` says how
    /// often, in round seconds, beside the PRs, and only there (T-930). How
    /// to wait is the crown's (T-940's review). Both in the lint's voice.
    #[test]
    fn the_crown_is_told_the_board_reads_the_forge_and_polls_nothing() {
        for words in [
            "The board reads the forge on its own",
            "get_ticket's prs_about says how often",
            "gh pr checks --watch",
            "A busy session, a watch command",
            "or a loop that polls included, holds the merge train and its own wake",
            // T-1183: the next sentence said what a background task does
            // not hold, and a crown read it as holding nothing.
            "A background command left running does hold the merge train, as a busy session \
             does; a monitor's watch does not",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
        for text in [CROWN_WAKES, PRS_ABOUT] {
            assert!(!text.contains("the way to wait"), "how to wait is the crown's: {text}");
        }
        // T-930: the cadence is said once, beside the pull requests.
        assert!(!CROWN_WAKES.contains("within about"), "the cadence is PRS_ABOUT's alone");
        for words in [
            "reads these off the forge on its own",
            "within about 15 seconds",
            "within about a minute otherwise",
            "in about five minutes for a repository whose last read failed or hit a rate limit",
            // The review's point: the wake is the crown's, for a ticket it
            // started, watches or that has no agent; a worker reading its
            // own view is not woken.
            "wakes the crown for a ticket it started, watches with watch_ticket, holds with \
             hold_ticket or that has no agent",
            "the session on the ticket itself is not woken",
            "gh pr checks --watch",
            "sleep loop",
            "holds the merge train and the crown's wake",
        ] {
            assert!(PRS_ABOUT.contains(words), "PRS_ABOUT names {words:?}");
        }
        assert!(CROWN_WAKES.contains("a pass where no column names an environment"));
        assert!(CROWN_WAKES.contains("a deployment to an environment a column names"));
        assert!(PRS_ABOUT.contains("passes only where no column names an environment"));
        assert_eq!(lint_tool_text(PRS_ABOUT), Ok(()));
        assert!(PRS_ABOUT.len() < 1000, "one paragraph beside the PRs: {}", PRS_ABOUT.len());
    }

    /// The description road (T-896): a 10 KiB brief rides `get_ticket`
    /// whole and says nothing; one past the cap is its head, ending in
    /// `…`, and `description_cut` says how long the whole is, how much is
    /// here and which note `read_note` reads. Never a character split.
    #[test]
    fn a_long_description_rides_get_ticket_whole_and_a_longer_one_says_it_was_cut() {
        let note = ulid::Ulid::from_string("01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap();
        let ten_kib = format!("# Brief\n\n{}\n\nthe fact is here", "x".repeat(10 * 1024));
        assert_eq!(describe(&ten_kib, note, DESCRIPTION_MAX_BYTES), (ten_kib.clone(), None));
        let exact = "y".repeat(DESCRIPTION_MAX_BYTES);
        assert_eq!(describe(&exact, note, DESCRIPTION_MAX_BYTES), (exact.clone(), None));

        let long = format!("{}\n\nthe fact is in the last paragraph", "ש".repeat(12 * 1024));
        let (head, cut) = describe(&long, note, DESCRIPTION_MAX_BYTES);
        assert!(head.ends_with('…'), "{}", &head[head.len() - 12..]);
        assert_eq!(head.trim_end_matches('…').len(), DESCRIPTION_MAX_BYTES, "cut on a boundary");
        let cut = cut.expect("said");
        assert!(cut.contains(&format!("is {} bytes", long.len())), "{cut}");
        assert!(cut.contains(&format!("first {}", DESCRIPTION_MAX_BYTES)), "{cut}");
        assert!(cut.contains(&format!("read_note with note {note}")), "{cut}");
        // The field speaks as the tool text does (the id aside, which the
        // lint would read as shouting).
        assert_eq!(lint_tool_text(&cut.replace(&note.to_string(), "the id")), Ok(()));
    }

    /// The plan road (T-991): a plan within the head rides whole; T-975's
    /// 30 KB design plan rides as its head, ending in `…`, cut on a
    /// character boundary (its box-drawing frames are three bytes each).
    #[test]
    fn a_long_plan_rides_get_ticket_as_its_head() {
        let short = "1. Read the code\n2. Write the code";
        assert_eq!(plan_head(short, PLAN_HEAD_MAX_BYTES), short);
        let exact = "y".repeat(PLAN_HEAD_MAX_BYTES);
        assert_eq!(plan_head(&exact, PLAN_HEAD_MAX_BYTES), exact);

        let long = format!("# Design\n\n{}\nthe last paragraph\n", "┌──┐ │ │ └──┘\n".repeat(900));
        let head = plan_head(&long, PLAN_HEAD_MAX_BYTES);
        assert!(head.starts_with("# Design\n"), "{head}");
        let bare = head.strip_suffix('…').expect("marked cut");
        assert!(bare.len() <= PLAN_HEAD_MAX_BYTES && bare.len() > PLAN_HEAD_MAX_BYTES - 3);
        assert!(long.starts_with(bare), "on a boundary");
        assert!(!head.contains("the last paragraph"));
    }

    /// T-566: the crown is told where a worker's question is read and whose
    /// it is to answer. Result data may instruct; these words describe, and
    /// the tool-text lint says so.
    #[test]
    fn the_crown_is_told_where_a_question_is_read() {
        for words in [
            "needs-you",
            "needs_you",
            "a person's to answer",
            "ask_agent is refused",
            // T-569: where the crown may answer, and what stays a person's.
            "answer_agent answers it",
            "an agent a person started",
            // T-582: on by default, the plan read and accepted.
            "stops on a plan",
            "accept_plan accepts it",
            "the plan's markdown",
            // T-991: a long plan's head, and the whole on get_ticket's plan.
            "a long plan's head and its size in plan_bytes, and with plan the whole of it",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
        // T-862: the steps' rule ends the words; the questions' clause is
        // said once, right before it, after the plans'.
        assert!(
            CROWN_WAKES.ends_with(&format!("{PERSONS_QUESTIONS} {PERSONS_STEPS}")),
            "one clause, said once"
        );
        assert!(CROWN_WAKES.contains(PERSONS_PLANS), "and the plans' clause before it");
        assert!(!CROWN_WAKES.contains("answers by default"), "a setting's default, not an order");
        assert_eq!(lint_tool_text(CROWN_WAKES), Ok(()));
        assert_eq!(lint_tool_text(PERSONS_QUESTIONS), Ok(()));
        assert_eq!(lint_tool_text(PERSONS_PLANS), Ok(()));
        assert_eq!(lint_tool_text(WORKTREE_INIT_ABOUT), Ok(()));
        assert_eq!(lint_tool_text(SUMMARY_ABOUT), Ok(()));
        assert_eq!(lint_tool_text(DAEMON_ABOUT), Ok(()));
    }

    /// T-941: the daemon field's words stay two sentences, say the stamp is
    /// not a version relation, and say a rebuild does not reload the daemon.
    #[test]
    fn the_daemon_about_states_the_stamp_and_the_reload() {
        assert_eq!(DAEMON_ABOUT.matches(". ").count() + 1, 2, "{DAEMON_ABOUT}");
        assert!(DAEMON_ABOUT.contains("not which code is newer"), "{DAEMON_ABOUT}");
        assert!(DAEMON_ABOUT.contains("keeps the code it started with"), "{DAEMON_ABOUT}");
        assert!(DAEMON_ABOUT.len() < 400, "{}", DAEMON_ABOUT.len());
    }

    /// T-710: an agent asked for a checklist on the ticket guessed the
    /// convention and got it wrong. The heading and the box's spelling are
    /// in the tool that writes the note and in the line every `get_ticket`
    /// carries, and the read names the field so the model knows to look.
    /// T-932: what goes in a box, and when it is ticked, is the person's
    /// (T-727's criterion was method and went); the rendering stays.
    #[test]
    fn the_summary_convention_is_in_the_tools() {
        let registry = tools();
        let write = registry.iter().find(|t| t["name"] == "write_note").unwrap();
        let description = write["description"].as_str().unwrap();
        assert!(description.contains("`Summary` heading"), "{description}");
        assert!(description.contains("`- [ ]`"), "the box is spelled: {description}");
        assert!(description.contains("show on the card as progress"), "{description}");
        let read = registry.iter().find(|t| t["name"] == "get_ticket").unwrap();
        assert!(read["description"].as_str().unwrap().contains("the summary"));
        assert!(SUMMARY_ABOUT.contains("`Summary`"));
        assert!(SUMMARY_ABOUT.contains("`- [ ] …`"));
        assert!(SUMMARY_ABOUT.contains("an open box reads as work left"), "{SUMMARY_ABOUT}");
        assert!(SUMMARY_ABOUT.contains("Only the boxes reach the card"), "{SUMMARY_ABOUT}");
        for method in ["stage", "ticked as", "only a person can take", "working list", "merge"] {
            assert!(!description.contains(method), "write_note composes: {method:?}");
            assert!(!SUMMARY_ABOUT.contains(method), "summary.about composes: {method:?}");
        }
        // T-859: a pull request's address under the heading is the
        // ticket's, said where the agent writes it and where it reads it.
        assert!(
            SUMMARY_ABOUT.contains("pull request's address on a plain line there"),
            "{SUMMARY_ABOUT}"
        );
        assert!(description.contains("PR's address on a plain line there"), "{description}");
    }

    /// T-916: the crown's own view says what it is for before how it is
    /// woken: the person's prompts are its brief beside an empty
    /// description, the crown can file and start a ticket whose work a
    /// session of its own does. No kind of work is classified and no choice
    /// steered (T-930); the receipts keep the wake words alone.
    #[test]
    fn the_crown_s_own_view_says_what_the_crown_is_for_first() {
        let view = crown_view();
        assert!(view.starts_with(CROWN_ROLE) && view.contains(CROWN_WAKES), "{view}");
        // T-1573: the shapes `propose_change` takes ride with the rules, last.
        assert!(view.ends_with(&format!("{CROWN_WAKES}\n\n{CHANGE_SHAPES}")), "{view}");
        lint_tool_text(CHANGE_SHAPES).unwrap();
        for words in [
            "wears the board's crown",
            "this session's prompts",
            "an empty description holds nothing up",
            "create_ticket files a ticket whose description is its agent's brief",
            "start_agent starts that agent, a session of its own",
            "the board wakes this session",
            // T-1072: the receipt-as-seen contract, said once, where the
            // filing and the start that follows it are.
            "create_ticket's for the ticket it files, carries that ticket's seen",
        ] {
            assert!(CROWN_ROLE.contains(words), "CROWN_ROLE says {words:?}");
        }
        assert!(!CROWN_ROLE.contains("a fix, a feature"), "no kind of work is classified");
        // T-930: what the tools do, never which work goes to them.
        for steer in ["For work the person asks for", "is the crown's, done here"] {
            assert!(!CROWN_ROLE.contains(steer), "CROWN_ROLE steers: {steer:?}");
        }
        assert_eq!(lint_tool_text(CROWN_ROLE), Ok(()));
        assert!(!CROWN_WAKES.contains(CROWN_ROLE), "the receipts do not repeat it");
    }

    #[test]
    fn crown_view_with_inlines_global_then_board_and_caps_each_at_16_kib() {
        assert_eq!(crown_view_with(None, None), crown_view());
        assert_eq!(
            crown_view_with(
                Some(CrownDocInput { path: "/s/CROWN.md", text: "  \n\t " }),
                Some(CrownDocInput { path: "/r/.mesimon/CROWN.md", text: "" }),
            ),
            crown_view(),
            "empty and whitespace files add zero bytes"
        );

        let both = crown_view_with(
            Some(CrownDocInput { path: "/state/CROWN.md", text: "Keep scopes small.\n" }),
            Some(CrownDocInput { path: "/repo/.mesimon/CROWN.md", text: "Run cargo ut.\n" }),
        );
        let g =
            both.find("Global crown instructions (/state/CROWN.md):\nKeep scopes small.").unwrap();
        let b = both
            .find("Board crown instructions (/repo/.mesimon/CROWN.md):\nRun cargo ut.")
            .unwrap();
        assert!(g > CROWN_ROLE.len() && g < b, "{both}");

        let exact = "x".repeat(CROWN_DOC_MAX_BYTES);
        let view =
            crown_view_with(None, Some(CrownDocInput { path: "/board/CROWN.md", text: &exact }));
        assert!(view.ends_with(&exact));
        assert!(!crown_doc_truncated(&exact));

        // Over-cap multibyte UTF-8 cuts on a char boundary and names the resolved path.
        let long = format!("x{}", "א".repeat(CROWN_DOC_MAX_BYTES));
        let capped =
            crown_view_with(Some(CrownDocInput { path: "/state/CROWN.md", text: &long }), None);
        assert!(
            capped.contains(&format!(
                "(/state/CROWN.md, {} bytes; first {} bytes shown inline)",
                long.len(),
                CROWN_DOC_MAX_BYTES - 1
            )),
            "{capped}"
        );
    }

    /// T-862: a hand on the crown's own ticket is its road to the person,
    /// said once with why: the person reads the board, not the pane. A crown
    /// that only said it in its pane was missed. T-930 cut the rule's form
    /// (raise it before the turn ends, name the ticket in one line).
    #[test]
    fn the_crown_is_told_a_hand_is_its_road_to_the_person() {
        assert!(CROWN_WAKES.ends_with(PERSONS_STEPS), "the wake words end on the road");
        for words in [
            "raise_hand on the crown's own ticket is this session's road to the person",
            "holds up to nine open hands at once (one per item left to the person)",
            "counts in the board's attention",
            "not this session's pane",
            "any step, edit, cleanup or choice left to a person in this session's words alone",
            "(even non-blocking or in an active exchange)",
            "ends unheard and reads as done",
            "Each hand stays until the person lowers it or this session withdraws it.",
        ] {
            assert!(PERSONS_STEPS.contains(words), "PERSONS_STEPS says {words:?}");
        }
        // T-930: the road is said, not what to raise or in what words.
        for form in ["naming the", "in one line", "before the turn ends"] {
            for text in [PERSONS_STEPS, PERSONS_PLANS, PERSONS_QUESTIONS] {
                assert!(!text.contains(form), "{form:?} tells the form in {text:?}");
            }
        }
        assert_eq!(lint_tool_text(PERSONS_STEPS), Ok(()));
    }

    /// T-1555: `raise_hand`'s always-in-context description states multi-hand
    /// capacity, non-blocking cross-turn persistence, and that pane-only text
    /// (including small non-blocking items and active exchanges) puts nothing
    /// on the board and reads as done, within `MAX_TOOL_BYTES` and `T-930`.
    #[test]
    fn raise_hand_describes_multiple_open_items_and_off_board_pane_text() {
        let registry = tools();
        let tool = registry.iter().find(|t| t["name"] == "raise_hand").unwrap();
        let description = tool["description"].as_str().unwrap();
        for words in [
            "up to nine open at once, one per item left to the person",
            "stops no turn and stays across turns",
            "until the person lowers it or this session withdraws it",
            "Same open words return that hand and age",
            "receipt has id and count",
            "wakes the crown and comes down once told",
            "Pane text is not on the board",
            "any step, edit, cleanup or choice left only there (even non-blocking or in an active exchange) reads as done",
            "an ordinary finished turn already does",
        ] {
            assert!(description.contains(words), "raise_hand says {words:?}: {description}");
        }
        for steer in ["call raise_hand", "when blocked", "before ending", "fire alarm"] {
            assert!(!description.to_lowercase().contains(steer), "{steer:?} steers: {description}");
        }
        assert_eq!(lint_tool_text(description), Ok(()));
        // T-1780: a hand's link is only a link. `context_url` and
        // `forge_target` are no longer offered (an older agent's are still
        // read: `raise_hand_takes_an_older_agents_link_fields`).
        let ask = &tool["inputSchema"]["properties"]["ask"]["properties"];
        assert_eq!(ask["url"]["description"], "Optional clickable link.");
        let fields: Vec<&String> = ask.as_object().unwrap().keys().collect();
        assert_eq!(fields, ["command", "detail", "kind", "options", "recommend", "url", "why"]);
        let bytes = serde_json::to_string(tool).unwrap().len();
        assert_eq!(RAISE_HAND_MAX_BYTES, 1690);
        for field in ["kind", "detail", "command"] {
            assert_eq!(lint_tool_text(ask[field]["description"].as_str().unwrap()), Ok(()));
        }
        assert!(
            bytes <= RAISE_HAND_MAX_BYTES,
            "raise_hand is {bytes} bytes, cap is {RAISE_HAND_MAX_BYTES}"
        );
    }

    /// T-582: a plan past the brief stays a person's, said in the tool, the
    /// receipt's clause and the wake words alike; the tool names where the
    /// plan is read, the feedback row a change goes in by (T-943), and every
    /// outcome its receipt can carry.
    #[test]
    fn the_crown_is_told_which_plans_are_a_person_s() {
        let registry = tools();
        let tool = registry.iter().find(|t| t["name"] == "accept_plan").unwrap();
        let description = tool["description"].as_str().unwrap();
        for text in [description, PERSONS_PLANS, CROWN_WAKES] {
            for case in ["past", "a person's"] {
                assert!(text.contains(case), "{case:?} is named in {text:?}");
            }
        }
        assert!(!PERSONS_PLANS.contains("would change"), "the crown sends a plan back (T-943)");
        for words in [
            "crown only",
            "an agent the crown started",
            "needs_you.request",
            "needs_you.plan",
            "default row",
            "With change (Claude or agy)",
            "feedback row, Tell Claude what to change",
        ] {
            assert!(description.contains(words), "accept_plan says {words:?}");
        }
        for outcome in ["accepted", "input_sent", "queued", "unknown"] {
            assert!(description.contains(outcome), "accept_plan names {outcome}");
        }
        lint_tool_text(description).unwrap();
    }

    /// T-569: a person's question stays a person's. mesimon does not read
    /// the words; the crown is told which questions are not its to answer,
    /// in the tool, the receipt's clause and the wake words alike.
    #[test]
    fn the_crown_is_told_which_questions_are_a_person_s() {
        let registry = tools();
        let tool = registry.iter().find(|t| t["name"] == "answer_agent").unwrap();
        let description = tool["description"].as_str().unwrap();
        for text in [description, PERSONS_QUESTIONS, CROWN_WAKES] {
            for case in [
                "secrets or credentials",
                "spend or quota",
                "destructive or irreversible",
                "deleting, force-pushing, publishing, sending to people",
                "leaves open",
                "scope beyond",
            ] {
                assert!(text.contains(case), "{case:?} is named in {text:?}");
            }
            // T-571: a batch is submitted whole.
            assert!(text.contains("submitted whole"), "the batch rule is named in {text:?}");
        }
        for words in ["crown only", "an agent the crown started", "needs_you.request"] {
            assert!(description.contains(words), "answer_agent says {words:?}");
        }
        for outcome in ["answered", "input_sent", "unknown"] {
            assert!(description.contains(outcome), "answer_agent names {outcome}");
        }
        lint_tool_text(description).unwrap();
    }

    /// T-590: the crown archives only where a person lets it. The tool
    /// stays, says it is gated, and the crown is told a finished worker's
    /// ticket goes to the done column first; all three inside the cap and
    /// the lint.
    #[test]
    fn the_crown_is_told_archiving_is_a_person_s_unless_let() {
        let registry = tools();
        let tool = |name: &str| registry.iter().find(|t| t["name"] == name).unwrap().clone();
        let archive = tool("archive_ticket");
        let description = archive["description"].as_str().unwrap();
        for words in ["crown only", "Crown archives tickets", "off unless a person turned it on"] {
            assert!(description.contains(words), "archive_ticket says {words:?}");
        }
        let sleep = tool("sleep_agent");
        let sleep = sleep["description"].as_str().unwrap();
        assert!(sleep.contains("move_ticket then closes its ticket in the done column"), "{sleep}");
        assert!(sleep.contains("where the board lets it"), "{sleep}");
        // T-1104: a watch hands the park to the crown with the wake.
        assert!(sleep.contains("an agent the crown started or one on a ticket it watches"));
        assert!(CROWN_WAKES.contains("while watched, sleep_agent parks its agent"));
        for words in [
            "A merged branch's ticket is admitted to the board's done column",
            "Settings → Agents → Crown archives tickets is off, archiving it is a person's",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
        for text in [description, sleep, CROWN_WAKES] {
            lint_tool_text(text).unwrap();
        }
    }

    /// T-919: the crown's train hold names the state it asks for — a word,
    /// hold or return, never a toggle or an optional flag — with the key and
    /// the stamp every keyed writer needs; the description says what a hold
    /// does and does not do, and `CROWN_WAKES` says what it does to the train
    /// (T-930: not the review it serves). Inside the cap and the lint, on the
    /// top rung.
    #[test]
    fn the_crown_holds_a_ticket_out_of_the_train_by_name() {
        let base = json!({ "key": " T-4 ", "action": "hold", "seen": "abc" });
        assert_eq!(
            parse_tool_call("hold_ticket", &base),
            Ok(ToolCall::HoldTicket { key: "T-4".into(), hold: true, seen: "abc".into() })
        );
        assert_eq!(
            parse_tool_call(
                "hold_ticket",
                &json!({ "key": "T-4", "action": " return ", "seen": "abc" })
            ),
            Ok(ToolCall::HoldTicket { key: "T-4".into(), hold: false, seen: "abc".into() })
        );
        for missing in ["key", "action", "seen"] {
            let mut args = base.clone();
            args.as_object_mut().unwrap().remove(missing);
            assert!(parse_tool_call("hold_ticket", &args).is_err(), "{missing} is required");
        }
        for bad in [json!("toggle"), json!(true), json!(""), json!("Hold")] {
            let mut args = base.clone();
            args["action"] = bad.clone();
            assert!(parse_tool_call("hold_ticket", &args).is_err(), "action {bad} refused");
        }
        let registry = tools();
        let hold = registry.iter().find(|t| t["name"] == "hold_ticket").unwrap();
        let description = hold["description"].as_str().unwrap();
        for words in [
            "crown only",
            "as t on its page does",
            "neither merges its branch nor asks a rebase",
            "its delivery wakes this session for review",
            "nothing merges at once",
            "no merge is undone",
            "on a merged branch it holds the commits to come",
            "a return of a person's hold",
            "held reads crown or person",
        ] {
            assert!(description.contains(words), "hold_ticket says {words:?}");
        }
        assert_eq!(hold["inputSchema"]["required"], json!(["key", "action", "seen"]));
        assert_eq!(tier_needed_by_tool("hold_ticket"), Some(AgentTools::Full));
        assert!(agent_allows(&Command::AgentHoldTicket {
            key: "T-1".into(),
            hold: true,
            seen: None
        }));
        assert!(!agent_allows(&Command::SetManualMerge { id: ulid::Ulid::nil(), on: false }));
        // T-930: what the tool says is said there alone; the wake words add
        // the train's timing and that a held ticket still takes words.
        for words in [
            "it may land a branch as soon as its agent delivers",
            "ask_agent's words still land on one hold_ticket holds",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
        assert!(!CROWN_WAKES.contains("reviews before it lands"), "the review is the crown's own");
        for text in [description, CROWN_WAKES] {
            lint_tool_text(text).unwrap();
        }
        assert!(serde_json::to_string(hold).unwrap().len() <= MAX_TOOL_BYTES);
    }

    /// T-1573 (R5), T-1836: `propose_change` is the crown's, behind its
    /// switch, and says it writes nothing: the person approves or rejects
    /// the whole proposal. Its changes
    /// pass to the daemon as sent; the shapes are the crown's `get_ticket
    /// full` and `help`'s, never this definition's.
    #[test]
    fn propose_change_says_it_writes_nothing_and_takes_the_changes_as_sent() {
        let changes = json!([{ "column": "QA", "add": { "after": "REVIEW" } }]);
        let args = json!({ "reason": " A QA lane ", "changes": changes, "seen": "abc" });
        assert_eq!(
            parse_tool_call("propose_change", &args).unwrap(),
            ToolCall::ProposeChange {
                reason: "A QA lane".into(),
                why: String::new(),
                changes: changes.as_array().unwrap().clone(),
                seen: "abc".into(),
                id: None,
            }
        );
        for (key, bad) in [
            ("changes", json!({})),
            ("changes", Value::Null),
            ("seen", json!("")),
            ("reason", json!(1)),
        ] {
            let mut a = args.clone();
            a[key] = bad.clone();
            assert!(parse_tool_call("propose_change", &a).is_err(), "{key} {bad} refused");
        }
        let registry = tools();
        let tool = registry.iter().find(|t| t["name"] == "propose_change").unwrap();
        let description = tool["description"].as_str().unwrap();
        for words in [
            "crown only, if the board lets it: Crown proposes setup",
            "writes nothing",
            "approves or rejects it whole, with an optional note",
            "Only approval changes the board",
            "Changed targets block approval",
            "approved or rejected",
            "the proposal waits for renewal by id (even unchanged) or lower_hand(id, revision, reason, operation)",
        ] {
            assert!(description.contains(words), "propose_change says {words:?}");
        }
        // T-1836: a proposal is decided whole; nothing in it is skipped.
        assert!(!description.contains("skip"), "{description}");
        assert!(!CHANGE_SHAPES.contains("why of its own"));
        assert_eq!(tool["inputSchema"]["required"], json!(["reason", "changes", "seen"]));
        assert_eq!(tier_needed_by_tool("propose_change"), Some(AgentTools::Full));
        lint_tool_text(description).unwrap();
        let bytes = serde_json::to_string(tool).unwrap().len();
        assert!(bytes <= 840, "propose_change is {bytes} bytes");
        for shape in ["\"crown_doc\"", "\"default_tier\"", "\"rename\"", "\"remove\":true"] {
            assert!(CHANGE_SHAPES.contains(shape), "{shape}");
        }
    }

    /// T-1068: a worker under a crown reads what its turn's end already
    /// tells the crown, each case as `crownwake` judges it, and still reads
    /// that raise_hand wakes the crown and lights the card; facts, linted,
    /// and nothing that says the pane is forwarded or when to raise a hand.
    /// A finish names every field of `crownwake::Pending::busy`, the train
    /// holds a finish as well as a delivery, and the rebase clause promises
    /// no merge (review of 769f1f7c).
    #[test]
    fn a_worker_under_a_crown_reads_what_its_turn_end_tells_the_crown() {
        lint_tool_text(WORKER_UNDER_CROWN).unwrap();
        lint_tool_text(HELPER_UNDER_CROWN).unwrap();
        for words in [
            "Words in the pane reach no one.",
            "The board tells the crown of a turn's end by itself",
            "not the pane's words",
            "new commits as delivered",
            "a turn the crown's words started as their answer",
            "any other turn as finished, only while nothing else is pending on this ticket",
            // `Pending::busy`, one per field: words, turn, hand, dialog, merge_step.
            "no words waiting for this session",
            "no other turn running",
            "no hand up",
            "no question or plan open",
            "no merge step under way",
            // `Due::Hold`, then `hear_deferred`.
            "a delivery or a finish is told at the merge, or once the train will not take it",
            "A turn on the board's rebase ask is not told by itself; a merge after it is.",
            "raise_hand on this ticket wakes the crown and lights the card.",
        ] {
            assert!(WORKER_UNDER_CROWN.contains(words), "{words:?}");
        }
        for advice in ["no need", "unnecessary", "instead of raise_hand", "only when", "forwarded"]
        {
            assert!(!WORKER_UNDER_CROWN.contains(advice), "{advice:?} reads as advice");
        }
        for overclaim in ["every turn", "rebase ask at the merge", "pane's words reach"] {
            assert!(!WORKER_UNDER_CROWN.contains(overclaim), "{overclaim:?} claims too much");
        }
    }

    /// T-969: `get_ticket` names the crown's two reads and the switches
    /// that gate them, its `about` lines say what each number is and what
    /// it is not, and `ask_agent` says what a `/` text becomes; all facts,
    /// inside the cap and the lint, and none says when to act on a number.
    #[test]
    fn the_crown_reads_context_and_cost_and_a_slash_is_a_command() {
        let registry = tools();
        let get = registry.iter().find(|t| t["name"] == "get_ticket").unwrap();
        let description = get["description"].as_str().unwrap();
        assert!(description.contains("context and cost under Crown reads context / cost"));
        let ask = registry.iter().find(|t| t["name"] == "ask_agent").unwrap();
        let text = ask["inputSchema"]["properties"]["text"]["description"].as_str().unwrap();
        assert!(text.contains("one led by / is typed and entered as a command"), "{text}");
        lint_tool_text(text).unwrap();
        for (about, words) in [
            (CONTEXT_ABOUT, ["not the engine's own counter", "compacted", "window is unknown"]),
            (COST_ABOUT, ["the board's estimate, not a bill", "list price", "unpriced"]),
        ] {
            lint_tool_text(about).unwrap();
            for w in words {
                assert!(about.contains(w), "{w:?} in {about:?}");
            }
            for advice in ["compact", "worth", "budget", "stop", "spend less", "before"] {
                let lower = about.to_lowercase().replace("compacted", "").replace("compaction", "");
                assert!(!lower.contains(advice), "{advice:?} reads as advice in {about:?}");
            }
        }
        for t in [get, ask] {
            assert!(serde_json::to_vec(t).unwrap().len() <= MAX_TOOL_BYTES);
        }
    }

    /// T-712: the crown watches a ticket it did not start only where a person
    /// lets it. The tool parses like its keyed siblings, says it is gated and
    /// what it wakes for, and `CROWN_WAKES` says a loop that polls holds the
    /// train and the wake; all inside the cap and the lint.
    /// T-973: `expect_secs` is whole seconds, 1 to a day, on both keyed
    /// starters; `sample_agent` takes a key alone, sits on the read rung,
    /// and says what the reading is and is not; the rules say what the
    /// expectation does, once.
    #[test]
    fn the_crown_expects_a_turn_and_samples_its_worker() {
        let start = |extra: Value| {
            let mut args = json!({ "key": "T-4", "seen": "abc", "workspace": "worktree" });
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            parse_tool_call("start_agent", &args)
        };
        let expect = |r: Result<ToolCall, String>| match r {
            Ok(ToolCall::StartAgent { expect_secs, .. }) => Ok(expect_secs),
            Ok(other) => panic!("{other:?}"),
            Err(e) => Err(e),
        };
        assert_eq!(expect(start(json!({}))), Ok(None));
        assert_eq!(expect(start(json!({ "expect_secs": null }))), Ok(None));
        assert_eq!(expect(start(json!({ "expect_secs": 1 }))), Ok(Some(1)));
        assert_eq!(expect(start(json!({ "expect_secs": 86_400 }))), Ok(Some(86_400)));
        for bad in [json!(0), json!(-5), json!(1.5), json!("60"), json!(86_401)] {
            let e = expect(start(json!({ "expect_secs": bad }))).unwrap_err();
            assert!(e.contains("expect_secs is whole seconds, 1 to 86400"), "{e}");
        }
        match parse_tool_call(
            "ask_agent",
            &json!({ "key": "T-4", "text": "go", "seen": "abc", "expect_secs": 600 }),
        ) {
            Ok(ToolCall::AskAgent { expect_secs, .. }) => assert_eq!(expect_secs, Some(600)),
            other => panic!("{other:?}"),
        }
        let registry = tools();
        let tool = |name: &str| registry.iter().find(|t| t["name"] == name).unwrap().clone();
        for name in ["start_agent", "ask_agent"] {
            let p = &tool(name)["inputSchema"]["properties"]["expect_secs"];
            assert_eq!(p, &json!({ "type": "integer" }), "{name}: a bare property");
        }
        assert_eq!(
            parse_tool_call("sample_agent", &json!({ "key": " T-4 " })),
            Ok(ToolCall::SampleAgent { key: "T-4".into() })
        );
        assert!(parse_tool_call("sample_agent", &json!({})).is_err(), "key");
        let sample = tool("sample_agent");
        assert_eq!(sample["inputSchema"]["required"], json!(["key"]));
        assert_eq!(tier_needed_by_tool("sample_agent"), Some(AgentTools::Read));
        let description = sample["description"].as_str().unwrap();
        for words in [
            "crown only",
            "Crown samples agents",
            "turn_secs, the tool in flight",
            "the last 40 rows of its pane",
            "Only an agent the crown started",
            "not the agent's own count",
            "not proof that it is stuck or progressing",
            "the agent is sent nothing",
        ] {
            assert!(description.contains(words), "sample_agent says {words:?}");
        }
        for words in [
            "expect_secs is how long the turn their words start is expected to take",
            "woken once (has run its turn N min, past the M it expected)",
            "carries overrun (expected_secs, running_secs) until that turn ends",
            "The board stops, parks and moves nothing for it",
            "A restart of the board keeps an expectation whose turn has begun only where it finds that same turn still running by the engine's own id for it; one it cannot find goes",
            "sample_agent reads a worker the crown started as the board sees it",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES says {words:?}");
        }
    }

    #[test]
    fn the_crown_watches_where_a_person_lets_it() {
        assert_eq!(
            parse_tool_call("watch_ticket", &json!({ "key": " T-4 ", "seen": "abc" })),
            Ok(ToolCall::WatchTicket { key: "T-4".into(), unwatch: false, seen: "abc".into() })
        );
        assert_eq!(
            parse_tool_call(
                "watch_ticket",
                &json!({ "key": "T-4", "seen": "abc", "unwatch": true })
            ),
            Ok(ToolCall::WatchTicket { key: "T-4".into(), unwatch: true, seen: "abc".into() })
        );
        assert!(parse_tool_call("watch_ticket", &json!({ "key": "T-4" })).is_err(), "seen");
        assert!(parse_tool_call("watch_ticket", &json!({ "seen": "abc" })).is_err(), "key");
        assert!(
            parse_tool_call("watch_ticket", &json!({ "key": "T-4", "seen": "a", "unwatch": "y" }))
                .is_err(),
            "unwatch is a boolean"
        );
        let registry = tools();
        let watch = registry.iter().find(|t| t["name"] == "watch_ticket").unwrap();
        let description = watch["description"].as_str().unwrap();
        for words in [
            "crown only",
            "Crown watches tickets",
            "on unless a person turned it off",
            "gets ask_agent's words and sleep_agent's park as one the crown started does",
            "delivers, finishes a turn, raises its hand or is merged",
            "ends when, after a merge under it, none of get_ticket's prs is still open, or with unwatch",
            "A loop that polls holds the merge train and the wake",
            // T-1995: what the end of a watch leaves the crown.
            "Its merged prs' deploys and failed pipelines wake it after",
        ] {
            assert!(description.contains(words), "watch_ticket says {words:?}");
        }
        assert!(!description.contains("Asked to wait"), "the script is the crown's own");
        assert_eq!(watch["inputSchema"]["required"], json!(["key", "seen"]));
        assert_eq!(tier_needed_by_tool("watch_ticket"), Some(AgentTools::Full));
        // A committed branch that lingers is heard without a watch (T-1362).
        // T-927: a crown's hold subscribes as a watch does.
        assert!(CROWN_WAKES.contains(
            "Other news from a ticket a person started wakes this session once watch_ticket watches it or \
             hold_ticket holds it"
        ));
        assert!(CROWN_WAKES.contains("a loop that polls included, holds the merge train"));
        for text in [description, CROWN_WAKES] {
            lint_tool_text(text).unwrap();
        }
    }

    /// T-568: the crown learns where an ask of its that never went is read.
    #[test]
    fn the_crown_is_told_where_a_dropped_ask_is_read() {
        for words in ["dropped (by a person, the agent's side or the board", "none of them resent"]
        {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
    }

    /// T-1073: a title is described as what the card shows a person, and a
    /// person's own title or naming style as theirs; nothing caps, counts or
    /// rewrites it, so a long title the person gives passes whole.
    #[test]
    fn a_title_is_the_cards_and_the_persons_style_is_theirs() {
        let registry = tools();
        for name in ["create_ticket", "rename_ticket"] {
            let tool = registry.iter().find(|t| t["name"] == name).unwrap();
            let title = &tool["inputSchema"]["properties"]["title"];
            assert_eq!(title["type"], "string");
            assert!(title.get("maxLength").is_none(), "{name}: no cap");
            let d = title["description"].as_str().unwrap();
            for words in
                ["short line the card shows a person", "naming style the person gives is theirs"]
            {
                assert!(d.contains(words), "{name}'s title says {words:?}: {d}");
            }
            assert!(!d.chars().any(|c| c.is_ascii_digit()), "{name}: no number in {d:?}");
            assert_eq!(lint_tool_text(d), Ok(()));
        }
        let create = registry.iter().find(|t| t["name"] == "create_ticket").unwrap();
        let d = create["inputSchema"]["properties"]["title"]["description"].as_str().unwrap();
        assert!(d.contains("the detail goes in description"), "{d}");
        let long = "a".repeat(40) + &" word".repeat(60);
        match parse_tool_call("create_ticket", &json!({ "title": long.clone() })) {
            Ok(ToolCall::CreateTicket { title, .. }) => assert_eq!(title, long),
            other => panic!("{other:?}"),
        }
        match parse_tool_call(
            "rename_ticket",
            &json!({ "key": "T-4", "title": long.clone(), "seen": "a" }),
        ) {
            Ok(ToolCall::RenameTicket { title, .. }) => assert_eq!(title, long),
            other => panic!("{other:?}"),
        }
    }

    /// T-2036: with `helper`, four of the crown's tools are about a helper of
    /// the ticket, a command of their own on the wire; what a helper has no
    /// use for is refused, and nothing a call names is dropped in silence.
    #[test]
    fn four_crown_tools_take_a_helper_and_refuse_what_is_not_its() {
        let call = |tool: &str, args: Value| parse_tool_call(tool, &args);
        let helper = |tier: Option<&str>, seen: Option<&str>, act: HelperAct| ToolCall::Helper {
            key: "T-4".into(),
            helper: "reviewer".into(),
            tier: tier.map(str::to_string),
            seen: seen.map(str::to_string),
            act,
        };
        assert_eq!(
            call(
                "start_agent",
                json!({"key": "T-4", "seen": "s", "helper": " reviewer ", "tier": "astra",
                       "text": "the auth part", "expect_secs": 60})
            ),
            Ok(helper(
                Some("astra"),
                Some("s"),
                HelperAct::Start { text: "the auth part".into(), expect_secs: Some(60) }
            ))
        );
        assert_eq!(
            call("start_agent", json!({"key": "T-4", "seen": "s", "helper": "reviewer"})),
            Ok(helper(
                None,
                Some("s"),
                HelperAct::Start { text: String::new(), expect_secs: None }
            ))
        );
        assert_eq!(
            call(
                "ask_agent",
                json!({"key": "T-4", "seen": "s", "helper": "reviewer", "text": "go", "deliver": "now"})
            ),
            Ok(helper(
                None,
                Some("s"),
                HelperAct::Ask {
                    text: "go".into(),
                    plan: false,
                    deliver: Deliver::Now,
                    expect_secs: None
                }
            ))
        );
        assert_eq!(
            call("sleep_agent", json!({"key": "T-4", "seen": "s", "helper": "reviewer"})),
            Ok(helper(None, Some("s"), HelperAct::Sleep))
        );
        assert_eq!(
            call("sample_agent", json!({"key": "T-4", "helper": "reviewer", "tier": "astra"})),
            Ok(helper(Some("astra"), None, HelperAct::Sample))
        );
        for (tool, args, words) in [
            ("start_agent", json!({"helper": "r", "plan": true}), "plan goes without helper"),
            ("start_agent", json!({"helper": "r", "plan": false}), "plan goes without helper"),
            // Blank is no name, and never the ticket's own agent's.
            ("start_agent", json!({"helper": "   ", "workspace": "worktree"}), "helper is blank"),
            ("ask_agent", json!({"helper": " \n", "text": "x"}), "helper is blank"),
            ("sleep_agent", json!({"helper": ""}), "helper is blank"),
            ("sample_agent", json!({"helper": "\t"}), "helper is blank"),
            (
                "start_agent",
                json!({"helper": "r", "workspace": "worktree"}),
                "workspace goes without helper",
            ),
            ("start_agent", json!({"workspace": "worktree", "text": "x"}), "text goes with helper"),
            ("start_agent", json!({}), "workspace is required"),
            ("ask_agent", json!({"text": "x", "tier": "astra"}), "it goes with helper"),
            ("sleep_agent", json!({"tier": "astra"}), "it goes with helper"),
            ("sample_agent", json!({"tier": "astra"}), "it goes with helper"),
            ("sleep_agent", json!({"helper": 3}), "helper must be a string"),
        ] {
            let mut args = args;
            args["key"] = json!("T-4");
            args["seen"] = json!("s");
            let said = call(tool, args.clone()).unwrap_err();
            assert!(said.contains(words), "{tool} {args}: {said}");
        }
        assert!(call("sleep_agent", json!({"key": "T-4", "helper": "r"})).is_err(), "seen");

        let sample = Command::AgentHelper {
            key: "T-4".into(),
            helper: "r".into(),
            tier: None,
            seen: None,
            act: HelperAct::Sample,
        };
        let mut sleep = sample.clone();
        if let Command::AgentHelper { act, .. } = &mut sleep {
            *act = HelperAct::Sleep;
        }
        assert_eq!(tier_needed_by(&sample), Some(AgentTools::Read));
        assert_eq!(tier_needed_by(&sleep), Some(AgentTools::Full));
        assert!(!helper_admits(&sample), "a helper samples and starts no other");
        for tool in tools() {
            let name = tool["name"].as_str().unwrap();
            let takes = ["start_agent", "ask_agent", "sleep_agent", "sample_agent"].contains(&name);
            let props = &tool["inputSchema"]["properties"];
            assert_eq!(props.get("helper").is_some(), takes, "{name}");
        }
        assert!(CHANGE_SHAPES.contains(r#"{"helper":"<name>","remove":true}"#));
    }

    /// T-583: the crown names a workspace where it files and where it
    /// starts, the two tools say so inside the cap and the lint, and the
    /// receipt says why. A worker's `create_ticket` needs none.
    #[test]
    fn the_crown_chooses_a_workspace_on_purpose() {
        let registry = tools();
        let tool = |name: &str| registry.iter().find(|t| t["name"] == name).unwrap().clone();
        let start = tool("start_agent");
        // T-2036: a helper takes no workspace, so the parser asks for it.
        assert_eq!(start["inputSchema"]["required"], json!(["key", "seen"]));
        assert_eq!(start["inputSchema"]["properties"]["workspace"]["type"], "string");
        let description = start["description"].as_str().unwrap();
        for words in [
            "in workspace",
            "an unstarted ticket takes it",
            "a worktree or parked agent keeps its own",
            "An exited agent wakes only if crown-owned",
            "takes ownership of a parked agent",
        ] {
            assert!(description.contains(words), "start_agent says {words:?}");
        }
        // T-973 paid for `expect_secs` with the tool's shared-checkout clause:
        // the rules say it, and the refusal names the holder.
        assert!(CROWN_WAKES.contains("refused while another ticket's agent holds it"));
        let create = tool("create_ticket");
        assert_eq!(create["inputSchema"]["required"], json!(["title"]), "optional for a worker");
        let field = create["inputSchema"]["properties"]["workspace"]["description"].as_str();
        assert_eq!(field, Some("worktree|shared_checkout; crown: required."));
        let list = tool("list_board");
        assert!(list["description"].as_str().unwrap().contains("checkout_held_by"));
        for t in [&start, &create, &list] {
            lint_tool_text(t["description"].as_str().unwrap()).unwrap();
            for p in t["inputSchema"]["properties"].as_object().unwrap().values() {
                if let Some(d) = p["description"].as_str() {
                    lint_tool_text(d).unwrap();
                }
            }
            let bytes = serde_json::to_vec(t).unwrap().len();
            assert!(
                bytes <= tool_cap(t["name"].as_str().unwrap()),
                "{} is {bytes} bytes",
                t["name"]
            );
        }
        for words in [
            "A workspace is worktree (the ticket's own branch, merged later)",
            "shared_checkout (the repository's own checkout; refused while another ticket's agent \
             holds it, awake, stopping or queued to start; safely parked agents release it)",
            "first prompt is its ticket's title and description",
            "wakes that agent",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
    }

    /// T-600, T-601: the crown's ask has three levels, `deliver`'s words,
    /// and the default waits for idle; the tool and the wake text say what
    /// each one does, inside the cap and the lint.
    #[test]
    fn ask_agent_says_what_each_level_does() {
        let registry = tools();
        let t = registry.iter().find(|t| t["name"] == "ask_agent").unwrap();
        let deliver = &t["inputSchema"]["properties"]["deliver"];
        assert_eq!(deliver["type"], "string");
        for d in Deliver::ALL {
            assert!(deliver["description"].as_str().unwrap().contains(d.word()), "{d:?}");
        }
        assert!(t["inputSchema"]["properties"].get("now").is_none(), "one shape: deliver");
        let required = t["inputSchema"]["required"].as_array().unwrap();
        assert!(!required.iter().any(|r| r == "deliver"), "deliver is optional");
        let bytes = serde_json::to_vec(t).unwrap().len();
        assert!(bytes <= MAX_TOOL_BYTES, "ask_agent is {bytes} bytes");
        for words in [
            "wait for the agent's idle by default (deliver idle)",
            "With deliver now they are sent at once",
            "a working agent reads them at its running turn's next tool step",
            "With deliver immediately, Claude Code's own send-now",
            "before its running tool call ends, that call moved to the background",
            "Neither goes while the agent stands at a dialog",
            "The receipt's asked and get_ticket's say",
            "sent (out, no receipt of the agent's yet)",
            "refused while that one is out",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES names {words:?}");
        }
        assert_eq!(lint_tool_text(CROWN_WAKES), Ok(()));
    }

    #[test]
    fn ticket_creation_guidance_is_bounded_and_descriptive() {
        let registry = tools();
        for (name, concepts) in [
            (
                "create_ticket",
                vec![
                    "for a session of its own, not this one",
                    "the user chooses tickets",
                    "Agents cannot delete tickets",
                ],
            ),
            (
                "list_board",
                vec![
                    // T-467: where a new ticket's column is chosen from.
                    "what each column is for in the user's words (column_descriptions)",
                ],
            ),
            ("get_ticket", vec!["the columns move_ticket accepts and what each is for"]),
            // T-537: a crown that is not told the board wakes it goes
            // looking on its own, with a monitor that holds the wake.
            // T-920: a turn's end is the wake, and a wake is not a turn.
            ("start_agent", vec!["A turn's end wakes this session", "so nothing is polled"]),
            // T-550: which road the words take is the receipt's to say.
            (
                "ask_agent",
                vec![
                    "A turn ending after them wakes this session",
                    "gets them as deliver says",
                    "while its last ask is still outstanding",
                ],
            ),
        ] {
            let tool = registry.iter().find(|t| t["name"] == name).unwrap();
            let description = tool["description"].as_str().unwrap();
            for concept in concepts {
                assert!(description.contains(concept), "{name} lost guidance: {concept}");
            }
            // T-932: how to decide what to file is the person's, not the tools'.
            for method in [
                "pre-check",
                "duplicate",
                "sibling",
                "idea/list row",
                "Research belongs",
                "cleanup costs",
            ] {
                assert!(!description.contains(method), "{name} tells how to file: {method}");
            }
            lint_tool_text(description).unwrap();
            let bytes = serde_json::to_vec(tool).unwrap().len();
            let cap = tool_cap(name);
            assert!(bytes <= cap, "{name} is {bytes} bytes, cap is {cap}");
        }
    }

    /// T-459: an agent that does not know the board saved its approved plan
    /// saves it again by hand. The tool it would do that with is where it
    /// learns the note already exists.
    #[test]
    fn write_note_says_the_plan_is_already_a_note() {
        let registry = tools();
        let tool = registry.iter().find(|t| t["name"] == "write_note").unwrap();
        let description = tool["description"].as_str().unwrap();
        assert!(description.contains("An accepted plan is a note already"), "{description}");
    }

    /// Descriptions describe; they do not instruct. This walks the tool
    /// definitions the way the model reads them — the top-level description and
    /// every parameter description.
    #[test]
    fn all_shipped_tool_text_passes_the_lint() {
        // Nested properties too (T-1606): raise_hand's `ask` carries its own.
        fn check(props: &Value, path: &str) {
            let Some(props) = props.as_object() else { return };
            for (k, v) in props {
                if let Some(d) = v["description"].as_str() {
                    lint_tool_text(d).unwrap_or_else(|e| panic!("{path}.{k}: {e}"));
                }
                check(&v["properties"], &format!("{path}.{k}"));
                check(&v["items"]["properties"], &format!("{path}.{k}[]"));
            }
        }
        let mut nested = 0;
        for t in tools() {
            let name = t["name"].as_str().unwrap();
            lint_tool_text(t["description"].as_str().unwrap()).unwrap();
            check(&t["inputSchema"]["properties"], name);
            nested += t["inputSchema"]["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, v)| v["properties"].is_object())
                .count();
        }
        assert!(nested > 0, "raise_hand's ask is a nested schema the lint reads");
    }

    #[test]
    fn the_lint_catches_what_it_is_for() {
        assert!(lint_tool_text("You must always move the ticket.").is_err());
        assert!(lint_tool_text("Never call this tool twice.").is_err());
        assert!(lint_tool_text("IMPORTANT: read this.").is_err());
        assert!(lint_tool_text("Returns the ticket this session is attached to.").is_ok());
    }

    /// The single largest available injection surface. There is no code path
    /// that sets it, and this is the test that keeps it that way.
    #[test]
    fn initialize_never_carries_instructions() {
        for p in [None, Some("2025-11-25"), Some("2026-07-28"), Some("nonsense")] {
            let v = initialize_result(p);
            assert!(v.get("instructions").is_none());
            assert!(!serde_json::to_string(&v).unwrap().contains("instructions"));
        }
    }

    /// Declaring `resources` is what makes Claude Code probe `skills/list`,
    /// which registers SKILL.md bodies into the system prompt. mesimon
    /// declares tools and nothing else.
    #[test]
    fn only_the_tools_capability_is_declared() {
        let caps = initialize_result(None)["capabilities"].clone();
        assert_eq!(caps, json!({ "tools": {} }));
    }

    #[test]
    fn protocol_is_echoed_when_known_and_pinned_when_not() {
        assert_eq!(initialize_result(Some("2025-06-18"))["protocolVersion"], "2025-06-18");
        assert_eq!(initialize_result(Some("2026-07-28"))["protocolVersion"], "2025-11-25");
        assert_eq!(initialize_result(None)["protocolVersion"], "2025-11-25");
    }

    /// A board with a column called `DO_NOT_SELF_APPROVE` would otherwise
    /// inject that string into every request of every session.
    #[test]
    fn no_column_name_can_reach_a_schema() {
        let blob = serde_json::to_string(&tools()).unwrap();
        assert!(!blob.contains("\"enum\""), "an enum in a schema is model-visible prose");
    }

    /// Gemini validates every array in an eager tool's declaration, including nested arrays.
    #[test]
    fn every_tool_schema_array_defines_items() {
        fn check(node: &Value, path: &str) {
            match node {
                Value::Object(fields) => {
                    if node["type"] == "array" {
                        assert!(!node["items"].is_null(), "{path} must define items");
                    }
                    for (key, value) in fields {
                        check(value, &format!("{path}.{key}"));
                    }
                }
                Value::Array(values) => {
                    for (index, value) in values.iter().enumerate() {
                        check(value, &format!("{path}[{index}]"));
                    }
                }
                _ => {}
            }
        }

        for tool in tools() {
            let name = tool["name"].as_str().unwrap();
            check(&tool["inputSchema"], &format!("{name}.inputSchema"));
        }
    }

    #[test]
    fn move_ticket_parses_and_refuses() {
        assert_eq!(
            parse_tool_call("move_ticket", &json!({"to_column": "REVIEW"})).unwrap(),
            ToolCall::MoveTicket {
                to_column: "REVIEW".into(),
                idempotency_key: None,
                key: None,
                before: None,
                seen: None
            }
        );
        assert_eq!(
            parse_tool_call(
                "move_ticket",
                &json!({"to_column": " REVIEW ", "idempotency_key": "k"})
            )
            .unwrap(),
            ToolCall::MoveTicket {
                to_column: "REVIEW".into(),
                idempotency_key: Some("k".into()),
                key: None,
                before: None,
                seen: None
            }
        );
        assert!(parse_tool_call("move_ticket", &json!({})).is_err());
        assert!(parse_tool_call("move_ticket", &json!({"to_column": "  "})).is_err());
        assert!(parse_tool_call("get_session", &json!({})).is_err());
    }

    #[test]
    fn no_argument_tools_ignore_arguments() {
        // `ticket` was never the argument's name: a session cannot address
        // another ticket by guessing a field. `key` is (T-411), and the
        // daemon judges it against the crown.
        assert_eq!(
            parse_tool_call("get_ticket", &json!({"ticket": "OTHER-9"})).unwrap(),
            ToolCall::GetTicket { key: None, full: false, plan: false }
        );
        assert_eq!(parse_tool_call("list_board", &json!(null)).unwrap(), ToolCall::ListBoard);
    }

    /// Every tool has a command, and every allowed command has a tool. A
    /// command an agent may send that no tool can reach would be a hole nobody
    /// is looking at. One more command than tools: `get_ticket`
    /// with a key rides its own command (T-411).
    #[test]
    fn every_tool_has_an_allowed_command() {
        let allowed = [
            Command::AgentGetTicket { full: false },
            Command::AgentReadTicket { key: "T-1".into(), full: false, plan: false },
            Command::AgentListBoard,
            Command::AgentMoveTicket {
                to_column: "X".into(),
                idempotency_key: None,
                key: None,
                before: None,
                seen: None,
            },
            Command::AgentReadNote { note: ulid::Ulid::nil(), key: None },
            Command::AgentReadAttachment {
                attachment: ulid::Ulid::nil(),
                key: None,
                offset: None,
                limit: None,
            },
            Command::AgentWriteNoteGuarded {
                note: ulid::Ulid::nil(),
                rev: "1:0123456789abcdef".into(),
                text: "x".into(),
                key: None,
            },
            Command::AgentEditNote {
                note: ulid::Ulid::nil(),
                rev: "1:0123456789abcdef".into(),
                old_text: "x".into(),
                new_text: "y".into(),
                key: None,
            },
            Command::AgentWriteNote { note: None, text: "x".into(), key: None },
            Command::AgentCreateTicket {
                title: "x".into(),
                column: None,
                description: None,
                tags: vec![],
                idempotency_key: None,
                tier: None,
                workspace: None,
            },
            Command::AgentTagTicket { name: "x".into(), group: None, remove: false, key: None },
            Command::AgentRaiseHand { reason: "x".into() },
            Command::AgentRenameTicket { key: "T-1".into(), title: "x".into(), seen: None },
            Command::AgentSetWorkspace {
                key: "T-1".into(),
                workspace: "worktree".into(),
                seen: None,
            },
            Command::AgentArchiveTicket { key: "T-1".into(), restore: false, seen: None },
            Command::AgentStartTicket {
                key: "T-1".into(),
                seen: None,
                plan: false,
                tier: None,
                workspace: None,
                expect_secs: None,
            },
            Command::AgentSleepTicket { key: "T-1".into(), seen: None },
            Command::AgentMergeTicket { key: "T-1".into(), seen: None },
            Command::AgentWatchTicket { key: "T-1".into(), unwatch: false, seen: None },
            Command::AgentHoldTicket { key: "T-1".into(), hold: false, seen: None },
            Command::AgentProposeChange {
                reason: "x".into(),
                why: String::new(),
                changes: vec![],
                seen: None,
                id: None,
            },
            Command::AgentAskTicket {
                key: "T-1".into(),
                text: "x".into(),
                seen: None,
                plan: false,
                deliver: Deliver::Idle,
                expect_secs: None,
            },
            Command::AgentAnswerTicket {
                key: "T-1".into(),
                seen: None,
                request: "toolu_1".into(),
                index: None,
                text: Some("x".into()),
                answers: None,
            },
            Command::AgentAcceptPlan { key: "T-1".into(), seen: None, request: "toolu_1".into() },
            Command::AgentRevisePlan {
                key: "T-1".into(),
                seen: None,
                request: "toolu_1".into(),
                text: "x".into(),
            },
            Command::AgentDenyPermission {
                key: "T-1".into(),
                seen: None,
                request: "permission:1".into(),
                text: "x".into(),
            },
            Command::AgentAskBoard { board: "relay".into(), text: "x".into() },
            Command::AgentAnswerAssistant { reply: "a1".into(), text: "x".into() },
            Command::AgentSampleTicket { key: "T-1".into() },
            Command::AgentHelper {
                key: "T-1".into(),
                helper: "reviewer".into(),
                tier: None,
                seen: None,
                act: HelperAct::Sleep,
            },
            Command::AgentLowerHand {
                id: "h".into(),
                revision: None,
                operation: None,
                reason: None,
            },
        ];
        for c in &allowed {
            assert!(agent_allows(c), "{c:?} should be in the tier");
        }
        // `get_ticket` with a key, guarded `write_note`, `accept_plan` with a
        // change (T-943) and the four that take a helper (T-2036) are commands
        // of their own; `help` (T-1105) is none, answered by the shim from
        // text compiled in.
        assert_eq!(allowed.len(), tools().len() + 4 - 1);
        // The peer carrier and the links are nobody's tool (T-733).
        assert!(!agent_allows(&Command::PeerAsk {
            crown_key: "T-1".into(),
            crown_title: "x".into(),
            text: "x".into(),
            ask: None,
        }));
        assert!(!agent_allows(&Command::SettlePeerAsk { ask: ulid::Ulid::nil() }));
        assert!(!agent_allows(&Command::LinkBoard { path: "/x".into() }));
        assert!(!agent_allows(&Command::UnlinkBoard { path: "/x".into() }));
    }

    /// T-613: the crown's merge is a keyed tool parsed like its siblings, on
    /// the top rung, and the crown is told who merges each delivered branch
    /// and what to do about each answer — in words the lint admits, since
    /// `CROWN_WAKES` is result data that may instruct but is linted anyway.
    #[test]
    fn the_crown_merges_where_the_train_will_not() {
        assert_eq!(
            parse_tool_call("merge_ticket", &json!({ "key": " T-4 ", "seen": "abc" })),
            Ok(ToolCall::MergeTicket { key: "T-4".into(), seen: "abc".into() })
        );
        assert!(parse_tool_call("merge_ticket", &json!({ "key": "T-4" }))
            .unwrap_err()
            .contains("seen is required"));
        assert!(parse_tool_call("merge_ticket", &json!({ "seen": "abc" }))
            .unwrap_err()
            .contains("key is required"));
        let registry = tools();
        let tool = registry.iter().find(|t| t["name"] == "merge_ticket").unwrap();
        let description = tool["description"].as_str().unwrap();
        for words in [
            "crown only",
            "fast-forward only",
            "needs_rebase",
            "ask_agent",
            "by: crown",
            "under a working agent",
        ] {
            assert!(description.contains(words), "merge_ticket says {words:?}");
        }
        assert_eq!(tool["inputSchema"]["required"], json!(["key", "seen"]));
        assert!(tool.get("annotations").is_none(), "a writer carries no read-only hint");
        assert_eq!(tier_needed_by_tool("merge_ticket"), Some(AgentTools::Full));
        assert!(agent_allows(&Command::AgentMergeTicket { key: "T-1".into(), seen: None }));
        assert!(
            !agent_allows(&Command::MergeTicket { id: ulid::Ulid::nil() }),
            "the id form stays in the never-tier"
        );
        let get = registry.iter().find(|t| t["name"] == "get_ticket").unwrap();
        assert!(get["description"].as_str().unwrap().contains("who merges (merge)"));
        for words in [
            "says who merges its branch (merge: by train, crown, person or forge, and why)",
            "the delivered line carries the word",
            "as does an ask's line whose turn left the branch ahead",
            "On a pull-request board a leg with a remote lands through its pull request, \
             merged on the forge, and merge_ticket refuses the branch",
            "A leg with work and no remote needs a local merge by the person, and merge names \
             it alongside any forge work",
            "On a board that merges into main nothing is the forge's",
            "The train's lands by itself",
            "the train off, the ticket out of it by t, or a column the train stops short of",
            "A ticket whose words came from outside is the person's to merge, with m on its page",
        ] {
            assert!(CROWN_WAKES.contains(words), "CROWN_WAKES says {words:?}");
        }
        // Who presses merge on the forge is not the board's to say (T-744,
        // T-782): a crown whose brief says merge merges there itself.
        assert!(!CROWN_WAKES.contains("forge by a person"));
        assert_eq!(lint_tool_text(CROWN_WAKES), Ok(()));
    }

    /// The mod's bridge polls as the session (T-574) and is admitted at every
    /// tier, `off` included, because it is not a tool: no rung, no name in
    /// `tools/list`, and the daemon answers it before the tier check.
    #[test]
    fn the_bridge_poll_is_admitted_and_is_no_tool() {
        let poll = Command::ModNext { ack: None, pane: None, speaks: vec![] };
        assert!(agent_allows(&poll));
        assert_eq!(tier_needed_by(&poll), None);
        assert!(tools().iter().all(|t| t["name"] != "mod_next"));
    }

    /// The never-tier, named one command at a time. This is the list a reader
    /// checks when they ask "can an agent do X".
    #[test]
    fn the_never_tier_holds() {
        let t = ulid::Ulid::nil();
        let s = uuid::Uuid::nil();
        let denied = vec![
            // A crown's proposal is the person's to skip, apply or reject
            // (T-1573), and so is the switch that lets the crown propose.
            Command::ReadProposal { ticket: t, hand: "h".into() },
            Command::ReadHandText { ticket: t, hand: "h".into(), revision: 1 },
            Command::SetProposalSkips { ticket: t, hand: "h".into(), revision: 1, skipped: vec![] },
            Command::ApplyProposal {
                ticket: t,
                hand: "h".into(),
                revision: 1,
                digest: "d".into(),
                review_stamp: None,
                keep: vec![],
                note: None,
                operation: s,
            },
            Command::RejectProposal {
                ticket: t,
                hand: "h".into(),
                revision: 1,
                note: None,
                operation: s,
            },
            Command::DismissProposal { ticket: t, hand: "h".into(), revision: 2 },
            Command::UndoProposal { ticket: t, hand: "h".into(), operation: s },
            Command::SetCrownProposes { on: true },
            Command::UploadAttachment {
                file: None,
                upload: None,
                offset: 0,
                data: "AA==".into(),
                complete: false,
            },
            Command::DiscardAttachmentUploads { uploads: vec![t] },
            Command::ReadAttachment { ticket: t, attachment: t },
            Command::SaveNoteWithAttachments {
                ticket: t,
                note: None,
                text: "x".into(),
                uploads: vec![],
                rev: None,
            },
            Command::CreateTicketWithNote {
                column: "TODO".into(),
                title: "x".into(),
                workspace: None,
                text: "x".into(),
                uploads: vec![],
                tags: vec![],
                tier: None,
            },
            Command::SetAgentProvider { provider: crate::board::AgentProvider::Codex },
            Command::SetCrownBudget { budget: 3 },
            Command::SetMergeInto { into: crate::board::MergeInto::PullRequests },
            Command::PromoteMain,
            Command::SetBoardWorkspace { workspace: crate::board::WorkspaceStrategy::Worktree },
            Command::AckSharedFolder,
            Command::ApplySetup {
                template: crate::board::Template::PullRequests,
                noun: "PR".into(),
                merge_into: crate::board::MergeInto::PullRequests,
                workspace: crate::board::WorkspaceStrategy::Worktree,
                agent_tools: crate::board::AgentTools::Full,
            },
            Command::ApplySetupLike {
                template: crate::board::Template::Kanban,
                noun: "PR".into(),
                merge_into: crate::board::MergeInto::Main,
                workspace: crate::board::WorkspaceStrategy::Worktree,
                agent_tools: crate::board::AgentTools::Full,
                like: crate::structure::Like {
                    folder: "/elsewhere".into(),
                    parts: Default::default(),
                    digest: String::new(),
                },
                read: None,
            },
            Command::ImportBoard {
                folder: "/elsewhere".into(),
                parts: crate::structure::Parts::default(),
                digest: String::new(),
                read: None,
            },
            Command::SetCrownArchives { on: true },
            Command::SetCrownWatches { on: true },
            Command::SetCrownContext { on: true },
            Command::SetCrownCost { on: true },
            Command::SetCrownSamples { on: true },
            Command::SetTicketTier { id: t, tier: Some("claude".into()), only_if_empty: false },
            Command::SaveTier {
                scope: crate::tier::TierScope::Machine,
                tier: crate::tier::Tier::builtin(crate::board::AgentProvider::Codex),
            },
            Command::DeleteTier { scope: crate::tier::TierScope::Board, id: "x".into() },
            Command::SaveHelper {
                was: None,
                helper: crate::helper::HelperDef {
                    id: "x".into(),
                    name: "Review".into(),
                    text: "Look.".into(),
                },
            },
            Command::DeleteHelper {
                helper: crate::helper::HelperDef {
                    id: "x".into(),
                    name: "Review".into(),
                    text: "Look.".into(),
                },
            },
            Command::RefreshAgyModels,
            Command::MoveTier {
                scope: crate::tier::TierScope::Machine,
                id: "x".into(),
                to_index: 0,
            },
            Command::SetDefaultTier { scope: crate::tier::TierScope::Board, id: None },
            Command::Hello { version: 1, client: "x".into() },
            Command::Snapshot,
            Command::Subscribe,
            Command::CreateTicket {
                column: "TODO".into(),
                title: "t".into(),
                workspace: None,
                tier: None,
            },
            Command::ImportTicket {
                column: "TODO".into(),
                content: crate::content::TicketContent { title: "incoming".into(), notes: vec![] },
                origin: crate::content::ImportOrigin { source: t, item: t },
            },
            Command::RenameTicket { id: t, title: "t".into() },
            Command::DeleteTicket { id: t, discard_worktree: true },
            Command::TeamSignIn {
                relay: "relay.example".into(),
                display_name: "Dana".into(),
                code: None,
            },
            Command::TeamSignOut,
            Command::RedeemCode { code: "x".into() },
            Command::Mesophon { action: crate::mesophon::LocalAction::Status },
            Command::Mesophon { action: crate::mesophon::LocalAction::Enable },
            Command::ShareBoard { notes: true },
            Command::UnshareBoard,
            Command::MintInvite { role: "viewer".into() },
            Command::RevokeMember { device: "00".repeat(16) },
            Command::JoinBoard { code: "x".into() },
            Command::LeaveBoard,
            Command::TeamRefresh,
            Command::TeamMintLink,
            Command::TeamClaimLink { code: "LINK-x".into(), allow_empty_repo: false },
            Command::TeamConfirmLink { device: "00".repeat(16) },
            Command::TeamReleaseSeatDevice { device: "00".repeat(16) },
            Command::SpawnSessionTakeover {
                ticket: t,
                kind: crate::board::SessionKind::Claude,
                submit_prompt: false,
                plan: false,
            },
            Command::SetWorkspace { id: t, workspace: None },
            Command::SetTag { id: t, group: 1, name: Some("urgent".into()) },
            Command::ForgetTag { group: 1, name: "urgent".into() },
            Command::RegisterTag { group: 1, name: "urgent".into() },
            Command::RenameTag { group: 1, from: "a".into(), to: "b".into() },
            Command::SetTagColor { group: 1, name: "urgent".into(), color: 2 },
            Command::MoveTag { group: 1, name: "urgent".into(), to_group: 2, to_index: 0 },
            Command::MergeTicket { id: t },
            Command::RestoreTicket { id: t },
            Command::ArchiveTicket { id: t },
            Command::UnarchiveTicket { id: t },
            Command::SnoozeTicket { id: t, until: 1, needs_you: true },
            Command::SeenTicket { id: t },
            Command::OpenedTicket { id: t },
            Command::SetManualMerge { id: t, on: true },
            Command::SetPrAside {
                ticket: t,
                url: "https://github.com/o/r/pull/1".into(),
                aside: true,
            },
            // The crown is the person's to give (T-411).
            Command::CrownTicket { id: t },
            Command::Uncrown,
            Command::NewCrown,
            Command::ArchiveAll,
            Command::AddColumn { name: "QA".into(), after: None },
            Command::RenameColumn { name: "QA".into(), to: "QC".into() },
            Command::DeleteColumn { name: "QA".into() },
            Command::ReorderColumn { name: "QA".into(), before: None },
            Command::SetColumnSettings { name: "QA".into(), settings: Default::default() },
            Command::SortColumn { column: "QA".into(), by: crate::board::SortBy::Key },
            Command::SetDefaultColumn { column: Some("QA".into()) },
            Command::MoveTicket { id: t, column: "DONE".into(), before: None },
            Command::SpawnSession {
                ticket: t,
                kind: crate::board::SessionKind::Claude,
                submit_prompt: true,
                plan: false,
            },
            Command::KillSession { id: s },
            Command::RescanExternal,
            Command::AttachExternal { claude_session_id: s, ticket: None },
            Command::ResumeExternal { claude_session_id: s, ticket: None, confirm: true },
            Command::ResumeSession { id: s, confirm: true },
            Command::SleepSession { id: s },
            Command::WakeSession { id: s },
            Command::ReclaimAll,
            Command::FocusStart { session: s },
            Command::FocusEnd { session: s },
            Command::OpenTerminal { ticket: Some(t) },
            Command::TerminalEnd,
            Command::GateStatus,
            Command::GatePassed,
            Command::Shutdown,
            Command::ModPing { session: s },
            Command::DiffList { target: crate::command::DiffTarget::Ticket { id: t } },
            Command::DiffFile {
                target: crate::command::DiffTarget::Checkout,
                path: "a".into(),
                context: 3,
            },
            Command::PaneTail { session: s, lines: 20 },
            Command::TerminalTail { ticket: Some(t), lines: 20 },
            Command::TerminalCapture { ticket: t },
            Command::CloseTerminal { ticket: t, pane_key: "1:%1".into() },
            Command::ShellCapture { session: s },
            Command::AgentReadShell { shell: s, key: None },
            Command::AgentRequestCloseShell { shell: s, key: "T-1".into() },
            // One agent steering another agent's turn is the sharpest thing
            // the never-tier exists to stop.
            Command::StartHelper {
                ticket: t,
                helper: "Review".into(),
                tier: None,
                text: "look".into(),
            },
            Command::PromptSessionBound {
                ticket: t,
                session: s,
                text: "do the thing".into(),
                queued: false,
                immediately: false,
                accept_plan: false,
                plan: false,
                tier: None,
                resume: false,
                resend: false,
                uploads: Vec::new(),
            },
            Command::SetSessionTier { ticket: t, session: s, tier: "opus".into() },
            Command::PromptSession {
                ticket: t,
                text: "do the thing".into(),
                queued: false,
                immediately: false,
                accept_plan: false,
                plan: false,
                tier: None,
                recipient: None,
                resend: false,
                uploads: Vec::new(),
            },
            Command::PromptColumn {
                requests: Default::default(),
                column: "TODO".into(),
                text: "do the thing".into(),
                queued: true,
                accept_plan: false,
            },
            Command::DropQueuedAsk { ticket: t, entry: None },
            Command::TakeQueuedAsk { ticket: t },
            Command::ConfirmQueuedAsk {
                ticket: t,
                text: "ask".into(),
                accept_plan: false,
                plan: false,
                deliver: Deliver::Idle,
            },
            Command::SendQueuedAsk { ticket: t, entry: None },
            Command::SetFollowUpMode { mode: crate::board::FollowUpMode::Steer },
            Command::SetAutomation { merge_train: true, merge_notice: true },
            Command::NoteToAgent { ticket: t, note: t },
            // The ticket-addressed forms; the agent forms are the tier.
            Command::ReadNote { ticket: t, note: t },
            Command::ReadCrownDoc { scope: crate::command::CrownScope::Global },
            Command::ReadNotes { notes: vec![crate::command::NoteRef { ticket: t, note: t }] },
            Command::TicketCostHistory { ticket: t },
            Command::TicketCostWindows {
                spans: vec![crate::cost::HourSpan { from: 1, to: 2 }],
                tickets: vec![t],
            },
            Command::TicketSessions { ticket: t },
            Command::ArrivalWait { ticket: t },
            Command::ArchivedTickets,
            Command::ResolveTicketKeys { keys: vec!["T-1".into()] },
            Command::ReadPrPreview {
                identity: crate::forge::PrIdentity {
                    forge: crate::forge::Forge::GitHub,
                    host: "github.com".into(),
                    path: "org/repo".into(),
                    number: 1,
                },
                start: true,
            },
            Command::WriteNote { ticket: t, note: None, text: "x".into(), rev: None },
            Command::CreateCrownDoc { scope: crate::command::CrownScope::Global, text: "x".into() },
            Command::WriteCrownDoc {
                scope: crate::command::CrownScope::Board,
                text: "x".into(),
                expected_rev: None,
                ticket: None,
            },
        ];
        // The tier's other-ticket writers (T-411) are admitted here and
        // judged by the crown in the daemon; the id-addressed forms above
        // stay out, key or no key.
        assert!(agent_allows(&Command::AgentRenameTicket {
            key: "T-1".into(),
            title: "x".into(),
            seen: None
        }));
        for c in &denied {
            assert!(!agent_allows(c), "{c:?} must stay out of the tier");
        }
        let scrubbed = crown_view_with(
            Some(CrownDocInput {
                path: "/tmp/repo-\u{202e}evil/.mesimon/CROWN.md",
                text: "x".repeat(CROWN_DOC_MAX_BYTES + 16).as_str(),
            }),
            None,
        );
        assert!(
            !scrubbed.contains('\u{202e}'),
            "bidi controls in interpolated CROWN.md path must be scrubbed: {scrubbed}"
        );
    }

    /// T-2030: a session from before the shell tools went still lists them,
    /// and its call is refused in words that say so, never "unknown tool".
    #[test]
    fn the_retired_shell_tools_are_refused_in_words() {
        let shell = uuid::Uuid::new_v4();
        for (name, args) in [
            ("read_shell", json!({ "shell": shell })),
            ("request_close_shell", json!({ "shell": shell, "key": "T-1" })),
            ("read_shell", json!({})),
        ] {
            assert_eq!(parse_tool_call(name, &args), Err(SHELL_TOOLS_RETIRED.into()), "{name}");
            assert!(tools().iter().all(|t| t["name"] != name), "{name} is still listed");
            assert_eq!(tier_needed_by_tool(name), None);
        }
        assert!(SHELL_TOOLS_RETIRED.contains("nothing was read or closed"));
    }
}
