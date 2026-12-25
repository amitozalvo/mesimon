//! What a ticket's agents cost (T-327) — mesimon's estimate, never a bill.
//!
//! The tokens are exact: every assistant message's `usage` in a Claude Code
//! transcript (one line per content block, each repeating the message's final
//! usage, so a message is counted once by its id), and a Codex rollout's
//! running `token_count` totals. The dollars are arithmetic: those tokens at
//! the model's published API list price, fetched from Anthropic's pricing
//! page on 2026-10-01 and read again 2026-11-21 for Fable 5.2 and Haiku 5.5
//! (T-1417), OpenAI's standard short-context rates verified
//! on 2026-10-16 and read again 2026-11-21 for GPT-6.2 (T-1417), and Google's
//! Gemini API rates read 2026-11-14 and again 2026-11-21 for Gemini 4 (T-1237: agy,
//! whose sessions run on a Google plan and spend its quota, so the figure
//! is what the work would have cost on the API, never what the plan
//! charged). A plan subscriber pays a flat fee, so for them the
//! figure says what the work would have cost on the API — the words beside
//! it say so. A model this table does not know is counted and left unpriced
//! rather than guessed. OpenAI estimates do not reconstruct per-request
//! long-context, service-tier or regional surcharges from hourly totals.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Token counts by the five ways a provider bills them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Tokens {
    #[serde(default, rename = "in", skip_serializing_if = "is_zero")]
    pub input: u64,
    #[serde(default, rename = "out", skip_serializing_if = "is_zero")]
    pub output: u64,
    #[serde(default, rename = "w5m", skip_serializing_if = "is_zero")]
    pub write_5m: u64,
    #[serde(default, rename = "w1h", skip_serializing_if = "is_zero")]
    pub write_1h: u64,
    #[serde(default, rename = "rd", skip_serializing_if = "is_zero")]
    pub read: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Tokens {
    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.write_5m += o.write_5m;
        self.write_1h += o.write_1h;
        self.read += o.read;
    }

    pub fn total(&self) -> u64 {
        self.input + self.output + self.write_5m + self.write_1h + self.read
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

/// A model's published price, USD per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub write_5m: f64,
    pub write_1h: f64,
    pub read: f64,
    pub output: f64,
}

/// Cache writes at 1.25× (5 minutes) and 2× (1 hour) the input price; reads
/// at the model's own fraction of it.
const fn priced(input: f64, read: f64, output: f64) -> Price {
    Price { input, write_5m: input * 1.25, write_1h: input * 2.0, read, output }
}

/// Anthropic's list prices (platform.claude.com/docs/en/about-claude/pricing,
/// read 2026-10-01; Fable 5.2, Mythos 5.2, Haiku 5.5 and Sonnet 5.5's cache
/// hits read 2026-11-21; Opus 5.6 and Sonnet 5.6 read 2026-12-26). Every
/// version has a row of its own: a transcript's model id may carry a date or
/// a word after it, which [`matches_claude_id`] reads through, and a version
/// with no row is unpriced, never its major's price. Haiku 5.5's rates are its prompts up to 100,000 tokens: a longer
/// request's higher rates are not reconstructed from hourly totals.
const PRICES: &[(&str, Price)] = &[
    ("claude-fable-5-2", priced(8.0, 0.20, 40.0)),
    ("claude-mythos-5-2", priced(8.0, 0.20, 40.0)),
    ("claude-fable-5-1", priced(10.0, 0.25, 50.0)),
    ("claude-mythos-5-1", priced(10.0, 0.25, 50.0)),
    ("claude-fable-5", priced(10.0, 1.0, 50.0)),
    ("claude-mythos-5", priced(10.0, 1.0, 50.0)),
    ("claude-opus-5-6", priced(4.0, 0.20, 20.0)),
    ("claude-opus-5-5", priced(4.0, 0.20, 20.0)),
    ("claude-opus-5", priced(5.0, 0.50, 25.0)),
    ("claude-opus-4-8", priced(5.0, 0.50, 25.0)),
    ("claude-opus-4-7", priced(5.0, 0.50, 25.0)),
    ("claude-opus-4-6", priced(5.0, 0.50, 25.0)),
    ("claude-opus-4-5", priced(5.0, 0.50, 25.0)),
    ("claude-opus-4-1", priced(15.0, 1.50, 75.0)),
    ("claude-opus-4-0", priced(15.0, 1.50, 75.0)),
    ("claude-opus-4", priced(15.0, 1.50, 75.0)),
    ("claude-sonnet-5-6", priced(2.0, 0.10, 10.0)),
    ("claude-sonnet-5-5", priced(2.0, 0.10, 10.0)),
    ("claude-sonnet-5", priced(2.0, 0.20, 10.0)),
    ("claude-sonnet-4-6", priced(3.0, 0.30, 15.0)),
    ("claude-sonnet-4-5", priced(3.0, 0.30, 15.0)),
    ("claude-sonnet-4-0", priced(3.0, 0.30, 15.0)),
    ("claude-sonnet-4", priced(3.0, 0.30, 15.0)),
    ("claude-haiku-5-5", priced(0.10, 0.01, 0.50)),
    ("claude-haiku-4-5", priced(1.0, 0.10, 5.0)),
    ("claude-3-5-haiku", priced(0.80, 0.08, 4.0)),
];

/// OpenAI's standard rates (developers.openai.com/api/docs/pricing, read
/// 2026-11-21; gpt-6.3-astra and its Fast table read 2026-12-17 from that
/// page and developers.openai.com/api/docs/models/gpt-6.3-astra), short context (up to 272K input tokens), USD per million:
/// input, cached input, output. A longer prompt's rate is not reconstructed
/// from hourly totals. A model the page does not list (GPT-6.2 Terra and
/// Luna, 2026-11-21) is left unpriced.
const OPENAI_PRICES: &[(&str, f64, f64, f64)] = &[
    ("gpt-6.3-astra", 8.0, 0.40, 40.0),
    ("gpt-6.2-astra", 8.0, 0.40, 40.0),
    ("gpt-6.2-sol", 2.0, 0.10, 10.0),
    ("gpt-6-astra", 10.0, 1.0, 50.0),
    ("gpt-6.1-terra", 1.0, 0.05, 5.0),
    ("gpt-6.1-sol", 2.0, 0.10, 10.0),
    ("gpt-6-sol", 2.0, 0.20, 10.0),
    ("gpt-6-luna", 0.10, 0.01, 0.50),
    ("gpt-5.6-sol", 4.0, 0.40, 20.0),
    ("gpt-5.6-terra", 2.0, 0.20, 12.0),
    ("gpt-5.6-luna", 0.20, 0.02, 1.20),
];

