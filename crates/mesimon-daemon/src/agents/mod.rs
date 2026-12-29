//! Provider-owned invocation, observation, history and recovery. Board policy
//! supplies capabilities; adapters return normalized evidence to its writer.

pub mod agy;
pub mod claude;
pub mod codex;
pub mod transcript;

use mesimon_core::board::{ColumnSettings, SessionKind, SessionRecord};
use std::path::Path;

use crate::paths::Paths;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentPreview {
    pub text: Option<String>,
    pub activity: Option<AgentActivity>,
    pub reply_key: Option<u64>,
    /// When the record `text` came from was written, by its own `timestamp`
    /// (T-1111): what a sentence heard live is dated against. `None` for a
    /// record without one, a latch, or a provider that keeps no dates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said_ms: Option<u64>,
    /// What kind of step `activity`'s tool call is (T-1467), where its
    /// adapter can tell: the ticket page's shin acts it out. `None` beside
    /// `Thinking`, or a call no kind fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<mesimon_core::step::StepKind>,
    /// Whether `text` is an intermediate thought summary rather than a reply
    /// spoken to the person (T-1536).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thought: bool,
    /// The transcript row `activity`'s call is (T-1904), where the adapter
    /// read the step from that very record: its offset and its place among
    /// the record's rows. `None` where it cannot say (another provider, a
    /// read whose bytes are not the file's, a call with no row).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_row: Option<RecordRow>,
}

/// A transcript row by its record (T-1904): the record's byte offset, as
/// `TranscriptRow::at`, the row's place among that record's rows, and the
/// call's own id, so a result read later can say it came back.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecordRow {
    pub at: u64,
    pub n: u32,
    #[serde(default)]
    pub call: String,
}

/// A record dated this close before the live words is the block they were
/// heard from: Claude Code dates a record at its block's end, and the mod's
/// report of the same block arrives a relay later.
const SAID_SAME_BLOCK_MS: u64 = 2_000;

impl AgentPreview {
    /// The transcript's words with a sentence the mod heard live laid over
    /// them (T-1111, `SessionRecord::said`): the live words show while the
    /// file has nothing as new, and the file's copy takes over once it
    /// holds the same text or a record dated at or after the words — the
    /// text block itself, dated at its end a relay before the words
    /// arrived, or anything later: a newer reply, a newer prompt. Equal
    /// text means equal cells on the card, so the handover draws nothing.
    /// The step and the reply key stay the file's: a tool call is the file's
    /// to report, and the spoke mark moves when the file does.
    pub fn with_said(mut self, said: Option<&mesimon_core::board::Said>) -> Self {
        let Some(said) = said else { return self };
        let caught_up = match (&self.text, self.said_ms) {
            (Some(text), _) if text.trim() == said.text.trim() => true,
            (Some(_), Some(ms)) => ms.saturating_add(SAID_SAME_BLOCK_MS) >= said.at_ms,
            _ => false,
        };
        if !caught_up {
            self.text = Some(said.text.clone());
            self.thought = false;
        }
        self
    }

    /// The agent's own newest reply under the same rule, and nothing shown
    /// in a reply's place (T-2047): the words of a record its adapter named
    /// a reply (`reply_key`), or the sentence heard live. A card at the Mac
    /// also shows the person's prompt quoted back and an intermediate
    /// thought; neither is the agent's answer, and a reader that is told the
    /// agent's latest line and never a prompt gets `None` for them.
    pub fn reply_with_said(self, said: Option<&mesimon_core::board::Said>) -> Option<String> {
        let replied = self.reply_key.is_some() && !self.thought;
        let laid = self.with_said(said);
        let text = laid.text?;
        let heard = said.is_some_and(|said| said.text.trim() == text.trim());
        (replied || heard).then_some(text)
    }
}

/// A preview and where its read stood in the file, so the next read of a
/// grown file can begin there (T-755). `settled` is `None` for an adapter
/// that always reads afresh.
#[derive(Clone, Debug, Default)]
pub struct PreviewRead {
    pub preview: AgentPreview,
    settled: Option<Settled>,
}

