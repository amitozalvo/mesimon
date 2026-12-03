use super::*;
use crate::agents::codex::dispatch::{self, Action, Answer, Outcome, Receipt, Request};

const BOARD_ID: &str = "mesimon-board-";
const MAX_REQUESTS: usize = 128;

#[derive(Default)]
pub(super) struct BoardInput {
    active: Option<Active>,
    requests: BTreeMap<String, ServerRequest>,
    answered: BTreeSet<String>,
    remapped: BTreeMap<String, Value>,
    model: Option<ThreadModel>,
    config_reads: BTreeMap<String, String>,
    plan_efforts: BTreeMap<String, Value>,
    plan_preset: Option<Value>,
    preset_request: Option<Value>,
    native_shell: Option<NativeShell>,
    native_settings: BTreeMap<String, String>,
    deferred_native: std::collections::VecDeque<Value>,
}

struct ThreadModel {
    thread: String,
    cwd: String,
    model: String,
}

struct NativeShell {
    request_id: Value,
    thread: Value,
    item: Option<String>,
}

struct ServerRequest {
    offer: uuid::Uuid,
    frame: Value,
}

struct Active {
    request: Request,
    refusal: Option<dispatch::RefusalCause>,
    replied: bool,
    turn: Option<String>,
    user_turn: Option<String>,
    shell_item: Option<String>,
    shell_done: bool,
    shell_terminal: bool,
    shell_buffer: Vec<Value>,
    request_id: Option<Value>,
    started: Instant,
}

impl Active {
    fn new(request: Request) -> Self {
        Self {
            request,
            refusal: None,
            replied: false,
            turn: None,
            user_turn: None,
            shell_item: None,
            shell_done: false,
            shell_terminal: false,
            shell_buffer: Vec::new(),
            request_id: None,
            started: Instant::now(),
        }
    }

    fn wire_id(&self) -> String {
        format!("{BOARD_ID}{}", self.request.id)
    }

    fn idle_shell(&self) -> bool {
        matches!(self.request.action, Action::Shell { turn: None, .. })
    }
}