/// Google's Gemini API rates (ai.google.dev/gemini-api/docs/pricing, now
/// served at aistudio.google.com/docs/pricing; read 2026-11-14, Gemini 4
/// read 2026-11-21), standard tier, USD per million: input, cached input,
/// output (thinking included). A row whose rates change on a date the page
/// names carries that moment and the later rates; a token is priced at the
/// rate of the hour it was spent. Gemini 3.1 Pro's rates are its prompts up
/// to 200k tokens: a longer prompt's surcharge is not reconstructed from
/// hourly totals. agy names a model with its effort after it
/// (`gemini-3.8-flash-high`), which the prefix match reads through.
type Rates = (f64, f64, f64);
type GeminiPrice = (&'static str, Rates, Option<(u64, Rates)>);
const GEMINI_PRICES: &[GeminiPrice] = &[
    ("gemini-4-carbon", (2.00, 0.10, 10.00), Some((GEMINI_4_RISE_MS, (4.00, 0.20, 20.00)))),
    ("gemini-4-argon", (2.00, 0.10, 10.00), Some((GEMINI_4_RISE_MS, (4.00, 0.20, 20.00)))),
    ("gemini-4-neon", (3.00, 0.15, 15.00), None),
    ("gemini-4-hydrogen", (1.50, 0.075, 7.50), None),
    ("gemini-3.8-flash", (0.75, 0.075, 3.75), Some((GEMINI_RISE_MS, (1.50, 0.15, 7.50)))),
    ("gemini-3.6-flash", (0.75, 0.075, 3.75), Some((GEMINI_RISE_MS, (1.50, 0.15, 7.50)))),
    ("gemini-3.5-flash-lite", (0.30, 0.03, 2.50), None),
    ("gemini-3.1-flash-lite", (0.25, 0.025, 1.50), None),
    ("gemini-3.1-pro-preview", (2.00, 0.20, 12.00), None),
    ("gemini-3-flash-preview", (0.50, 0.05, 3.00), None),
];

/// 2027-01-01T00:00:00Z: from here the Gemini Flash rates are the later
/// ones.
pub const GEMINI_RISE_MS: u64 = 1_798_761_600_000;

/// 2026-12-01T00:00:00Z: from here Gemini 4 Carbon's and Argon's rates are
/// the later ones (the page: "through November 30, 2026").
pub const GEMINI_4_RISE_MS: u64 = 1_796_083_200_000;

/// The Gemini row `model` reads as, if any.
fn gemini_row(model: &str) -> Option<&'static GeminiPrice> {
    GEMINI_PRICES.iter().find(|(id, ..)| matches_id(model, id))
}

/// The fast-mode suffix a model key wears: fast mode bills every token class
/// at twice the standard rate.
pub const FAST: &str = ":fast";

/// A model's price before any dated change, or `None` where this build
/// has none: [`price_at`] for a token spent at a known moment.
pub fn price(model: &str) -> Option<Price> {
    price_at(model, 0)
}

/// Whether a token spent at `at_ms` on `model` is priced at a later rate
/// than one spent at unix 0: what a reader that caches prices keys by.
pub fn rate_epoch(model: &str, at_ms: u64) -> bool {
    let base = model.strip_suffix(FAST).unwrap_or(model);
    gemini_row(base).and_then(|(_, _, later)| *later).is_some_and(|(rise, _)| at_ms >= rise)
}

/// A model's price for a token spent at `at_ms`, or `None` where this build
/// has none. `anthropic.` (a Bedrock id) and an `@date` (a Vertex id) are
/// read through; their platforms bill at their own prices, and the figure
/// stays an estimate.
pub fn price_at(model: &str, at_ms: u64) -> Option<Price> {
    let (base, fast) = match model.strip_suffix(FAST) {
        Some(b) => (b, true),
        None => (model, false),
    };
    let p = if let Some(&(_, early, later)) = gemini_row(base) {
        let (input, read, output) =
            later.filter(|&(rise, _)| at_ms >= rise).map_or(early, |(_, rates)| rates);
        // Implicit caching only: nothing is written, so a write is input.
        Price { input, read, output, write_5m: input, write_1h: input }
    } else if let Some(&(_, input, read, output)) =
        OPENAI_PRICES.iter().find(|(id, ..)| matches_openai_id(base, id))
    {
        Price { input, read, output, write_5m: input * 1.25, write_1h: input * 1.25 }
    } else {
        let base = claude_base(base);
        PRICES.iter().find(|(id, _)| matches_claude_id(base, id)).map(|(_, price)| *price)?
    };
    let k = if fast { 2.0 } else { 1.0 };
    Some(Price {
        input: p.input * k,
        write_5m: p.write_5m * k,
        write_1h: p.write_1h * k,
        read: p.read * k,
        output: p.output * k,
    })
}

/// A Claude model id read through its platform's spelling: a Bedrock
/// `anthropic.` prefix and a Vertex `@date` suffix are dropped.
pub(crate) fn claude_base(model: &str) -> &str {
    let base = model.strip_prefix("anthropic.").unwrap_or(model);
    base.split('@').next().unwrap_or(base)
}

/// `id` exactly, or `id` followed by a `-` and more (a version, a date, an
/// effort): a table read this way puts the longer id first.
pub(crate) fn matches_id(model: &str, id: &str) -> bool {
    model == id || model.strip_prefix(id).is_some_and(|rest| rest.starts_with('-'))
}

/// [`matches_id`], and what follows is not another version: a part that
/// starts with a digit is an eight-digit date or a different model.
/// `claude-opus-5` matches `claude-opus-5-20250514` and
/// `claude-opus-5-high`, never `claude-opus-5-9`.
fn matches_claude_id(model: &str, id: &str) -> bool {
    matches_id(model, id) && {
        let part = model[id.len()..].split('-').nth(1).unwrap_or("");
        !part.starts_with(|c: char| c.is_ascii_digit())
            || (part.len() == 8 && part.bytes().all(|b| b.is_ascii_digit()))
    }
}

fn matches_openai_id(model: &str, id: &str) -> bool {
    model == id
        || model.strip_prefix(id).and_then(|suffix| suffix.strip_prefix('-')).is_some_and(|date| {
            date.len() == 10
                && date.bytes().enumerate().all(|(index, byte)| {
                    if index == 4 || index == 7 {
                        byte == b'-'
                    } else {
                        byte.is_ascii_digit()
                    }
                })
        })
}

/// USD for `tokens` of `model`, or `None` where it is unpriced.
pub fn usd(model: &str, t: &Tokens) -> Option<f64> {
    Some(usd_at(&price(model)?, t))
}