/// The offset a read stopped at, and a hash of the bytes just before it: a
/// file rewritten rather than appended to reads afresh.
#[derive(Clone, Copy, Debug)]
struct Settled {
    at: u64,
    seal: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AgentActivity {
    Tool(String),
    Thinking,
}

/// The observation transport is selected by the adapter. The daemon applies
/// only normalized evidence from either source to the shared state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservationMode {
    Hooks,
    Structured,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumePolicy {
    FreshWhenHistoryMissing,
    ExactOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentCapabilities {
    pub observation: ObservationMode,
    pub resume: ResumePolicy,
}

pub fn adapter(kind: SessionKind) -> Option<&'static dyn AgentAdapter> {
    match kind {
        SessionKind::Claude => Some(&claude::Claude),
        SessionKind::Codex => Some(&codex::Codex),
        SessionKind::Agy => Some(&agy::Agy),
        SessionKind::Bash => None,
    }
}

/// The CLI a launch of `provider` runs: its `MESIMON_*_BIN` override (a name
/// or a path), else the CLI's own name.
pub fn cli_bin(provider: mesimon_core::board::AgentProvider) -> String {
    use mesimon_core::board::AgentProvider;
    let (key, name) = match provider {
        AgentProvider::ClaudeCode => ("MESIMON_CLAUDE_BIN", "claude"),
        AgentProvider::Codex => ("MESIMON_CODEX_BIN", "codex"),
        AgentProvider::Agy => ("MESIMON_AGY_BIN", "agy"),
    };
    std::env::var(key).unwrap_or_else(|_| name.into())
}

/// Resolve the launcher's overrides against the PATH that panes receive.
/// Directory and metadata reads belong on the shell capture worker.
pub fn installed_agents(path: &str) -> Vec<mesimon_core::board::AgentProvider> {
    use mesimon_core::board::AgentProvider::{Agy, ClaudeCode, Codex};
    [ClaudeCode, Codex, Agy].into_iter().filter(|&provider| installed(provider, path)).collect()
}

pub(crate) fn installed(provider: mesimon_core::board::AgentProvider, path: &str) -> bool {
    // A stand-in runtime replaces the entire Codex launch in fixtures.
    let bin = match provider {
        mesimon_core::board::AgentProvider::Codex => {
            std::env::var("MESIMON_CODEX_RUNTIME_BIN").unwrap_or_else(|_| cli_bin(provider))
        }
        _ => cli_bin(provider),
    };
    executable_on_path(&bin, path).is_some()
}

pub fn executable_on_path(bin: &str, path: &str) -> Option<String> {
    use crate::shellenv::executable;
    if bin.contains('/') {
        return executable(Path::new(bin)).then(|| bin.into());
    }
    std::env::split_paths(path)
        .map(|d| d.join(bin))
        .find(|p| executable(p))
        .map(|p| p.to_string_lossy().into_owned())
}

/// Cards get an excerpt, never a transcript (D11). Hard cap.
pub const DETAIL_MAX: usize = 200;

/// A card's detail from words a pane an agent controls sent (07 §18 rule
/// 5): control bytes stripped, trimmed, capped; `None` when nothing is left.
pub(crate) fn detail_text(text: &str) -> Option<String> {
    let cleaned = mesimon_core::text::scrub_cells(text, false);
    let cleaned: String = cleaned.trim().chars().take(DETAIL_MAX).collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Whether a session's words take the paste road with its box read off the
/// screen (T-1233): a Claude pane's and an agy pane's. Codex has its own
/// road (`drive_codex_inputs`), and a shell has no box.
pub fn pastes(kind: SessionKind) -> bool {
    matches!(kind, SessionKind::Claude | SessionKind::Agy)
}

/// The box shape a pasting kind draws (`claude::composer::read_as`).
pub fn box_shape(kind: SessionKind) -> claude::composer::Shape {
    match kind {
        SessionKind::Agy => claude::composer::AGY,
        _ => claude::composer::CLAUDE,
    }
}

/// A pane's box, read by its kind's shape.
pub fn read_box(
    kind: SessionKind,
    screen: &mesimon_backend_tmux::InputScreen,
) -> claude::composer::Composer {
    claude::composer::read_as(box_shape(kind), screen)
}

/// Whether a pane's box holds `words` and nothing else, by its kind's shape.
pub fn box_holds_only(
    kind: SessionKind,
    screen: &mesimon_backend_tmux::InputScreen,
    words: &str,
) -> bool {
    claude::composer::holds_only_as(box_shape(kind), screen, words)
}

/// Native history formats are interpreted only by their owning adapter.
pub fn read_preview(provider: SessionKind, path: &Path) -> Option<AgentPreview> {
    adapter(provider)?.preview(path)
}

/// `read_preview`, resumed from `prior`, a read of the same file by the same
/// provider: what a cache that re-reads a growing transcript asks, since
/// only the appended bytes are read and the words already found carry
/// forward (T-755).
pub fn read_preview_after(
    provider: SessionKind,
    path: &Path,
    prior: Option<&PreviewRead>,
) -> Option<PreviewRead> {
    adapter(provider)?.preview_after(path, prior)
}

/// A page of a session's transcript for Remote Control (T-626), each record
/// read by its provider's adapter.
pub fn read_transcript(
    provider: SessionKind,
    path: &Path,
    ask: transcript::Ask,
) -> Option<transcript::Page> {
    let adapter = adapter(provider)?;
    transcript::page(path, ask, |at, v| adapter.rows(path, at, v)).ok()
}

pub fn read_transcript_reply(
    provider: SessionKind,
    path: &Path,
    ask: transcript::Ask,
    conversation: Option<&str>,
) -> Option<mesimon_core::mesophon::Reply> {
    read_transcript_reply_at(provider, &transcript_file(provider, path), ask, conversation)
}

/// The file a record's transcript path is read from: a Codex rollout's
/// newest continuation (T-840), which walks `~/.codex/sessions`, so a
/// caller on a UI thread asks it off that thread.
pub fn transcript_file(provider: SessionKind, path: &Path) -> std::path::PathBuf {
    if provider == SessionKind::Codex {
        codex::discovery::current_rollout(path)
    } else {
        path.to_path_buf()
    }
}

/// [`read_transcript_reply`] of a path already resolved: a Codex rollout's
/// continuation is not looked for (the shelf keeps it, T-840).
pub fn read_transcript_reply_at(
    provider: SessionKind,
    path: &Path,
    ask: transcript::Ask,
    conversation: Option<&str>,
) -> Option<mesimon_core::mesophon::Reply> {
    read_transcript_reply_observing(provider, path, ask, conversation, |_, _| {})
}

/// Observe local provider evidence in the same bounded read as the rows,
/// including tool results that have no display row of their own.
pub fn read_transcript_reply_observing(
    provider: SessionKind,
    path: &Path,
    mut ask: transcript::Ask,
    conversation: Option<&str>,
    mut observe: impl FnMut(u64, &serde_json::Value),
) -> Option<mesimon_core::mesophon::Reply> {
    let name = transcript::conversation(&path.to_string_lossy());
    if conversation != Some(name.as_str()) {
        ask.after = None;
        if conversation.is_some() {
            ask.before = None;
        }
    }
    let adapter = adapter(provider)?;
    let page = transcript::page(path, ask, |at, value| {
        observe(at, value);
        adapter.rows(path, at, value)
    })
    .ok()?;
    Some(mesimon_core::mesophon::Reply::Transcript {
        conversation: name,
        rows: page.rows,
        from: page.from,
        end: page.end,
        next_before: page.next_before,
        acts: None,
        answers: None,
    })
}

/// A bounded normalized artifact, independent of either native history format.
pub fn read_preview_artifact(path: &Path) -> Option<AgentPreview> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(65537).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 65536 {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    // Native provider metadata is also JSON. Its unknown keys must not
    // deserialize as an empty normalized preview and mask the history reader.
    if !value.as_object()?.contains_key("text") {
        return None;
    }
    serde_json::from_value(value).ok()
}

pub struct LaunchContext<'a> {
    pub paths: &'a Paths,
    pub cwd: &'a std::path::Path,
    /// This cwd is the root Git leg of an attached, Mesimon-owned worktree.
    /// Shared checkouts and plain folder workspace containers are false.
    pub managed_git_worktree: bool,
    pub session: uuid::Uuid,
    /// The set this session lists: its column's rung, or a helper's own
    /// (T-2033), which also picks the brief.
    pub tools: mesimon_core::mcp::ToolSet,
    pub brief: bool,
    /// This launch's ticket currently wears the board's crown (T-1511):
    /// Codex omits its worker-only `SessionStart` brief hook, and agy marks
    /// the core crown MCP tools eager.
    pub crowned: bool,
    pub column: ColumnSettings,
    /// Plan mode for THIS launch (T-434): the composer's or the ask field's
    /// `^p`, or the crown's `plan`. Overrides the column's `claude_mode`
    /// once; a later wake reads the column again. Claude reads it; Codex
    /// has no launch flag for its plan mode, so its launch types `/plan`
    /// into the composer instead (`SessionRecord::codex_plan_owed`, T-847).
    pub plan: bool,
    /// The agent tier this launch runs on (T-443), already resolved for the
    /// session's provider (`tier::Book::launch`): its model and effort ride
    /// argv, a built-in passes nothing.
    pub tier: mesimon_core::tier::Tier,
    /// T-573's research seam: a Claude Code plugin folder (a mod of function
    /// hooks) loaded with `--plugin-dir` for this launch, `MESIMON_MOD_DIR`.
    /// Off by default and read by the Claude adapter alone; Codex has no
    /// mods. Nothing is written for it: the flag is the whole installation.
    pub mod_dir: Option<std::path::PathBuf>,
    /// The road this launch takes (T-574, T-577), decided by
    /// `Daemon::launch_road`: on the mod the board's tools are the mod's
    /// `$.tool.register`, so no `--mcp-config` and no `--allowedTools` ride
    /// argv. Claude only; Codex's launch is always `Hooks`.
    pub road: mesimon_core::road::Road,
    /// Which generated hook file rides argv (`--settings`): the whole set on
    /// the hook set's road; none on a mod that hears the hook events
    /// (T-577); the permission entries alone beside a native mod (T-658),
    /// where this Claude Code keeps the hook events from it
    /// (`Verdict::ClassicOff`) and the mod reports from its own events.
    /// Decided with the road.
    pub hook_set: crate::hook_settings::HookSet,
}

pub struct LaunchSpec {
    pub argv: Vec<String>,
    pub generation: Option<u64>,
}

impl LaunchSpec {
    pub fn plain(argv: Vec<String>) -> Self {
        Self { argv, generation: None }
    }
}

#[derive(Default)]
pub struct HookObservation {
    pub child: Option<mesimon_core::attention::ChildHook>,
    pub signal: Option<mesimon_core::attention::Signal>,
    pub detail: Option<String>,
    pub plan: Option<String>,
    pub agy_candidate: Option<(String, String)>,
    /// The candidate is a parked review bound again at a wake (T-1593), not
    /// a write this turn witnessed: it projects only over the plan note it
    /// left, which it never writes.
    pub agy_candidate_recovered: bool,
    /// agy artifacts whose notes are owed now (T-1410), taken off the
    /// record at a turn's edge.
    pub agy_artifacts: Vec<mesimon_core::board::AgyTouched>,
    pub metadata_changed: bool,
}

/// The daemon schedules common evidence sources; adapters decide eligibility,
/// interpret native records and retain their own recovery cursors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryChannel {
    Startup,
    Activity,
    Status,
    Transcript,
}