fn supports_bound_input(params: &Value) -> bool {
    fn version_tuple(version: &str) -> Option<(u32, u32, u32)> {
        let mut parts = version.split(['-', '+']).next()?.split('.');
        let version =
            (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        parts.next().is_none().then_some(version)
    }

    params["capabilities"]["experimentalApi"] == true
        && params["clientInfo"]["version"]
            .as_str()
            .and_then(version_tuple)
            .is_some_and(|version| version >= (0, 172, 0))
}

impl BoardInput {
    pub(super) fn native(
        &mut self,
        msg: &mut Value,
        observation: &mut Observation,
    ) -> Result<bool> {
        if msg["method"] == "initialize" {
            observation.snapshot.bound_input = supports_bound_input(&msg["params"]);
        }
        if !observation.snapshot.bound_input {
            return Ok(true);
        }
        let Some(key) = dispatch::wire_id(&msg["id"]) else { return Ok(true) };
        let method = msg["method"].as_str();
        let params = &msg["params"];
        if self.active.as_ref().is_some_and(|a| {
            matches!(a.request.action, Action::Shell { .. })
                && params["threadId"] == a.request.thread
                && matches!(method, Some("turn/start" | "turn/steer" | "thread/shellCommand"))
        }) {
            if self.deferred_native.len() >= MAX_REQUESTS {
                bail!("too many Codex inputs waiting for its user shell");
            }
            self.deferred_native.push_back(msg.clone());
            return Ok(false);
        }
        if msg.get("method").is_none() {
            if self.answered.contains(&key) {
                return Ok(false);
            }
            self.requests.remove(&key);
        } else if msg["id"].as_str().is_some_and(|id| id.starts_with(BOARD_ID)) {
            if self.remapped.len() >= MAX_REQUESTS {
                bail!("too many colliding Codex request IDs");
            }
            let id = format!("mesimon-native-{}", uuid::Uuid::new_v4());
            self.remapped.insert(id.clone(), msg["id"].clone());
            msg["id"] = json!(id);
        }
        if msg["method"] == "collaborationMode/list" {
            self.preset_request = Some(msg["id"].clone());
        }
        if msg["method"] == "config/read" {
            if let (Some(id), Some(cwd)) =
                (dispatch::wire_id(&msg["id"]), msg["params"]["cwd"].as_str())
            {
                if self.config_reads.len() < MAX_REQUESTS {
                    self.config_reads.insert(id, cwd.into());
                }
            }
        }
        if msg["method"] == "thread/settings/update" {
            if let (Some(id), Some(thread)) =
                (dispatch::wire_id(&msg["id"]), msg["params"]["threadId"].as_str())
            {
                if self.native_settings.len() >= MAX_REQUESTS {
                    bail!("too many pending Codex settings updates");
                }
                self.native_settings.insert(id, thread.into());
            }
        }
        if msg["method"] == "thread/shellCommand"
            && msg["params"]["threadId"].as_str() == observation.snapshot.thread_id.as_deref()
        {
            self.native_shell = Some(NativeShell {
                request_id: msg["id"].clone(),
                thread: msg["params"]["threadId"].clone(),
                item: None,
            });
        }
        Ok(true)
    }

    pub(super) fn take_native(&mut self) -> Option<Value> {
        if self.active.as_ref().is_some_and(|a| matches!(a.request.action, Action::Shell { .. })) {
            return None;
        }
        self.deferred_native.pop_front()
    }

    pub(super) fn next(
        &mut self,
        config: &RuntimeConfig,
        observation: &mut Observation,
    ) -> Result<Option<Value>> {
        if !observation.snapshot.bound_input {
            return Ok(None);
        }
        if let Some(active) = &self.active {
            if active.shell_item.is_some() || active.started.elapsed() < Duration::from_secs(15) {
                return Ok(None);
            }
            if let Some(active) = &mut self.active {
                for buffered in std::mem::take(&mut active.shell_buffer) {
                    observation.before_server_forward(config, buffered)?;
                }
            }
            self.finish(observation, Outcome::Unknown);
            observation.needs_audit = true;
            observation.publish(config)?;
        }
        let path = dispatch::mailbox(&config.snapshot_path, config.generation);
        let request = match dispatch::read(&path) {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(None),
            Err(error) => {
                eprintln!("Could not read Codex input mailbox: {error}");
                let _ = std::fs::remove_file(path);
                return Ok(None);
            }
        };
        // Publish the receipt before taking responsibility for an input.
        // A replacement writer gets the same receipt from the live runtime.
        if observation.snapshot.receipt.as_ref().is_some_and(|r| r.id == request.id) {
            std::fs::remove_file(path)?;
            return Ok(None);
        }
        let id = request.id;
        let mut active = Active::new(request);
        let frame = self.frame(config, observation, &mut active);
        let outcome = match &frame {
            Ok(_) => Outcome::Pending,
            Err(outcome) => outcome.clone(),
        };
        observation.snapshot.receipt = Some(Receipt {
            id,
            cause: (outcome == Outcome::Refused)
                .then(|| active.refusal.unwrap_or(dispatch::RefusalCause::RejectedBeforeWrite)),
            outcome,
        });
        if let Ok(frame) = &frame {
            observation.record_outgoing(frame, true)?;
            self.active = Some(active);
        }
        observation.publish(config)?;
        std::fs::remove_file(path)?;
        if frame.is_ok()
            && self
                .active
                .as_ref()
                .is_some_and(|a| matches!(a.request.action, Action::PairedStart { .. }))
        {
            use mesimon_core::{
                command::{Command, Envelope, Response},
                mesophon::LocalAction,
                Principal,
            };
            let command = Command::Mesophon {
                action: LocalAction::HandInputPermit {
                    session: config.session,
                    generation: config.generation,
                    dispatch: id,
                },
            };
            let timeout = Some(Duration::from_millis(500));
            let result = crate::oneshot::one_shot(
                &config.snapshot_path.with_file_name("orch.sock"),
                &Envelope { principal: Principal::Local, command },
                timeout,
                timeout,
            );
            if !matches!(result, Ok(Response::Ok)) {
                self.finish(observation, Outcome::Refused);
                observation.publish(config)?;
                return Ok(None);
            }
        }
        Ok(frame.ok())
    }

    fn frame(
        &mut self,
        config: &RuntimeConfig,
        observation: &Observation,
        active: &mut Active,
    ) -> std::result::Result<Value, Outcome> {
        let r = &active.request;
        if r.session != config.session
            || r.generation != config.generation
            || observation.snapshot.thread_id.as_deref() != Some(&r.thread)
        {
            return Err(Outcome::Refused);
        }
        if observation.snapshot.launch_phase != LaunchPhase::Selected
            || r.expires < mesimon_core::clock::now_ms()
        {
            return Err(Outcome::Deferred);
        }
        let Some(ledger) = &observation.ledger else { return Err(Outcome::Deferred) };
        let dismisses_this_plan = r.dismissed_plan.as_ref().is_some_and(|turn| {
            observation.snapshot.turn_id.as_ref() == Some(turn)
                && ledger.state()
                    == &(SessionState::RequiresAction { reason: mesimon_core::board::Reason::Plan })
                && !observation.transport_held()
        });
        let native_shell = self.native_shell.as_ref().is_some_and(|shell| shell.thread == r.thread);
        // A failed turn is over and the thread takes the next one (T-1625):
        // `Idle`-only deferred a crown's ask there on every pass.
        let idle = !native_shell
            && ((matches!(
                ledger.state(),
                SessionState::Idle { .. } | SessionState::Failed { .. }
            ) && !observation.snapshot.observation_hold)
                || dismisses_this_plan);
        let running = ledger.state() == &SessionState::Running
            && !observation.native_requests.values().any(|req| req.role == Role::Foreground);
        let text_params = |text: &str| {
            json!({
                "threadId": r.thread,
                "input": [{"type":"text","text":text,"text_elements":[]}],
                "clientUserMessageId": r.id,
            })
        };
        let settings_pending = self.native_settings.values().any(|thread| thread == &r.thread);
        let (method, params) = match &r.action {
            Action::Start { text, plan, expected_turn }
            | Action::PairedStart { text, plan, expected_turn }
                if idle && !settings_pending && !text.trim().is_empty() =>
            {
                if expected_turn != &observation.snapshot.turn_id
                    || (*plan && observation.snapshot.collaboration_mode.as_deref() != Some("plan"))
                {
                    return Err(Outcome::Refused);
                }
                ("turn/start", text_params(text))
            }
            Action::Steer { turn, text }
                if running && ledger.turn_id() == Some(turn) && !text.trim().is_empty() =>
            {
                let mut params = text_params(text);
                params["expectedTurnId"] = json!(turn);
                ("turn/steer", params)
            }
            Action::Shell { turn, command }
                if !command.trim().is_empty()
                    && !native_shell
                    && !observation
                        .native_requests
                        .values()
                        .any(|req| req.role == Role::Foreground)
                    && match turn {
                        Some(turn) => running && ledger.turn_id() == Some(turn),
                        None => idle,
                    } =>
            {
                ("thread/shellCommand", json!({"threadId":r.thread,"command":command}))
            }
            Action::Plan if idle && !settings_pending => {
                let Some(model) = self.model.as_ref().filter(|model| model.thread == r.thread)
                else {
                    return Err(Outcome::Unsupported);
                };
                let Some(preset) = &self.plan_preset else { return Err(Outcome::Unsupported) };
                let Some(configured) = self.plan_efforts.get(&model.cwd) else {
                    return Err(Outcome::Unsupported);
                };
                let effort =
                    if configured.is_null() { &preset["reasoning_effort"] } else { configured };
                (
                    "thread/settings/update",
                    json!({
                        "threadId":r.thread,
                        "collaborationMode":{"mode":"plan","settings":{
                            "model": preset["model"].as_str().unwrap_or(&model.model),
                            "reasoning_effort":effort, "developer_instructions":null
                        }},
                    }),
                )
            }
            Action::Answer { request, answer } => {
                let Some(open) = self.requests.values().find(|open| open.offer == *request) else {
                    return Err(Outcome::Deferred);
                };
                let wire = open.frame["id"].clone();
                let Some(display_id) = dispatch::wire_id(&wire) else {
                    return Err(Outcome::Unsupported);
                };
                if open.frame["params"]["threadId"] != r.thread
                    || observation.snapshot.request.as_ref().is_none_or(|ask| ask.id != display_id)
                {
                    return Err(Outcome::Deferred);
                }
                let Some(result) = answer_result(&open.frame, answer) else {
                    return Err(Outcome::Unsupported);
                };
                if self.answered.len() >= 1024 {
                    return Err(Outcome::Unsupported);
                }
                active.request_id = Some(wire.clone());
                self.answered.insert(display_id.clone());
                self.requests.remove(&display_id);
                return Ok(json!({"id":wire,"result":result}));
            }
            Action::Steer { turn, .. } if ledger.turn_ended(turn) => {
                active.refusal = Some(dispatch::RefusalCause::TurnEndedBeforeWrite);
                return Err(Outcome::Refused);
            }
            Action::Steer { .. } | Action::Shell { turn: Some(_), .. } => {
                return Err(Outcome::Refused);
            }
            _ => return Err(Outcome::Deferred),
        };
        Ok(json!({"id":active.wire_id(),"method":method,"params":params}))
    }

    /// See server frames in their wire order. Owned replies stay on the
    /// relay and the TUI keeps receiving native notifications unchanged.
    pub(super) fn server(
        &mut self,
        config: &RuntimeConfig,
        observation: &mut Observation,
        msg: &mut Value,
    ) -> Result<bool> {
        let method = msg["method"].as_str();
        let params = &msg["params"];
        let owned_reply =
            method.is_none() && msg["id"].as_str().is_some_and(|id| id.starts_with(BOARD_ID));
        if observation.snapshot.bound_input {
            if let Some(id) = dispatch::wire_id(&msg["id"]).filter(|_| method.is_none()) {
                self.native_settings.remove(&id);
            }
            self.track_settings(observation, msg);
            if let Some(id) = dispatch::wire_id(&msg["id"]).filter(|_| method.is_some()) {
                self.answered.remove(&id);
                if matches!(
                    method,
                    Some("item/tool/requestUserInput" | "item/commandExecution/requestApproval")
                ) && self.requests.len() < MAX_REQUESTS
                    && (msg["params"]["threadId"]
                        == observation.snapshot.thread_id.as_deref().unwrap_or("")
                        || observation.snapshot.thread_id.is_none())
                    && msg.to_string().len() <= 32_768
                {
                    self.requests.insert(
                        id,
                        ServerRequest { offer: uuid::Uuid::new_v4(), frame: msg.clone() },
                    );
                }
            }
            if method == Some("serverRequest/resolved") {
                if let Some(id) = dispatch::wire_id(&params["requestId"]) {
                    self.requests.remove(&id);
                }
            }
        }

        if let Some(native) = self.native_shell.as_mut() {
            let item = &params["item"];
            let shell = params["threadId"] == native.thread
                && item["type"] == "commandExecution"
                && item["source"] == "userShell";
            if shell && method == Some("item/started") {
                native.item = item["id"].as_str().map(str::to_owned);
            }
            if (shell
                && method == Some("item/completed")
                && native.item.is_some()
                && item["id"].as_str() == native.item.as_deref())
                || (method.is_none()
                    && msg["id"] == native.request_id
                    && msg.get("error").is_some())
            {
                self.native_shell = None;
            }
        }
        let skip = self.idle_shell_frame(config, observation, msg)?;
        if !skip {
            observation.before_server_forward(config, msg.clone())?;
        }
        if let Some(outcome) = self.receipt_for(msg) {
            let refresh = observation
                .ledger
                .as_mut()
                .map(|ledger| ledger.observe(config.generation, &json!({})));
            if let Some(update) = refresh {
                observation.apply(update);
            }
            self.finish(observation, outcome);
            observation.publish(config)?;
        }
        let offer = observation
            .snapshot
            .request
            .as_ref()
            .and_then(|ask| self.requests.get(&ask.id))
            .filter(|open| {
                Some(open.frame["params"]["threadId"].as_str().unwrap_or(""))
                    == observation.snapshot.thread_id.as_deref()
            })
            .map(|open| open.offer);
        observation.snapshot.answer_offer = offer;
        if let Some(id) = msg["id"].as_str().filter(|_| method.is_none()) {
            if let Some(native) = self.remapped.remove(id) {
                msg["id"] = native;
            }
        }
        Ok(!owned_reply)
    }

    fn track_settings(&mut self, observation: &Observation, msg: &Value) {
        if msg["method"] == "thread/settings/updated" {
            let params = &msg["params"];
            let settings = &params["threadSettings"];
            if let (Some(thread), Some(model), Some(cwd)) =
                (params["threadId"].as_str(), settings["model"].as_str(), settings["cwd"].as_str())
            {
                if Some(thread) == observation.snapshot.thread_id.as_deref() {
                    self.model = Some(ThreadModel {
                        thread: thread.into(),
                        cwd: cwd.into(),
                        model: model.into(),
                    });
                }
            }
        }
        if msg.get("method").is_none() {
            let result = &msg["result"];
            if let Some(id) = dispatch::wire_id(&msg["id"]) {
                if let Some(cwd) = self.config_reads.remove(&id) {
                    if result["config"].is_object() && self.plan_efforts.len() < MAX_REQUESTS {
                        // The native preset list does not apply the effective
                        // plan_mode_reasoning_effort for the TUI's checkout.
                        self.plan_efforts
                            .insert(cwd, result["config"]["plan_mode_reasoning_effort"].clone());
                    }
                }
                if observation
                    .pending
                    .get(&id)
                    .is_some_and(|s| matches!(s.role, Role::Foreground | Role::Unresolved))
                {
                    if let (Some(thread), Some(model), Some(cwd)) = (
                        result["thread"]["id"].as_str(),
                        result["model"].as_str(),
                        result["cwd"].as_str(),
                    ) {
                        self.model = Some(ThreadModel {
                            thread: thread.into(),
                            cwd: cwd.into(),
                            model: model.into(),
                        });
                    }
                }
            }
            if self.preset_request.as_ref() == Some(&msg["id"]) {
                self.preset_request = None;
                self.plan_preset = result["data"]
                    .as_array()
                    .and_then(|data| {
                        data.iter().find(|v| {
                            v["name"] == "Plan"
                                && v["mode"] == "plan"
                                && v.get("reasoning_effort").is_some()
                        })
                    })
                    .cloned();
            }
        }
    }

    fn finish(&mut self, observation: &mut Observation, outcome: Outcome) {
        let Some(active) = self.active.take() else { return };
        let key = json!(active.wire_id()).to_string();
        observation.native_requests.remove(&key);
        observation.steers.remove(&key);
        observation.snapshot.receipt =
            Some(Receipt { id: active.request.id, outcome, cause: None });
    }

    /// Stock wraps an idle user-shell command in a synthetic turn. Keep it in
    /// the native TUI and out of the task ledger. The board's pending submit
    /// holds the checkout until the identified shell item and RPC settle.
    fn idle_shell_frame(
        &mut self,
        config: &RuntimeConfig,
        observation: &mut Observation,
        msg: &Value,
    ) -> Result<bool> {
        let Some(active) = self.active.as_mut().filter(|a| a.idle_shell()) else {
            return Ok(false);
        };
        let p = &msg["params"];
        if p["threadId"] != active.request.thread {
            return Ok(false);
        }
        let method = msg["method"].as_str();
        let shell = p["item"]["type"] == "commandExecution" && p["item"]["source"] == "userShell";
        if method == Some("item/started") && shell {
            if let (Some(turn), Some(item)) = (p["turnId"].as_str(), p["item"]["id"].as_str()) {
                if active.turn.as_deref() == Some(turn) {
                    active.shell_item = Some(item.into());
                    active.shell_buffer.clear();
                    return Ok(true);
                }
            }
        }
        if matches!(method, Some("thread/status/changed" | "turn/started")) {
            if active.shell_item.is_some() && method == Some("thread/status/changed") {
                return Ok(true);
            }
            if active.shell_item.is_none() && active.shell_buffer.len() < 8 {
                if method == Some("turn/started") {
                    active.turn = p["turn"]["id"].as_str().map(str::to_owned);
                }
                active.shell_buffer.push(msg.clone());
                return Ok(true);
            }
        }
        if active.shell_item.is_some()
            && (p["turnId"].as_str() == active.turn.as_deref()
                || (method == Some("turn/completed")
                    && p["turn"]["id"].as_str() == active.turn.as_deref()))
        {
            return Ok(true);
        }
        if method.is_some_and(|m| m.starts_with("item/") || m.starts_with("turn/"))
            && !active.shell_buffer.is_empty()
        {
            for buffered in std::mem::take(&mut active.shell_buffer) {
                observation.before_server_forward(config, buffered)?;
            }
            active.turn = None;
        }
        Ok(false)
    }

    fn receipt_for(&mut self, msg: &Value) -> Option<Outcome> {
        let pending = self.active.as_mut()?;
        let p = &msg["params"];
        let method = msg["method"].as_str();
        let reply = method.is_none() && msg["id"] == pending.wire_id();
        if reply {
            if let Some(error) = msg.get("error") {
                return Some(if error["code"] == -32601 {
                    Outcome::Unsupported
                } else {
                    Outcome::Refused
                });
            }
            pending.replied = true;
        }
        let same_thread = p["threadId"] == pending.request.thread;
        match &pending.request.action {
            Action::Start { .. } | Action::PairedStart { .. } => {
                if reply {
                    pending.turn = msg["result"]["turn"]["id"].as_str().map(str::to_owned);
                }
                if same_thread
                    && matches!(method, Some("item/started" | "item/completed"))
                    && p["item"]["type"] == "userMessage"
                    && p["item"]["clientId"] == pending.request.id.to_string()
                {
                    pending.user_turn = p["turnId"].as_str().map(str::to_owned);
                }
                let turn = pending.turn.as_ref()?.clone();
                (pending.user_turn.as_ref() == Some(&turn))
                    .then_some(Outcome::Started { turn, client_message: pending.request.id })
            }
            Action::Steer { turn, .. } => reply.then(|| {
                if msg["result"]["turnId"] == *turn {
                    Outcome::Steered
                } else {
                    Outcome::Unknown
                }
            }),
            Action::Shell { turn, .. } => {
                let shell =
                    p["item"]["type"] == "commandExecution" && p["item"]["source"] == "userShell";
                if same_thread
                    && shell
                    && turn.is_some()
                    && p["turnId"].as_str() == turn.as_deref()
                    && method == Some("item/started")
                    && pending.shell_item.is_none()
                {
                    pending.shell_item = p["item"]["id"].as_str().map(str::to_owned);
                }
                if same_thread
                    && shell
                    && method == Some("item/completed")
                    && pending.shell_item.is_some()
                    && p["item"]["id"].as_str() == pending.shell_item.as_deref()
                {
                    pending.shell_done = true;
                }
                pending.shell_terminal |= same_thread
                    && method == Some("turn/completed")
                    && pending.turn.is_some()
                    && p["turn"]["id"].as_str() == pending.turn.as_deref();
                (pending.replied
                    && pending.shell_done
                    && (turn.is_some() || pending.shell_terminal))
                    .then(|| Outcome::ShellCompleted {
                        item: pending.shell_item.clone().unwrap_or_default(),
                    })
            }
            Action::Plan => {
                if same_thread
                    && method == Some("thread/settings/updated")
                    && p["threadSettings"]["collaborationMode"]["mode"] == "plan"
                {
                    pending.user_turn = Some(String::new());
                }
                (pending.replied && pending.user_turn.is_some()).then_some(Outcome::Planning)
            }
            Action::Answer { .. } => (same_thread
                && method == Some("serverRequest/resolved")
                && pending.request_id.as_ref() == Some(&p["requestId"]))
            .then_some(Outcome::Answered),
        }
    }
}

fn answer_result(frame: &Value, answer: &Answer) -> Option<Value> {
    let p = &frame["params"];
    match answer {
        Answer::Choice { label }
            if frame["method"] == "item/tool/requestUserInput" && p["isBlocking"] == true =>
        {
            let [question] = p["questions"].as_array()?.as_slice() else { return None };
            let key = question["id"].as_str()?;
            if key.is_empty() || question["isSecret"] == true {
                return None;
            }
            let options = question["options"].as_array()?;
            if options.len() > crate::agents::codex::Ask::OPTIONS
                || options.iter().filter(|o| o["label"] == *label).count() != 1
            {
                return None;
            }
            Some(json!({"answers":{(key):{"answers":[label]}}}))
        }
        Answer::AllowCommand if frame["method"] == "item/commandExecution/requestApproval" => p
            ["availableDecisions"]
            .as_array()?
            .iter()
            .any(|v| v == "accept")
            .then(|| json!({"decision":"accept"})),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime_config(dir: &std::path::Path) -> RuntimeConfig {
        RuntimeConfig {
            snapshot_path: dir.join("snapshot.json"),
            preview_path: dir.join("preview.json"),
            ..super::super::tests::config()
        }
    }

    fn stage(
        input: &mut BoardInput,
        observation: &mut Observation,
        action: Action,
        method: &str,
    ) -> String {
        observation.snapshot.bound_input = true;
        let active = Active::new(Request {
            id: uuid::Uuid::new_v4(),
            session: observation.snapshot.session,
            generation: observation.snapshot.generation,
            thread: "main".into(),
            expires: 0,
            dismissed_plan: None,
            action,
        });
        let id = active.wire_id();
        observation
            .record_outgoing(&json!({"id":id,"method":method,"params":{"threadId":"main"}}), true)
            .unwrap();
        input.active = Some(active);
        id
    }

    #[test]
    fn start_receipt_requires_its_own_response_and_item_in_either_order() {
        for response_first in [false, true] {
            let mut input = BoardInput::default();
            let mut observation = super::super::tests::selected();
            let wire = stage(
                &mut input,
                &mut observation,
                Action::Start { text: "again".into(), plan: false, expected_turn: None },
                "turn/start",
            );
            let id = input.active.as_ref().unwrap().request.id;
            let reply = json!({"id":wire,"result":{"turn":{"id":"turn"}}});
            let item = |thread: &str, client: uuid::Uuid, turn: &str| {
                json!({"method":"item/completed",
                "params":{"threadId":thread,"turnId":turn,"item":{"type":"userMessage","clientId":client}}})
            };
            let ours = item("main", id, "turn");
            let (first, second) = if response_first { (&reply, &ours) } else { (&ours, &reply) };
            assert!(input.receipt_for(first).is_none());
            assert!(input.receipt_for(&item("other", id, "turn")).is_none());
            assert!(input.receipt_for(&item("main", uuid::Uuid::new_v4(), "turn")).is_none());
            if response_first {
                assert!(input.receipt_for(&item("main", id, "other")).is_none());
            }
            assert_eq!(
                input.receipt_for(second),
                Some(Outcome::Started { turn: "turn".into(), client_message: id })
            );
        }
    }

    #[test]
    fn codex_bound_input_accepts_newer_capable_clients() {
        let supports = |version, experimental| {
            supports_bound_input(&json!({
                "clientInfo":{"version":version},"capabilities":{"experimentalApi":experimental}
            }))
        };
        for version in ["0.172.0", "0.172.1", "0.173.0", "1.0.0"] {
            assert!(supports(version, true), "{version}");
        }
        for version in ["0.171.99", "0.172", "invalid"] {
            assert!(!supports(version, true), "{version}");
        }
        assert!(!supports("0.172.0", false));
    }

    /// T-1625: a turn that ended `failed` is over and its thread takes the
    /// next, so a bound seat's start goes out as `turn/start` there, as at an
    /// idle; an observation hold still defers it.
    #[test]
    fn codex_board_start_goes_out_after_a_failed_turn_unless_held() {
        for held in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let config = runtime_config(dir.path());
            let mut observation = super::super::tests::selected();
            observation.snapshot.bound_input = true;
            let turn = |method, status: Option<&str>| {
                let mut t = json!({"id":"turn","items":[]});
                if let Some(status) = status {
                    t["status"] = json!(status);
                }
                json!({"method":method,"params":{"threadId":"main","turn":t}})
            };
            observation.incoming(&config, turn("turn/started", None)).unwrap();
            observation.incoming(&config, turn("turn/completed", Some("failed"))).unwrap();
            assert!(
                matches!(observation.ledger.as_ref().unwrap().state(), SessionState::Failed { .. }),
                "{:?}",
                observation.ledger.as_ref().unwrap().state()
            );
            assert_eq!(observation.snapshot.turn_id.as_deref(), Some("turn"));
            observation.snapshot.observation_hold = held;
            let mut input = BoardInput::default();
            let request = Request {
                id: uuid::Uuid::new_v4(),
                session: config.session,
                generation: config.generation,
                thread: "main".into(),
                expires: u64::MAX,
                dismissed_plan: None,
                action: Action::Start {
                    text: "carry on".into(),
                    plan: false,
                    expected_turn: Some("turn".into()),
                },
            };
            write_json(&dispatch::mailbox(&config.snapshot_path, config.generation), &request)
                .unwrap();
            let sent = input.next(&config, &mut observation).unwrap();
            let outcome = &observation.snapshot.receipt.as_ref().unwrap().outcome;
            if held {
                assert!(sent.is_none(), "{sent:?}");
                assert_eq!(*outcome, Outcome::Deferred);
            } else {
                let sent = sent.expect("a start on a failed turn goes out");
                assert_eq!(sent["method"], "turn/start");
                assert_eq!(sent["params"]["input"][0]["text"], "carry on");
                assert_eq!(*outcome, Outcome::Pending);
            }
        }
    }

    #[test]
    fn codex_retry_r1_only_a_proven_turn_end_authorizes_recovery() {
        for edge in ["completed", "replaced", "dialog", "rpc_error", "rpc_error_after_item"] {
            let dir = tempfile::tempdir().unwrap();
            let config = runtime_config(dir.path());
            let mut obs = super::super::tests::selected();
            obs.snapshot.bound_input = true;
            let started = |id: &str| json!({"method":"turn/started","params":{"threadId":"main","turn":{"id":id}}});
            obs.incoming(&config, started("old")).unwrap();
            match edge {
                "completed" => obs.incoming(&config, json!({"method":"turn/completed","params":{"threadId":"main","turn":{"id":"old","status":"completed","items":[]}}})).unwrap(),
                "replaced" => obs.incoming(&config, started("new")).unwrap(),
                "dialog" => obs.incoming(&config, json!({"id":12,"method":"item/commandExecution/requestApproval","params":{"threadId":"main","turnId":"old","itemId":"cmd"}})).unwrap(),
                _ => {}
            }
            let request = Request {
                id: uuid::Uuid::new_v4(),
                session: config.session,
                generation: config.generation,
                thread: "main".into(),
                expires: u64::MAX,
                dismissed_plan: None,
                action: Action::Steer { turn: "old".into(), text: "same ask".into() },
            };
            write_json(&dispatch::mailbox(&config.snapshot_path, config.generation), &request)
                .unwrap();
            let mut input = BoardInput::default();
            let frame = input.next(&config, &mut obs).unwrap();
            if edge.starts_with("rpc") {
                let frame = frame.expect("steer crossed the write boundary");
                assert_eq!(frame["method"], "turn/steer");
                if edge == "rpc_error_after_item" {
                    input.server(&config, &mut obs, &mut json!({"method":"item/started","params":{"threadId":"main","turnId":"old","item":{"type":"userMessage","id":"m","clientId":request.id}}})).unwrap();
                }
                input
                    .server(
                        &config,
                        &mut obs,
                        &mut json!({"id":frame["id"],"error":{"code":-32600}}),
                    )
                    .unwrap();
                assert_eq!(obs.snapshot.receipt.as_ref().unwrap().cause, None);
            } else {
                assert!(frame.is_none(), "{edge}");
                let cause = if edge == "dialog" {
                    dispatch::RefusalCause::RejectedBeforeWrite
                } else {
                    dispatch::RefusalCause::TurnEndedBeforeWrite
                };
                assert_eq!(obs.snapshot.receipt.as_ref().unwrap().cause, Some(cause), "{edge}");
            }
            assert_eq!(obs.snapshot.receipt.unwrap().outcome, Outcome::Refused);
        }
        let old: Receipt =
            serde_json::from_value(json!({"id":uuid::Uuid::new_v4(),"outcome":"Refused"})).unwrap();
        assert_eq!(old.cause, None);
    }

    #[test]
    fn paired_hand_runtime_rechecks_the_writer_before_emitting_the_turn() {
        use mesimon_core::{
            command::{Command, Envelope, Response},
            mesophon::LocalAction,
            Principal,
        };
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        for allow in [true, false] {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let config = runtime_config(dir.path());
            let mut observation = super::super::tests::selected();
            observation.snapshot.bound_input = true;
            for (method, status) in
                [("turn/started", "inProgress"), ("turn/completed", "completed")]
            {
                observation
                    .incoming(
                        &config,
                        json!({"method":method,"params":{
                            "threadId":"main","turn":{"id":"turn","items":[],"status":status}
                        }}),
                    )
                    .unwrap();
            }
            let id = uuid::Uuid::new_v4();
            let session = config.session;
            let generation = config.generation;
            let request = Request {
                id,
                session,
                generation,
                thread: "main".into(),
                expires: u64::MAX,
                dismissed_plan: None,
                action: Action::PairedStart {
                    text: "QA".into(),
                    plan: false,
                    expected_turn: Some("turn".into()),
                },
            };
            write_json(&dispatch::mailbox(&config.snapshot_path, generation), &request).unwrap();
            let socket = UnixListener::bind(dir.path().join("orch.sock")).unwrap();
            let writer = std::thread::spawn(move || {
                let (mut peer, _) = socket.accept().unwrap();
                peer.set_nonblocking(false).unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut line = String::new();
                BufReader::new(&peer).read_line(&mut line).unwrap();
                let envelope: Envelope = serde_json::from_str(&line).unwrap();
                assert!(matches!(envelope.principal, Principal::Local));
                assert!(matches!(envelope.command, Command::Mesophon {
                    action: LocalAction::HandInputPermit { session: s, generation: g, dispatch: d }
                } if (s,g,d) == (session,generation,id)));
                let response =
                    if allow { Response::Ok } else { Response::Err { message: "revoked".into() } };
                writeln!(peer, "{}", serde_json::to_string(&response).unwrap()).unwrap();
            });
            let mut input = BoardInput::default();
            let sent = input.next(&config, &mut observation).unwrap();
            writer.join().unwrap();
            if allow {
                let frame = sent.expect("the writer authorized the original operation");
                assert_eq!(frame["method"], "turn/start");
                assert_eq!(frame["params"]["input"][0]["text"], "QA");
            } else {
                assert!(sent.is_none());
                assert_eq!(observation.snapshot.receipt.unwrap().outcome, Outcome::Refused);
                assert!(input.active.is_none());
            }
        }
    }

    #[test]
    fn codex_board_steer_timeout_releases_its_rpc_and_allows_idle_audit() {
        let dir = tempfile::tempdir().unwrap();
        let config = runtime_config(dir.path());
        let mut observation = super::super::tests::selected();
        let mut input = BoardInput::default();
        let id = stage(
            &mut input,
            &mut observation,
            Action::Steer { turn: "turn".into(), text: "steer".into() },
            "turn/steer",
        );
        let key = json!(id).to_string();
        assert!(observation.native_requests.contains_key(&key));
        assert!(observation.steers.contains(&key));
        observation
            .outgoing(&json!({"id":7,"method":"thread/read","params":{"threadId":"main"}}))
            .unwrap();

        input.active.as_mut().unwrap().started -= Duration::from_secs(16);
        assert!(input.next(&config, &mut observation).unwrap().is_none());
        assert_eq!(observation.snapshot.receipt.as_ref().unwrap().outcome, Outcome::Unknown);
        assert!(!observation.native_requests.contains_key(&key));
        assert!(observation.native_requests.contains_key("7"));
        assert!(!observation.steers.contains(&key));
        assert!(observation.needs_audit);

        observation.incoming(&config, json!({"id":7,"result":{}})).unwrap();
        assert!(observation.apply_audit(
            &config,
            Audit {
                revision: observation.revision,
                threads: BTreeMap::from([(
                    "main".into(),
                    json!({
                        "id":"main", "status":{"type":"idle"}, "turns":[]
                    })
                )]),
            }
        ));
        assert!(!observation.needs_audit);
        assert!(!observation.snapshot.observation_hold);
        assert!(!input
            .server(
                &config,
                &mut observation,
                &mut json!({
                    "id":id,"result":{"turnId":"turn"}
                })
            )
            .unwrap());
        assert_eq!(observation.snapshot.steers, 0);
    }

    #[test]
    fn codex_board_rejection_preserves_unobserved_native_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let config = runtime_config(dir.path());
        for (code, outcome) in [(-32600, Outcome::Refused), (-32601, Outcome::Unsupported)] {
            for native_pending in [false, true] {
                let mut observation = super::super::tests::selected();
                if native_pending {
                    observation
                        .outgoing(&json!({
                            "id":"native","method":"turn/start","params":{"threadId":"main"}
                        }))
                        .unwrap();
                    observation.incoming(&config, json!({"id":"native","result":{}})).unwrap();
                }
                assert_eq!(observation.mutation_unobserved, native_pending);
                assert!(observation.native_requests.is_empty());
                let mut input = BoardInput::default();
                let id = stage(
                    &mut input,
                    &mut observation,
                    Action::Steer { turn: "turn".into(), text: "steer".into() },
                    "turn/steer",
                );
                assert!(!input
                    .server(
                        &config,
                        &mut observation,
                        &mut json!({
                            "id":id,"error":{"code":code}
                        })
                    )
                    .unwrap());
                assert_eq!(observation.snapshot.receipt.as_ref().unwrap().outcome, outcome);
                assert_eq!(observation.mutation_unobserved, native_pending);
                assert_eq!(observation.snapshot.observation_hold, native_pending);
            }
        }
    }

    #[test]
    fn codex_shell_and_settings_fence_their_target_without_opening_a_task() {
        let config = super::super::tests::config();
        for method in ["thread/shellCommand", "thread/settings/update"] {
            let mut observation = super::super::tests::selected();
            observation.remember_side("side").unwrap();
            let idle = observation.snapshot.state.clone();
            observation
                .outgoing(&json!({"id":7,"method":method,"params":{"threadId":"main"}}))
                .unwrap();
            observation.apply_transport_hold();
            assert!(observation.native_requests["7"].role == Role::Foreground);
            assert!(observation.snapshot.observation_hold);
            assert_eq!(observation.snapshot.state, idle);
            assert!(!observation.mutation_unobserved);
            assert!(!observation.apply_audit(
                &config,
                Audit {
                    revision: observation.revision,
                    threads: BTreeMap::from([(
                        "main".into(),
                        json!({
                            "id":"main","status":{"type":"idle"},"turns":[]
                        })
                    )]),
                }
            ));
            observation.incoming(&config, json!({"id":7,"result":{}})).unwrap();
            assert!(!observation.snapshot.observation_hold);

            observation
                .outgoing(&json!({"id":8,"method":method,"params":{"threadId":"side"}}))
                .unwrap();
            observation.apply_transport_hold();
            assert!(observation.native_requests["8"].role == Role::Side);
            assert!(observation.snapshot.side_work_hold);
            assert!(!observation.snapshot.observation_hold);
            assert_eq!(observation.snapshot.state, idle);
        }
    }

    #[test]
    fn codex_board_answers_keep_wire_ids_and_arbitrate_native_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let config = runtime_config(dir.path());
        let mut observation = super::super::tests::selected();
        let mut input = BoardInput::default();
        let mut init = json!({"method":"initialize","id":1,"params":{
            "clientInfo":{"version":"0.172.0"},"capabilities":{"experimentalApi":true}
        }});
        input.native(&mut init, &mut observation).unwrap();
        let question = |id: Value, thread| {
            json!({"id":id,"method":"item/tool/requestUserInput","params":{
                "threadId":thread,"turnId":"main-turn", "itemId":"call-item","isBlocking":true,
                "questions":[{"id":"colour","question":"Choose?","options":[{"label":"Green"}]}]
            }})
        };
        input.server(&config, &mut observation, &mut question(json!(0), "main")).unwrap();
        let offer = observation.snapshot.answer_offer.unwrap();
        let request = Request {
            id: uuid::Uuid::new_v4(),
            session: config.session,
            generation: config.generation,
            thread: "main".into(),
            expires: u64::MAX,
            dismissed_plan: None,
            action: Action::Answer {
                request: offer,
                answer: Answer::Choice { label: "Green".into() },
            },
        };
        let path = dispatch::mailbox(&config.snapshot_path, config.generation);
        write_json(&path, &request).unwrap();
        let sent = input.next(&config, &mut observation).unwrap().unwrap();
        assert_eq!(sent, json!({"id":0,"result":{"answers":{"colour":{"answers":["Green"]}}}}));
        let duplicate = |id| json!({"id":id,"result":{}});
        assert!(!input.native(&mut duplicate(json!(0)), &mut observation).unwrap());
        assert!(input.native(&mut duplicate(json!("0")), &mut observation).unwrap());
        let resolved = |id| {
            json!({"method":"serverRequest/resolved",
            "params":{"threadId":"main","requestId":id}})
        };
        input.server(&config, &mut observation, &mut resolved(json!("0"))).unwrap();
        assert_eq!(observation.snapshot.receipt.as_ref().unwrap().outcome, Outcome::Pending);
        input.server(&config, &mut observation, &mut resolved(json!(0))).unwrap();
        assert_eq!(observation.snapshot.receipt.as_ref().unwrap().outcome, Outcome::Answered);
        assert!(!input.native(&mut duplicate(json!(0)), &mut observation).unwrap());
    }
}