/// USD for `tokens` at price `p`: `usd` with the lookup done, for a reader
/// that prices many buckets of one model (T-688).
pub fn usd_at(p: &Price, t: &Tokens) -> f64 {
    let m = |n: u64, per: f64| n as f64 * per / 1_000_000.0;
    m(t.input, p.input)
        + m(t.output, p.output)
        + m(t.write_5m, p.write_5m)
        + m(t.write_1h, p.write_1h)
        + m(t.read, p.read)
}

/// One assistant message out of a Claude Code transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// The message id and the request id: a message is written once per
    /// content block, every copy carrying the message's final usage.
    pub id: String,
    /// The model key: its id, with [`FAST`] when it ran in fast mode.
    pub model: String,
    pub at_ms: u64,
    pub tokens: Tokens,
    /// A subagent's message written into the session's own transcript
    /// (`isSidechain`): counted, and no reading of the session's context.
    pub sidechain: bool,
}

/// One transcript line, read as an assistant message's usage — `None` for
/// anything else (a user line, a tool result, an error's synthetic message).
pub fn claude_turn(line: &str) -> Option<Turn> {
    // Most lines are not assistant messages; skip them before parsing.
    if !line.contains("\"assistant\"") || !line.contains("\"usage\"") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type")?.as_str()? != "assistant" {
        return None;
    }
    let m = v.get("message")?;
    let model = m.get("model")?.as_str()?;
    if model.starts_with('<') {
        return None;
    }
    let u = m.get("usage")?;
    let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    let creation = u.get("cache_creation").filter(|c| c.is_object());
    let (write_5m, write_1h) = match creation {
        Some(c) => (n(c, "ephemeral_5m_input_tokens"), n(c, "ephemeral_1h_input_tokens")),
        None => (n(u, "cache_creation_input_tokens"), 0),
    };
    let tokens = Tokens {
        input: n(u, "input_tokens"),
        output: n(u, "output_tokens"),
        write_5m,
        write_1h,
        read: n(u, "cache_read_input_tokens"),
    };
    let fast = u.get("speed").and_then(Value::as_str) == Some("fast");
    let id = format!(
        "{}|{}",
        m.get("id").and_then(Value::as_str).unwrap_or(""),
        v.get("requestId").and_then(Value::as_str).unwrap_or("")
    );
    let at_ms =
        v.get("timestamp").and_then(Value::as_str).and_then(crate::usage::rfc3339_ms).unwrap_or(0);
    let model = if fast { format!("{model}{FAST}") } else { model.to_string() };
    let sidechain = v.get("isSidechain").and_then(Value::as_bool).unwrap_or(false);
    Some(Turn { id, model, at_ms, tokens, sidechain })
}

/// A Claude Code transcript line that is a compaction of the session's own
/// conversation (`compact_boundary`, T-969), manual or automatic.
pub fn claude_compacted(line: &str) -> bool {
    if !line.contains("\"compact_boundary\"") {
        return false;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return false };
    v.get("type").and_then(Value::as_str) == Some("system")
        && v.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
        && !v.get("isSidechain").and_then(Value::as_bool).unwrap_or(false)
}

/// A turn's count as a session's mod reports it (T-581): `turn.complete`'s
/// `usage`, the engine's own sum of the turn's requests in the API's
/// spelling, and the model that answered. The engine says neither how long a
/// cache write lives nor whether the turn ran fast, so a write reads as
/// 5-minute here, as an older transcript's does; the ledger moves it by what
/// the conversation's transcript says (`Ledger::count_mod`).
pub fn mod_turn(usage: &Value) -> Option<(String, Tokens)> {
    let model = usage.get("model")?.as_str()?;
    if model.is_empty() || model.starts_with('<') || model.len() > 128 {
        return None;
    }
    let n = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
    let tokens = Tokens {
        input: n("input_tokens"),
        output: n("output_tokens"),
        write_5m: n("cache_creation_input_tokens"),
        write_1h: 0,
        read: n("cache_read_input_tokens"),
    };
    Some((model.to_string(), tokens))
}

/// One model step out of an agy transcript (T-1237): a `PLANNER_RESPONSE`
/// line carries its own request's `input_tokens` (uncached),
/// `cache_read_tokens` and `output_tokens`, written once per step.
#[derive(Debug, Clone, PartialEq)]
pub struct AgyStep {
    /// The step's place and time: a line written again is the same step.
    pub id: String,
    pub model: String,
    pub at_ms: u64,
    pub tokens: Tokens,
}

/// One agy transcript line, read as a model step's tokens: `None` for
/// anything else (the person's words, tool output, injected messages).
pub fn agy_step(line: &str) -> Option<AgyStep> {
    if !line.contains("\"PLANNER_RESPONSE\"") || !line.contains("\"output_tokens\"") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type")?.as_str()? != "PLANNER_RESPONSE" {
        return None;
    }
    let model = v.get("model")?.as_str()?;
    if model.is_empty() || model.len() > 128 || model.starts_with('<') {
        return None;
    }
    let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    let tokens = Tokens {
        input: n("input_tokens"),
        output: n("output_tokens"),
        read: n("cache_read_tokens"),
        ..Tokens::default()
    };
    let created = v.get("created_at").and_then(Value::as_str).unwrap_or("");
    let id = format!("agy|{}|{created}", n("step_index"));
    let at_ms = crate::usage::rfc3339_ms(created).unwrap_or(0);
    Some(AgyStep { id, model: model.to_string(), at_ms, tokens })
}

/// What one Codex rollout line says about tokens.
#[derive(Debug, Clone, PartialEq)]
pub enum CodexLine {
    /// The model the next turns run on (`turn_context`).
    Model(String),
    /// The thread's running totals so far (`token_count`), and when; with
    /// the last request's input, cached or not, and the window the engine
    /// names (T-969).
    Totals { at_ms: u64, tokens: Tokens, last_input: u64, window: Option<u64> },
    /// The thread was compacted (T-969).
    Compacted,
}