pub enum RecoverySample {
    Startup { has_output: bool, title: Option<String> },
    Activity { last_output_ms: u64 },
    Status,
    Transcript,
}

#[derive(Debug)]
pub struct RecoveryObservation {
    pub signal: mesimon_core::attention::Signal,
    pub preview: Option<String>,
    pub source: &'static str,
    /// The dialog call a departure ends (T-957): the `tool_use` id whose
    /// result the transcript wrote. The daemon applies the departure only
    /// while no other dialog stands projected for the seat, and an
    /// interrupted one only while the seat has not spoken since that
    /// dialog was projected.
    pub dialog: Option<String>,
}

/// Provider-private transient state. No method may mutate board state; the
/// daemon authorizes every returned observation before applying it.
pub trait AgentRecovery: Send {
    fn needs_poll(
        &mut self,
        _record: &SessionRecord,
        _channel: RecoveryChannel,
        _now: u64,
    ) -> bool {
        false
    }

    fn poll(
        &mut self,
        _record: &SessionRecord,
        _sample: RecoverySample,
        _now: u64,
    ) -> Vec<RecoveryObservation> {
        Vec::new()
    }
}

struct NoPassiveRecovery;
impl AgentRecovery for NoPassiveRecovery {}

/// Another process holding a record's conversation (`resume_guard`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalOwner {
    /// The owning process when discovery found one; `None` when ownership
    /// could not be verified at all (a Codex record with no runtime of ours).
    pub pid: Option<i32>,
    /// The words the refusal carries, such as `pid 123`.
    pub label: String,
}