/// One Codex rollout line, or `None`. Codex counts cached input inside
/// `input_tokens`; it is moved to `read` here, the way it is billed.
pub fn codex_line(line: &str) -> Option<CodexLine> {
    if !line.contains("turn_context")
        && !line.contains("token_count")
        && !line.contains("\"type\":\"compacted\"")
    {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    let p = v.get("payload")?;
    match v.get("type")?.as_str()? {
        "turn_context" => {
            p.get("model").and_then(Value::as_str).map(|m| CodexLine::Model(m.into()))
        }
        "compacted" => Some(CodexLine::Compacted),
        "event_msg" if p.get("type")?.as_str()? == "token_count" => {
            let info = p.get("info")?;
            let t = info.get("total_token_usage")?;
            let n = |k: &str| t.get(k).and_then(Value::as_u64).unwrap_or(0);
            let cached = n("cached_input_tokens");
            let last_input = info
                .get("last_token_usage")
                .and_then(|l| l.get("input_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let window = info.get("model_context_window").and_then(Value::as_u64);
            Some(CodexLine::Totals {
                at_ms: v
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(crate::usage::rfc3339_ms)
                    .unwrap_or(0),
                tokens: Tokens {
                    input: n("input_tokens").saturating_sub(cached),
                    output: n("output_tokens"),
                    read: cached,
                    ..Tokens::default()
                },
                last_input,
                window,
            })
        }
        _ => None,
    }
}

/// The growth from one set of running totals to the next: a rollout's
/// totals only rise, so a fall means a new thread started counting.
pub fn delta(prev: &Tokens, now: &Tokens) -> Tokens {
    if now.input < prev.input || now.output < prev.output || now.read < prev.read {
        return *now;
    }
    Tokens {
        input: now.input - prev.input,
        output: now.output - prev.output,
        write_5m: now.write_5m.saturating_sub(prev.write_5m),
        write_1h: now.write_1h.saturating_sub(prev.write_1h),
        read: now.read - prev.read,
    }
}

/// The board-wide estimate at API prices, including tickets outside the snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct BoardCost {
    pub day: f64,
    pub week: f64,
    pub month: f64,
}

impl BoardCost {
    pub fn add(&mut self, cost: &TicketCost) {
        self.day += cost.day;
        self.week += cost.week;
        self.month += cost.month;
    }

    /// An empty ledger and a counted ticket with zero priced tokens display differently.
    pub fn from_rows<'a>(rows: impl IntoIterator<Item = &'a TicketCost>) -> Option<Self> {
        let mut rows = rows.into_iter();
        let mut total = Self::default();
        total.add(rows.next()?);
        for row in rows {
            total.add(row);
        }
        Some(total)
    }
}

/// Sparse UTC hours. USD covers only priced tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct CostHour {
    pub hour: u64,
    pub usd: f64,
    pub tokens: u64,
    pub unpriced: u64,
}

/// A period's cost (T-1894), priced as the account is: `usd` the priced
/// part, `tokens` every token, `unpriced` those of models with no price.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct WindowCost {
    #[serde(default)]
    pub usd: f64,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub unpriced: u64,
}

impl WindowCost {
    pub fn of(c: &TicketCost) -> Self {
        Self { usd: c.usd, tokens: c.tokens, unpriced: c.unpriced }
    }
}

/// A run of UTC hours (unix hours), `from` counted and `to` not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct HourSpan {
    #[serde(default)]
    pub from: u64,
    #[serde(default)]
    pub to: u64,
}

impl HourSpan {
    pub fn contains(&self, hour: u64) -> bool {
        (self.from..self.to).contains(&hour)
    }
}

/// One ticket's costs in each span a `TicketCostWindows` named, in order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TicketWindows {
    pub ticket: ulid::Ulid,
    #[serde(default)]
    pub windows: Vec<WindowCost>,
}

/// How many spans one `TicketCostWindows` may name, and how long and how far
/// back one may reach. Allow a 31-day calendar month plus room for clock
/// changes and the hour turning while the request travels.
pub const WINDOW_BOUNDS: usize = 4;
pub const WINDOW_REACH_HOURS: u64 = 24 * 32;
pub const WINDOW_TICKETS: usize = 10_000;

/// One ticket's account, as the snapshot carries it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TicketCost {
    pub ticket: ulid::Ulid,
    /// Every priced token, at list price.
    #[serde(default)]
    pub usd: f64,
    /// Every token counted, priced or not.
    #[serde(default)]
    pub tokens: u64,
    /// Tokens of models this build has no price for.
    #[serde(default)]
    pub unpriced: u64,
    /// The priced part of the last 24 hours, 7 days and 30 days.
    #[serde(default)]
    pub day: f64,
    #[serde(default)]
    pub week: f64,
    #[serde(default)]
    pub month: f64,
    /// How full the ticket's agent's context window is, in percent
    /// (T-1156, read as `agent_context_view` reads it for the crown,
    /// T-969): the ticket page's closed box says it. Absent where unknown,
    /// and then left off the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_pct: Option<u64>,
}

impl TicketCost {
    /// Fold one bucket of `model`'s tokens, from the hour `hour` (unix
    /// hours), into the account as of `now_ms`.
    pub fn fold(&mut self, model: &str, t: &Tokens, hour: u64, now_ms: u64) {
        self.fold_at(price_at(model, hour.saturating_mul(3_600_000)).as_ref(), t, hour, now_ms);
    }

    /// `fold` with the model's price looked up once by the caller (T-688),
    /// `None` for an unpriced model.
    pub fn fold_at(&mut self, price: Option<&Price>, t: &Tokens, hour: u64, now_ms: u64) {
        self.tokens += t.total();
        let Some(usd) = price.map(|p| usd_at(p, t)) else {
            self.unpriced += t.total();
            return;
        };
        self.usd += usd;
        let age_h = (now_ms / 3_600_000).saturating_sub(hour);
        if age_h < 24 {
            self.day += usd;
        }
        if age_h < 24 * 7 {
            self.week += usd;
        }
        if age_h < 24 * 30 {
            self.month += usd;
        }
    }
}

/// A dollar figure as the dialog and the ticket page say it: `$4.20`,
/// `$1,240`, `<$0.01`.
pub fn usd_word(usd: f64) -> String {
    if usd < 0.005 {
        return "<$0.01".into();
    }
    if usd < 1000.0 {
        return format!("${usd:.2}");
    }
    whole_dollars(usd.round() as u64)
}

/// `$1,240`: whole dollars with thousands marked.
fn whole_dollars(whole: u64) -> String {
    let s = whole.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("${out}")
}

/// A dollar figure in whole nano-dollars (T-1894 review): the float sum's
/// error, never more than half a nano-dollar below $9M, is corrected and
/// nothing billable is added, since the cheapest token costs ten
/// nano-dollars. Floors are taken on this, in integers.
fn nanos(usd: f64) -> u64 {
    (usd.max(0.0) * 1e9).round() as u64
}

const NANOS_PER_CENT: u64 = 10_000_000;
const NANOS_PER_DOLLAR: u64 = 1_000_000_000;

/// `usd_word` rounded down, never up, at the precision it shows: a lower
/// bound (`$412.59`, `$1,000`) must not promise more than is known.
pub fn usd_floor_word(usd: f64) -> String {
    let n = nanos(usd);
    if n < 1000 * NANOS_PER_DOLLAR {
        let cents = n / NANOS_PER_CENT;
        return format!("${}.{:02}", cents / 100, cents % 100);
    }
    whole_dollars(n / NANOS_PER_DOLLAR)
}

/// A dollar figure as a card's corner says it, in a few cells: `<$1`, `$4`,
/// `$140`, `$1.2k`.
pub fn usd_corner(usd: f64) -> String {
    if usd < 1.0 {
        "<$1".into()
    } else if usd < 999.5 {
        format!("${usd:.0}")
    } else {
        format!("${:.1}k", usd / 1000.0)
    }
}

/// A card's cost corner for a period's cost (T-1894): blank with nothing
/// counted; `$3` or `<$1` all priced; `$11+` (rounded down, never up) when
/// some usage has no price; `?` when some has none and under $1 is priced.
pub fn corner_word(c: &WindowCost) -> String {
    if c.tokens == 0 {
        String::new()
    } else if c.unpriced == 0 {
        usd_corner(c.usd)
    } else {
        let n = nanos(c.usd);
        if n < NANOS_PER_DOLLAR {
            "?".into()
        } else if n < 1000 * NANOS_PER_DOLLAR {
            format!("${}+", n / NANOS_PER_DOLLAR)
        } else {
            let tenths = n / (100 * NANOS_PER_DOLLAR);
            format!("${}.{}k+", tenths / 10, tenths % 10)
        }
    }
}

/// A cost as the ticket page says it (T-1894), the period's and the
/// lifetime's alike, so the two never disagree in how they are read: the
/// amount, and the unpriced part the page draws a step quieter.
/// `nothing counted`; `$4.20`; `300k tokens unpriced`; `$11.80` +
/// ` + 40k tokens unpriced`; `300k tokens unpriced + under 1¢` when the
/// priced part is under a cent. Every amount is rounded down at the cent
/// (whole dollars from $1,000), so a figure no larger than another never
/// reads larger.
pub fn page_words(c: &WindowCost) -> (String, Option<String>) {
    let under_a_cent = nanos(c.usd) < NANOS_PER_CENT;
    if c.tokens == 0 {
        ("nothing counted".into(), None)
    } else if c.unpriced >= c.tokens {
        (format!("{} tokens unpriced", tokens_word(c.tokens)), None)
    } else if c.unpriced == 0 {
        (if under_a_cent { "<$0.01".into() } else { usd_floor_word(c.usd) }, None)
    } else if under_a_cent {
        (format!("{} tokens unpriced + under 1¢", tokens_word(c.unpriced)), None)
    } else {
        (usd_floor_word(c.usd), Some(format!(" + {} tokens unpriced", tokens_word(c.unpriced))))
    }
}