impl std::fmt::Display for ExternalOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// A pane title scrubbed for a cell and cut to 80 characters.
pub(crate) fn pane_title(title: &str) -> String {
    mesimon_core::text::scrub_cells(title, false).chars().take(80).collect()
}

pub trait AgentAdapter {
    fn capabilities(&self) -> AgentCapabilities;
    /// Structured transports need no heuristic inference from quiet panes or
    /// history. Providers that support passive recovery explicitly opt in.
    fn recovery(&self) -> Box<dyn AgentRecovery> {
        Box::new(NoPassiveRecovery)
    }
    fn discover(
        &self,
        _roots: &[std::path::PathBuf],
        _known: &dyn Fn(&str) -> bool,
    ) -> Vec<mesimon_core::command::ExternalItem> {
        Vec::new()
    }
    /// Called only by the authorized daemon writer. Parsing may update
    /// provider identity/history metadata, never board policy or state.
    fn parse_hook(
        &self,
        _frame: &crate::ingest::HookFrame,
        _record: &mut SessionRecord,
    ) -> HookObservation {
        HookObservation::default()
    }
    fn preview(&self, path: &Path) -> Option<AgentPreview>;
    /// `preview`, resumed from a prior read of the same file; an adapter
    /// that cannot resume reads afresh.
    fn preview_after(&self, path: &Path, _prior: Option<&PreviewRead>) -> Option<PreviewRead> {
        self.preview(path).map(|preview| PreviewRead { preview, settled: None })
    }
    /// What one transcript record at byte offset `at` shows a phone (T-626):
    /// none, or its rows in order.
    fn rows(
        &self,
        path: &Path,
        at: u64,
        record: &serde_json::Value,
    ) -> Vec<mesimon_core::mesophon::TranscriptRow>;
    fn conversation_key(&self, record: &SessionRecord) -> Option<String>;
    fn history_missing(&self, record: &SessionRecord) -> bool;
    /// Who else holds this record's conversation right now; no state
    /// mutation. Exclude the live pane supplied by the daemon, including a
    /// provider's supervised children (T-1055). Cleanup checks pass no pane.
    fn external_owner(
        &self,
        record: &SessionRecord,
        own_pane: Option<i32>,
    ) -> Option<ExternalOwner>;
    /// A pane title as a session row shows it; adapters trim their own
    /// decorations off `pane_title`'s.
    fn normalize_title(&self, title: &str) -> String {
        pane_title(title)
    }
    fn start(&self, context: &LaunchContext<'_>, identity: &str) -> Result<LaunchSpec, String>;
    fn resume(
        &self,
        context: &LaunchContext<'_>,
        record: &SessionRecord,
    ) -> Result<LaunchSpec, String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::board::SessionState;

    /// T-1111: the mod's live words show until the transcript is as new,
    /// T-2047: the agent's own reply is a record its adapter keyed as one,
    /// or the sentence heard live. The prompt a card quotes back (Claude's
    /// and agy's `> words`, no key) and agy's intermediate thought are
    /// shown at the Mac and are no reply.
    #[test]
    fn a_reply_is_a_keyed_record_or_live_words_never_a_prompt_or_a_thought() {
        use mesimon_core::board::Said;
        let file = |text: &str, key: Option<u64>, thought: bool, ms: u64| AgentPreview {
            text: Some(text.into()),
            reply_key: key,
            said_ms: Some(ms),
            thought,
            ..Default::default()
        };
        let reply = file("The fix is in.", Some(7), false, 1_000);
        let prompt = file("> rotate the key", None, false, 1_000);
        let thought = file("Weighing where the key lives.", None, true, 1_000);
        assert_eq!(reply.clone().reply_with_said(None).as_deref(), Some("The fix is in."));
        assert_eq!(prompt.clone().reply_with_said(None), None, "a prompt quoted back");
        assert_eq!(thought.clone().reply_with_said(None), None, "an intermediate thought");
        assert_eq!(AgentPreview::default().reply_with_said(None), None);
        // A key beside a thought is still a thought.
        assert_eq!(file("Weighing.", Some(7), true, 1_000).reply_with_said(None), None);
        // Words heard after the file's record are the agent's, over a
        // prompt, a thought or an older reply alike.
        let said = Said { text: "Rotating it now.".into(), at_ms: 10_000 };
        for under in [reply, prompt, thought] {
            let heard = under.clone().reply_with_said(Some(&said));
            assert_eq!(heard.as_deref(), Some("Rotating it now."), "{under:?}");
        }
        // A prompt newer than the words heard is the file's again: no reply.
        let next = file("> and the next thing", None, false, 10_001);
        assert_eq!(next.reply_with_said(Some(&said)), None, "the next prompt");
        // The file caught up with the words heard, under its own key.
        let caught = file("Rotating it now.\n", Some(8), false, 9_800);
        assert_eq!(caught.reply_with_said(Some(&said)).as_deref(), Some("Rotating it now.\n"));
    }

    /// by the one rule the card and the phone share.
    #[test]
    fn live_words_lay_over_the_file_until_it_catches_up() {
        use mesimon_core::board::Said;
        let said = Said { text: "Building it now.".into(), at_ms: 10_000 };
        let file = |text: Option<&str>, ms: Option<u64>| AgentPreview {
            text: text.map(str::to_string),
            activity: Some(AgentActivity::Tool("Read x".into())),
            reply_key: Some(7),
            said_ms: ms,
            step: None,
            thought: false,
            activity_row: None,
        };
        // Nothing said yet, or an older reply, or the turn's own prompt:
        // the live words, over the file's step and key.
        for older in [
            file(None, None),
            file(Some("done before"), Some(1_000)),
            file(Some("> go"), Some(2_000)),
        ] {
            let laid = older.clone().with_said(Some(&said));
            assert_eq!(laid.text.as_deref(), Some("Building it now."), "{older:?}");
            assert_eq!(laid.activity, older.activity);
            assert_eq!(laid.reply_key, Some(7));
        }
        // The file holds the same text (dated at the block's end, before the
        // report arrived): the file, unchanged, so the handover draws nothing.
        let same = file(Some("Building it now.\n"), Some(9_800));
        assert_eq!(same.clone().with_said(Some(&said)), same);
        // A record dated inside the block's own window is that block in
        // another spelling; one dated after the words is newer news.
        for caught in [
            file(Some("Building it now"), Some(8_500)),
            file(Some("Done."), Some(12_000)),
            file(Some("> next"), Some(10_001)),
        ] {
            assert_eq!(caught.clone().with_said(Some(&said)), caught, "{caught:?}");
        }
        // An undated reply that differs is older: dates are what Claude
        // Code writes, and the live words came after whatever had none.
        assert_eq!(
            file(Some("earlier"), None).with_said(Some(&said)).text.as_deref(),
            Some("Building it now.")
        );
        // No words: the file.
        assert_eq!(file(Some("x"), Some(1)).with_said(None), file(Some("x"), Some(1)));
    }

    #[test]
    fn capabilities_and_conversation_identity_follow_the_session_provider() {
        let mut session = SessionRecord::new(
            uuid::Uuid::from_u128(1),
            SessionKind::Claude,
            ulid::Ulid(1),
            vec![],
            "/repo".into(),
            SessionState::Sleeping,
        );
        let claude = adapter(session.kind).unwrap();
        assert_eq!(
            claude.capabilities(),
            AgentCapabilities {
                observation: ObservationMode::Hooks,
                resume: ResumePolicy::FreshWhenHistoryMissing
            }
        );
        assert_eq!(claude.conversation_key(&session), Some(session.id.to_string()));
        session.claude_session_id = Some(uuid::Uuid::from_u128(2));
        assert_eq!(claude.conversation_key(&session), Some(uuid::Uuid::from_u128(2).to_string()));
        session.kind = SessionKind::Codex;
        session.codex_thread_id = Some("codex-exact-thread".into());
        let codex = adapter(session.kind).unwrap();
        assert_eq!(
            codex.capabilities(),
            AgentCapabilities {
                observation: ObservationMode::Structured,
                resume: ResumePolicy::ExactOnly
            }
        );
        assert_eq!(codex.conversation_key(&session).as_deref(), Some("codex-exact-thread"));
        assert!(!codex.history_missing(&session));
        assert!(adapter(SessionKind::Bash).is_none());
    }

    #[test]
    fn title_normalization_preserves_provider_specific_marks() {
        assert_eq!(
            adapter(SessionKind::Claude).unwrap().normalize_title("✳ fix parser"),
            "fix parser"
        );
        assert_eq!(adapter(SessionKind::Codex).unwrap().normalize_title("* working"), "* working");
        for provider in [SessionKind::Claude, SessionKind::Codex] {
            let title =
                adapter(provider).unwrap().normalize_title(&format!("\u{7}{}", "x".repeat(100)));
            assert_eq!(title, "x".repeat(80));
        }
    }

    #[test]
    fn structured_provider_never_infers_state_from_passive_recovery() {
        use mesimon_core::board::{Provenance, UnknownReason};
        let mut record = SessionRecord::new(
            uuid::Uuid::from_u128(1),
            SessionKind::Codex,
            ulid::Ulid(1),
            vec![],
            "/repo".into(),
            SessionState::Running,
        );
        // Even Claude-shaped legacy fields cannot opt Codex into inference.
        record.transcript_path = Some("/nonexistent/claude-history.jsonl".into());
        record.provenance = Provenance::Adopted;
        let mut recovery = adapter(record.kind).unwrap().recovery();
        for state in [
            SessionState::Running,
            SessionState::Spawning,
            SessionState::Unknown { reason: UnknownReason::DaemonRestarted },
        ] {
            record.state = state;
            for channel in [
                RecoveryChannel::Startup,
                RecoveryChannel::Activity,
                RecoveryChannel::Status,
                RecoveryChannel::Transcript,
            ] {
                assert!(!recovery.needs_poll(&record, channel, u64::MAX));
            }
            for sample in [
                RecoverySample::Startup { has_output: true, title: None },
                RecoverySample::Activity { last_output_ms: 0 },
                RecoverySample::Status,
                RecoverySample::Transcript,
            ] {
                assert!(recovery.poll(&record, sample, u64::MAX).is_empty());
            }
        }
    }

    /// T-1610: a delivered answer's prompt, in each provider's own record,
    /// is the row a phone's page swaps for the person's words: the host's
    /// read of it keys as the dispatch did, and the answer the page is sent
    /// beside it names that key and the person's words and note alone.
    #[test]
    fn a_delivered_answer_s_prompt_keys_as_the_phone_s_answer_on_every_provider() {
        use mesimon_core::crownact::words_key;
        use mesimon_core::mesophon::{AnswerRow, Reply, RowKind};
        use mesimon_core::person_hand::{delivered_to, OpenHand, CLARIFY_TAIL};
        use serde_json::json;
        let session = uuid::Uuid::from_u128(51);
        let at = "2027-01-15T08:00:01Z";
        let sent_ms = 1_800_000_000_000u64;
        let ask = "Which paper for the invitations?";
        let noted = "Silk, 300 gsm\nNote: Heavier stock please.";
        let clarify = format!("decision hand h1 · revision 2\n> {ask}\n\nThe person asks:\nIs the silk heavier?\n\n{CLARIFY_TAIL}");
        let dir = tempfile::tempdir().unwrap();
        for kind in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
            for (words, shown, response) in [
                (
                    format!("decision hand h1\n> {ask}\n\nThe person chose:\n{noted}"),
                    noted,
                    json!({"kind":"answer","text":"Silk, 300 gsm","note":"Heavier stock please."}),
                ),
                (
                    clarify.clone(),
                    "Is the silk heavier?",
                    json!({"kind":"clarify","text":"Is the silk heavier?"}),
                ),
            ] {
                let line = match kind {
                    SessionKind::Claude => json!({"uuid":"u1","type":"user","timestamp":at,
                        "message":{"role":"user","content":words}}),
                    SessionKind::Codex => json!({"timestamp":at,"type":"response_item",
                        "payload":{"type":"message","role":"user",
                                   "content":[{"type":"input_text","text":words}]}}),
                    _ => json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT",
                        "status":"DONE","created_at":at,
                        "content":format!("<USER_REQUEST>\n{words}\n</USER_REQUEST>")}),
                };
                let path = dir.path().join(format!("{kind:?}-{}.jsonl", words.len()));
                std::fs::write(&path, format!("{line}\n")).unwrap();
                let Some(Reply::Transcript { rows, .. }) =
                    read_transcript_reply(kind, &path, transcript::Ask::default(), None)
                else {
                    panic!("{kind:?}: a page")
                };
                let prompt = rows
                    .iter()
                    .find(|r| r.kind == RowKind::Prompt)
                    .unwrap_or_else(|| panic!("{kind:?}: a prompt in {rows:?}"));
                let mut r = response.clone();
                r["revision"] = json!(1);
                r["operation"] = json!(uuid::Uuid::from_u128(9));
                r["recipient"] = json!({"session":session,"conversation":"c"});
                r["wire_key"] = json!(words_key(&words).to_string());
                r["sent_ms"] = json!(sent_ms);
                let hand: OpenHand = serde_json::from_value(json!({
                    "id":"h1","reason":ask,"by":format!("agent:{session}"),"revision":1,
                    "responses":[r]
                }))
                .unwrap();
                let answers = AnswerRow::page(&delivered_to(&[hand], &[], session));
                assert_eq!(answers.len(), 1, "{kind:?}");
                assert_eq!(
                    answers[0].words,
                    format!("{:016x}", words_key(&prompt.text)),
                    "{kind:?}"
                );
                assert_eq!((answers[0].ms, answers[0].text.as_str()), (sent_ms, shown), "{kind:?}");
                // Another conversation was sent none of it.
                assert!(delivered_to(
                    &[serde_json::from_value(
                        json!({"id":"h1","reason":ask,"responses":[response]})
                    )
                    .unwrap()],
                    &[],
                    session
                )
                .is_empty());
            }
        }
    }
}