/// A token count in a word: `640`, `48k`, `1.9M`.
pub fn tokens_word(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The facts the ticket page reads (T-1156) are off the wire while
    /// unknown: a snapshot without them is byte for byte what it was.
    #[test]
    fn the_new_facts_are_off_the_wire_while_unknown() {
        let cost = serde_json::to_string(&TicketCost::default()).unwrap();
        assert!(!cost.contains("context_pct"), "{cost}");
        let rec = crate::board::SessionRecord::new(
            uuid::Uuid::from_u128(1),
            crate::board::SessionKind::Claude,
            ulid::Ulid(1),
            vec!["claude".into()],
            "/".into(),
            crate::board::SessionState::Spawning,
        );
        let rec = serde_json::to_string(&rec).unwrap();
        assert!(!rec.contains("\"mode\""), "{rec}");
    }

    #[test]
    fn a_mod_turn_is_the_engines_four_counts_and_its_model() {
        let usage = serde_json::json!({
            "input_tokens": 3, "output_tokens": 40, "cache_read_input_tokens": 900,
            "cache_creation_input_tokens": 120, "model": "claude-sonnet-5-5"
        });
        let (model, t) = mod_turn(&usage).unwrap();
        assert_eq!(model, "claude-sonnet-5-5");
        assert_eq!(t, Tokens { input: 3, output: 40, write_5m: 120, write_1h: 0, read: 900 });
        // No model, a synthetic one or no object: nothing to count.
        assert!(mod_turn(&serde_json::json!({"input_tokens": 3})).is_none());
        assert!(mod_turn(&serde_json::json!({"model": "<synthetic>"})).is_none());
        assert!(mod_turn(&serde_json::json!(null)).is_none());
    }

    /// T-1237: agy's Gemini model at Google's rate of the hour it was
    /// spent, read through the effort agy names after it; a step is one
    /// line's own counts.
    #[test]
    fn gemini_is_priced_at_the_rate_of_its_hour_and_a_step_is_its_own_counts() {
        let now = price_at("gemini-3.8-flash-high", GEMINI_RISE_MS - 1).unwrap();
        assert_eq!((now.input, now.read, now.output), (0.75, 0.075, 3.75));
        let later = price_at("gemini-3.8-flash-low", GEMINI_RISE_MS).unwrap();
        assert_eq!((later.input, later.read, later.output), (1.50, 0.15, 7.50));
        assert_eq!(price_at("gemini-3.1-pro-preview", GEMINI_RISE_MS).unwrap().input, 2.0);
        assert!(price("gemini-3.8-flashy").is_none(), "a prefix is not an id");
        assert!(price("gpt-oss-120b-medium").is_none(), "unpriced, never guessed");
        assert_eq!(price("claude-opus-4-6-thinking").unwrap().input, 5.0, "a Claude model in agy");
        assert!(rate_epoch("gemini-3.8-flash-high", GEMINI_RISE_MS));
        assert!(!rate_epoch("claude-opus-5-5", GEMINI_RISE_MS));
        let mut c = TicketCost::default();
        let t = Tokens { input: 1_000_000, ..Tokens::default() };
        c.fold("gemini-3.8-flash-high", &t, GEMINI_RISE_MS / 3_600_000 - 1, GEMINI_RISE_MS);
        c.fold("gemini-3.8-flash-high", &t, GEMINI_RISE_MS / 3_600_000, GEMINI_RISE_MS);
        assert!((c.usd - 2.25).abs() < 1e-9, "{}", c.usd);

        let line = r#"{"step_index":3,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-14T14:33:39Z","model":"gemini-3.8-flash-high","input_tokens":2260,"cache_read_tokens":12115,"output_tokens":34,"content":"DONE"}"#;
        let step = agy_step(line).unwrap();
        assert_eq!(step.model, "gemini-3.8-flash-high");
        assert_eq!(
            step.tokens,
            Tokens { input: 2260, read: 12115, output: 34, ..Tokens::default() }
        );
        assert_eq!(step.at_ms, crate::usage::rfc3339_ms("2026-11-14T14:33:39Z").unwrap());
        assert_eq!(step.id, "agy|3|2026-11-14T14:33:39Z");
        let output =
            r#"{"step_index":2,"source":"MODEL","type":"GENERIC","content":"output_tokens"}"#;
        assert_eq!(agy_step(output), None, "tool output is no step");
    }

    /// T-1417: Gemini 4 as agy names it, at the page's rates, Carbon and
    /// Argon doubling on their own date (2026-12-01), not Flash's.
    #[test]
    fn gemini_4_is_priced_and_carbon_rises_on_its_own_date() {
        let rates = |m: &str, at: u64| price_at(m, at).map(|p| (p.input, p.read, p.output));
        let before = GEMINI_4_RISE_MS - 1;
        assert_eq!(rates("gemini-4-carbon-high", before), Some((2.0, 0.10, 10.0)));
        assert_eq!(rates("gemini-4-carbon-high", GEMINI_4_RISE_MS), Some((4.0, 0.20, 20.0)));
        assert_eq!(rates("gemini-4-argon-low", GEMINI_4_RISE_MS), Some((4.0, 0.20, 20.0)));
        assert_eq!(rates("gemini-4-neon-high", GEMINI_RISE_MS), Some((3.0, 0.15, 15.0)));
        assert_eq!(rates("gemini-4-hydrogen", GEMINI_RISE_MS), Some((1.5, 0.075, 7.5)));
        assert_eq!(rates("gemini-3.8-flash-high", GEMINI_4_RISE_MS), Some((0.75, 0.075, 3.75)));
        assert!(rate_epoch("gemini-4-carbon-high", GEMINI_4_RISE_MS));
        assert!(!rate_epoch("gemini-4-carbon-high", before));
        assert!(!rate_epoch("gemini-4-neon-high", GEMINI_RISE_MS), "Neon has no dated change");
        assert!(!rate_epoch("gemini-3.8-flash-high", GEMINI_4_RISE_MS));
        assert!(price("gemini-4-carbonate").is_none(), "a prefix is not an id");
        assert!(price("gemini-4-krypton").is_none(), "unpriced, never guessed");
    }

    #[test]
    fn prices_match_the_published_table_and_the_longest_id_wins() {
        let fable = price("claude-fable-5-1").unwrap();
        assert_eq!(
            (fable.input, fable.write_5m, fable.write_1h, fable.read, fable.output),
            (10.0, 12.5, 20.0, 0.25, 50.0)
        );
        let opus = price("claude-opus-5-5").unwrap();
        assert_eq!((opus.input, opus.write_1h, opus.read, opus.output), (4.0, 8.0, 0.20, 20.0));
        assert_eq!(price("claude-opus-5").unwrap().input, 5.0, "not Opus 5.5's");
        let fable = price("claude-fable-5-2").unwrap();
        assert_eq!(
            (fable.input, fable.write_5m, fable.write_1h, fable.read, fable.output),
            (8.0, 10.0, 16.0, 0.20, 40.0),
            "its own row, not Fable 5's"
        );
        assert_eq!(price("claude-fable-5-2:fast").unwrap().output, 80.0, "the page's fast rate");
        assert_eq!(price("claude-mythos-5-2").unwrap().input, 8.0);
        let sonnet = price("claude-sonnet-5-5").unwrap();
        assert_eq!(
            (sonnet.input, sonnet.write_5m, sonnet.write_1h, sonnet.read, sonnet.output),
            (2.0, 2.5, 4.0, 0.10, 10.0),
            "cache hits at 0.05x input, not Sonnet 5's"
        );
        assert_eq!(price("claude-sonnet-5").unwrap().read, 0.20);
        let haiku = price("claude-haiku-5-5").unwrap();
        assert_eq!(
            (haiku.input, haiku.write_5m, haiku.write_1h, haiku.read, haiku.output),
            (0.10, 0.125, 0.20, 0.01, 0.50)
        );
        assert_eq!(price("claude-opus-4-20250514").unwrap().input, 15.0);
        assert_eq!(price("claude-sonnet-4-5-20250929").unwrap().output, 15.0);
        assert_eq!(price("claude-haiku-4-5-20251001").unwrap().read, 0.10);
        assert_eq!(price("anthropic.claude-opus-5-5").unwrap().input, 4.0);
        assert_eq!(price("claude-opus-4-5@20251101").unwrap().input, 5.0);
        assert_eq!(price("claude-opus-5-5:fast").unwrap().output, 40.0, "fast bills double");
        assert_eq!(price("unknown-model"), None);
        assert_eq!(price("claude-opus-55"), None, "a prefix is not an id");
    }

    /// T-2089: Opus 5.6 and Sonnet 5.6 were priced as Opus 5 and Sonnet 5,
    /// their cache reads 2.5 and 2 times over.
    #[test]
    fn a_claude_version_is_priced_by_its_own_row_or_not_at_all() {
        let rates = |m: &str| price(m).map(|p| (p.input, p.write_5m, p.write_1h, p.read, p.output));
        let opus_5 = Some((5.0, 6.25, 10.0, 0.50, 25.0));
        let opus_5_5 = Some((4.0, 5.0, 8.0, 0.20, 20.0));
        let sonnet_5 = Some((2.0, 2.5, 4.0, 0.20, 10.0));
        let sonnet_5_5 = Some((2.0, 2.5, 4.0, 0.10, 10.0));
        let sonnet_4 = Some((3.0, 3.75, 6.0, 0.30, 15.0));
        for (model, want) in [
            ("claude-opus-5-6", opus_5_5),
            ("claude-opus-5-5", opus_5_5),
            ("claude-opus-5", opus_5),
            ("claude-sonnet-5-6", sonnet_5_5),
            ("claude-sonnet-5-5", sonnet_5_5),
            ("claude-sonnet-5", sonnet_5),
            ("claude-sonnet-4-6", sonnet_4),
            ("claude-sonnet-4-5", sonnet_4),
            ("claude-sonnet-4-0", sonnet_4),
            ("claude-sonnet-4", sonnet_4),
        ] {
            assert_eq!(rates(model), want, "{model}");
            for same in ["-20261101", "@20261101", "-20261101-v1:0", "-high", "-thinking"] {
                assert_eq!(rates(&format!("{model}{same}")), want, "{model}{same}");
            }
            assert_eq!(rates(&format!("anthropic.{model}")), want, "anthropic.{model}");
        }
        assert_eq!(rates("claude-opus-5-6:fast"), Some((8.0, 10.0, 16.0, 0.40, 40.0)));
        for unknown in [
            "claude-opus-5-9",
            "claude-opus-5-9-20270301",
            "claude-opus-5-9-high",
            "claude-opus-5-9:fast",
            "claude-opus-5-10",
            "claude-opus-5-6-1",
            "claude-sonnet-5-9",
            "claude-fable-5-9",
            "claude-mythos-5-9",
            "claude-haiku-5-9",
            "claude-opus-4-9",
            "claude-sonnet-4-9",
        ] {
            assert_eq!(price(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn codex_models_use_verified_standard_prices_without_pricing_unknown_variants() {
        for (model, input, read, output) in [
            ("gpt-6.3-astra", 8.0, 0.40, 40.0),
            ("gpt-6.2-astra", 8.0, 0.40, 40.0),
            ("gpt-6.2-sol", 2.0, 0.10, 10.0),
            ("gpt-6-astra", 10.0, 1.0, 50.0),
            ("gpt-6.1-terra", 1.0, 0.05, 5.0),
            ("gpt-6.1-sol", 2.0, 0.10, 10.0),
            ("gpt-6-sol", 2.0, 0.20, 10.0),
            ("gpt-6-luna", 0.10, 0.01, 0.50),
            ("gpt-5.6-sol", 4.0, 0.40, 20.0),
            ("gpt-5.6-terra", 2.0, 0.20, 12.0),
            ("gpt-5.6-luna", 0.20, 0.02, 1.20),
        ] {
            let actual = price(model).unwrap();
            assert_eq!(
                (actual.input, actual.read, actual.output),
                (input, read, output),
                "{model}"
            );
            assert_eq!(price(&format!("{model}-2026-10-01")), Some(actual));
        }
        assert_eq!(price("gpt-6-astra:fast").unwrap().output, 100.0);
        assert_eq!(price("gpt-6.2-astra:fast").unwrap().output, 80.0, "the page's Fast table");
        let fast = price("gpt-6.3-astra:fast").unwrap();
        assert_eq!(
            (fast.input, fast.read, fast.output),
            (16.0, 0.80, 80.0),
            "the page's Fast table"
        );
        for unknown in [
            "gpt-6.3-sol",
            "gpt-6.2-luna",
            "gpt-6.2-terra",
            "gpt-6.2-astra-law",
            "gpt-6-astra-pro",
            "gpt-6-luna-new",
            "gpt-6-astra-20261001",
            "gpt-5.3-codex-spark",
            "astra",
            "anthropic.gpt-6-astra",
        ] {
            assert_eq!(price(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn codex_cached_input_is_priced_once_and_reasoning_is_already_in_output() {
        let line = r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000000,"cached_input_tokens":800000,"output_tokens":100000,"reasoning_output_tokens":60000}}}}"#;
        let Some(CodexLine::Totals { tokens, .. }) = codex_line(line) else { panic!() };
        let mut cost = TicketCost::default();
        cost.fold("gpt-6-astra", &tokens, 0, 0);
        assert!((cost.usd - 7.8).abs() < 1e-12);
        assert_eq!((cost.tokens, cost.unpriced), (1_100_000, 0));
        assert_eq!((cost.day, cost.week, cost.month), (cost.usd, cost.usd, cost.usd));
    }

    #[test]
    fn a_transcript_message_is_read_once_with_its_cache_split() {
        let line = r#"{"type":"assistant","requestId":"req_1","timestamp":"2026-10-01T16:04:00.000Z","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":2,"output_tokens":286,"cache_creation_input_tokens":33858,"cache_read_input_tokens":28746,"cache_creation":{"ephemeral_1h_input_tokens":33858,"ephemeral_5m_input_tokens":0}}}}"#;
        let t = claude_turn(line).unwrap();
        assert_eq!(t.id, "msg_1|req_1");
        assert_eq!(t.model, "claude-opus-5-5");
        assert_eq!(t.at_ms, 1_790_870_640_000);
        assert_eq!(
            t.tokens,
            Tokens { input: 2, output: 286, write_5m: 0, write_1h: 33858, read: 28746 }
        );
        // 2×4 + 286×20 + 33858×8 + 28746×0.2, per million.
        let want = (2.0 * 4.0 + 286.0 * 20.0 + 33858.0 * 8.0 + 28746.0 * 0.2) / 1e6;
        assert!((usd(&t.model, &t.tokens).unwrap() - want).abs() < 1e-12);
        // An older usage without the split counts its writes as 5-minute ones.
        let old = r#"{"type":"assistant","message":{"id":"m","model":"claude-sonnet-4-5","usage":{"input_tokens":1,"output_tokens":1,"cache_creation_input_tokens":10}}}"#;
        assert_eq!(claude_turn(old).unwrap().tokens.write_5m, 10);
        let fast = r#"{"type":"assistant","message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":1,"speed":"fast"}}}"#;
        assert_eq!(claude_turn(fast).unwrap().model, "claude-opus-5-5:fast");
        assert!(claude_turn(r#"{"type":"user","message":{"usage":{}}}"#).is_none());
        let synthetic =
            r#"{"type":"assistant","message":{"model":"<synthetic>","usage":{"input_tokens":0}}}"#;
        assert!(claude_turn(synthetic).is_none());
    }

    #[test]
    fn codex_totals_move_cached_input_to_reads_and_deltas_restart() {
        let model = r#"{"timestamp":"2026-09-24T09:26:14.228Z","type":"turn_context","payload":{"model":"gpt-6-astra"}}"#;
        assert_eq!(codex_line(model), Some(CodexLine::Model("gpt-6-astra".into())));
        let totals = r#"{"timestamp":"2026-09-24T09:26:14.228Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":2711816,"cached_input_tokens":2499712,"output_tokens":12965,"reasoning_output_tokens":3223,"total_tokens":2724781}}}}"#;
        let Some(CodexLine::Totals { tokens, at_ms, .. }) = codex_line(totals) else { panic!() };
        assert_eq!(at_ms, 1_790_241_974_228);
        assert_eq!((tokens.input, tokens.read, tokens.output), (212_104, 2_499_712, 12_965));
        let later = Tokens { input: 212_200, read: 2_500_000, output: 13_000, ..Tokens::default() };
        assert_eq!(
            delta(&tokens, &later),
            Tokens { input: 96, read: 288, output: 35, ..Tokens::default() }
        );
        let fresh = Tokens { input: 5, ..Tokens::default() };
        assert_eq!(delta(&tokens, &fresh), fresh, "a fall is a new count");
    }

    /// T-969: the lines a context reading is made of. Claude's subagent
    /// message is no reading of the session's own; a compaction is its own
    /// line; Codex names the last request's input and its window beside the
    /// totals, and its compaction is a line of its own.
    #[test]
    fn the_lines_a_context_reading_is_made_of() {
        let side = r#"{"type":"assistant","isSidechain":true,"message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":1}}}"#;
        assert!(claude_turn(side).unwrap().sidechain);
        let main = r#"{"type":"assistant","isSidechain":false,"message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":1}}}"#;
        assert!(!claude_turn(main).unwrap().sidechain);
        let boundary = r#"{"parentUuid":null,"isSidechain":false,"type":"system","subtype":"compact_boundary","content":"Conversation compacted","compactMetadata":{"trigger":"manual","preTokens":49286,"postTokens":12693}}"#;
        assert!(claude_compacted(boundary));
        assert!(!claude_compacted(main));
        let said = r#"{"type":"user","message":{"content":"the \"compact_boundary\" line"}}"#;
        assert!(!claude_compacted(said), "a mention is not the line");
        let tc = r#"{"timestamp":"2026-10-25T00:10:09.223Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":9016293,"cached_input_tokens":8754304,"output_tokens":29773},"last_token_usage":{"input_tokens":54857,"cached_input_tokens":54528,"output_tokens":54},"model_context_window":258400}}}"#;
        let Some(CodexLine::Totals { last_input, window, .. }) = codex_line(tc) else { panic!() };
        assert_eq!((last_input, window), (54_857, Some(258_400)));
        let compacted = r#"{"timestamp":"2026-10-25T00:26:50.065Z","type":"compacted","payload":{"message":"","replacement_history":[]}}"#;
        assert_eq!(codex_line(compacted), Some(CodexLine::Compacted));
    }

    #[test]
    fn a_ticket_account_folds_windows_and_leaves_the_unpriced_unpriced() {
        let now = 1_790_870_640_000;
        let hour = now / 3_600_000;
        let mut c = TicketCost::default();
        let t = Tokens { output: 1_000_000, ..Tokens::default() };
        c.fold("claude-opus-5-5", &t, hour, now);
        c.fold("claude-opus-5-5", &t, hour - 30, now);
        c.fold("unknown-model", &t, hour, now);
        assert_eq!((c.usd, c.day, c.week, c.month), (40.0, 20.0, 40.0, 40.0));
        assert_eq!((c.tokens, c.unpriced), (3_000_000, 1_000_000));
    }

    #[test]
    fn the_words() {
        assert_eq!(usd_word(4.2), "$4.20");
        assert_eq!(usd_word(1240.4), "$1,240");
        assert_eq!(usd_word(0.001), "<$0.01");
        assert_eq!(usd_corner(0.4), "<$1");
        assert_eq!(usd_corner(4.4), "$4");
        assert_eq!(usd_corner(140.0), "$140");
        assert_eq!(usd_corner(1234.0), "$1.2k");
        let w = |usd, tokens, unpriced| WindowCost { usd, tokens, unpriced };
        assert_eq!(corner_word(&w(0., 0, 0)), "");
        assert_eq!(corner_word(&w(3.2, 10, 0)), "$3");
        assert_eq!(corner_word(&w(0.4, 10, 0)), "<$1");
        assert_eq!(corner_word(&w(11.8, 10, 4)), "$11+", "never rounded up past the floor");
        assert_eq!(corner_word(&w(1249., 10, 4)), "$1.2k+");
        assert_eq!(corner_word(&w(0.4, 10, 4)), "?");
        assert_eq!(corner_word(&w(0., 10, 10)), "?");
        assert_eq!(page_words(&w(0., 0, 0)).0, "nothing counted");
        assert_eq!(page_words(&w(3.2, 10, 0)).0, "$3.20");
        assert_eq!(page_words(&w(0., 300_000, 300_000)).0, "300k tokens unpriced");
        assert_eq!(page_words(&w(0.003, 300_010, 300_000)).0, "300k tokens unpriced + under 1¢");
        assert_eq!(
            page_words(&w(11.8, 340_000, 40_000)),
            ("$11.80".into(), Some(" + 40k tokens unpriced".into()))
        );
        assert_eq!(page_words(&w(0.001, 10, 0)).0, "<$0.01");
        // A lower bound never rounds up (T-1894 review), and a float sum a
        // hair under a cent still reads that cent: floors are taken in
        // whole nano-dollars, under the ten a token costs at the least.
        let words = |c: &WindowCost| {
            let (amount, tail) = page_words(c);
            (corner_word(c), amount + &tail.unwrap_or_default())
        };
        assert_eq!(
            words(&w(1000.75, 10, 1)),
            ("$1.0k+".into(), "$1,000 + 1 tokens unpriced".into())
        );
        assert_eq!(words(&w(12345.99, 10, 1)).1, "$12,345 + 1 tokens unpriced");
        assert_eq!(words(&w(0.7 * 0.1, 10, 1)).1, "$0.07 + 1 tokens unpriced");
        assert_eq!(page_words(&w(412.598, 10, 0)).0, "$412.59");
        assert_eq!(corner_word(&w(1099.99, 10, 1)), "$1.0k+");
        // Astra's priced inputs, one unpriced token beside each.
        let priced = |model: &str, t: Tokens| {
            let usd = usd_at(&price_at(model, 0).unwrap(), &t);
            w(usd, t.total() + 1, 1)
        };
        let opus = priced(
            "claude-opus-5-5",
            Tokens { input: 100_000, output: 79_999, read: 99, ..Tokens::default() },
        );
        assert!(opus.usd < 2.0, "{}", opus.usd);
        assert_eq!(words(&opus), ("$1+".into(), "$1.99 + 1 tokens unpriced".into()));
        let lifetime =
            priced("claude-opus-5-5", Tokens { output: 50_049_999, read: 99, ..Tokens::default() });
        assert_eq!(words(&lifetime), ("$1.0k+".into(), "$1,000 + 1 tokens unpriced".into()));
        let haiku =
            priced("claude-haiku-5-5", Tokens { input: 299_999, read: 9, ..Tokens::default() });
        assert_eq!(words(&haiku).1, "$0.02 + 1 tokens unpriced");
        // The neighbours stay as they are: whole amounts read whole.
        assert_eq!(words(&w(2.0, 10, 1)), ("$2+".into(), "$2.00 + 1 tokens unpriced".into()));
        assert_eq!(words(&w(0.03, 10, 1)).1, "$0.03 + 1 tokens unpriced");
        assert_eq!(words(&w(0.29, 10, 1)).1, "$0.29 + 1 tokens unpriced");
        assert_eq!(page_words(&w(0., 10, 10)).0, "10 tokens unpriced");
        assert_eq!(tokens_word(48_500), "48k");
        assert_eq!(tokens_word(1_900_000), "1.9M");
    }
}
