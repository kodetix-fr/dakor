//! Board state: what waits for the user, what is done, who is working.
//! Pure: the server holds the connections and sends what `respond` builds.

use crate::error::PageError;
use crate::json::{Json, obj, opt, session_id as id_of};
use crate::risk::{Risk, classify, environment};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Permission,
    Question,
    Plan,
    Denied,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Permission => "permission",
            Kind::Question => "question",
            Kind::Plan => "plan",
            Kind::Denied => "denied",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub id: String,
    pub session: String,
    pub cwd: Option<String>,
    pub kind: Kind,
    pub at: u64,
    pub tool: String,
    pub input: Json,
    pub risk: Risk,
    pub suggestions: Vec<Json>, // Claude Code's own "always allow" proposal
    pub mode: Option<String>,   // permission mode when asked
    pub reason: Option<String>, // auto mode denial reason
    pub seen_waiting: bool,     // the session reported `waiting` since this request arrived
    pub env: Option<String>,    // infrastructure writes: the environment they reach
    pub env_pattern: Option<String>,
    pub steps: Json, // what a shell command will do, part by part, for the card: read once, on arrival
}

/// The page shows a tool's input; a text past 100 000 characters (a Write of a big file) goes to it cut,
/// so that every snapshot does not carry it whole. Answers are built from the full input, kept here.
fn capped(v: &Json) -> Json {
    const MAX: usize = 100_000;
    match v {
        Json::Str(s) if s.len() > MAX => {
            let cut = (0..=MAX).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0);
            Json::Str(format!(
                "{}
… ({} more bytes)",
                &s[..cut],
                s.len() - cut
            ))
        }
        Json::Arr(items) => Json::Arr(items.iter().map(capped).collect()),
        Json::Obj(entries) => Json::Obj(entries.iter().map(|(k, x)| (k.clone(), capped(x))).collect()),
        other => other.clone(),
    }
}

impl Request {
    pub fn to_json(&self) -> Json {
        obj([
            ("id", self.id.as_str().into()),
            ("session", self.session.as_str().into()),
            ("cwd", self.cwd.as_deref().into()),
            ("kind", self.kind.as_str().into()),
            ("at", self.at.into()),
            ("tool", self.tool.as_str().into()),
            ("input", capped(&self.input)),
            ("risk", self.risk.as_str().into()),
            ("suggestions", Json::Arr(self.suggestions.clone())),
            ("mode", self.mode.as_deref().into()),
            ("reason", self.reason.as_deref().into()),
            ("seenWaiting", self.seen_waiting.into()),
            ("env", self.env.as_deref().into()),
            ("envPattern", self.env_pattern.as_deref().into()),
            ("steps", self.steps.clone()),
        ])
    }
}

/// What `claude agents` says a session is doing. A word Dakor does not know is kept as it came: it
/// goes back to the page and to the saved files unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    Busy,
    Waiting,
    Other(String),
}

impl Status {
    fn parse(word: &str) -> Status {
        match word {
            "idle" => Status::Idle,
            "busy" => Status::Busy,
            "waiting" => Status::Waiting,
            other => Status::Other(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Status::Idle => "idle",
            Status::Busy => "busy",
            Status::Waiting => "waiting",
            Status::Other(word) => word,
        }
    }

    /// In a turn: at work, or waiting for an answer.
    pub fn in_turn(&self) -> bool {
        matches!(self, Status::Busy | Status::Waiting)
    }
}

impl Default for Status {
    fn default() -> Status {
        Status::Other(String::new())
    }
}

/// A running session, as `claude agents` lists it and its transcript and hooks complete it. What
/// Dakor reads of it is typed; the rest of the entry goes to the page as it came.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub id: String,
    pub pid: Option<u32>,
    pub name: Option<String>,
    pub cwd: String,
    pub status: Status,
    pub model: Option<String>,
    pub title: Option<String>,
    pub last_active: Option<u64>, // ms, its transcript's last write
    pub last_text: Option<String>,
    pub mode: Option<String>, // the permission mode its hooks last carried
    pub effort: Option<String>,
    pub extra: Json, // the rest: waitingFor, kind, branch, facts, watch, subagents...
}

impl From<Json> for Session {
    fn from(j: Json) -> Session {
        let text = |k: &str| j.get(k).str().filter(|s| !s.is_empty()).map(String::from);
        Session {
            id: id_of(&j).to_string(),
            pid: j.get("pid").num().map(|n| n as u32),
            name: text("name"),
            cwd: j.text("cwd").to_string(),
            status: Status::parse(j.text("status")),
            model: text("model"),
            title: text("title"),
            last_active: j.get("lastActive").num().map(|n| n as u64),
            last_text: text("lastText"),
            mode: text("permissionMode"),
            effort: text("effort"),
            extra: j,
        }
    }
}

impl Session {
    /// What the page gets: the entry with the typed fields over it, its last text left out (it goes with
    /// a done card only).
    pub fn to_json(&self) -> Json {
        let mut j = self.extra.clone();
        j.set("sessionId", self.id.as_str().into());
        j.set("pid", self.pid.map(u64::from).into());
        j.set("name", self.name.as_deref().into());
        j.set("cwd", self.cwd.as_str().into());
        j.set("status", self.status.as_str().into());
        j.set("model", self.model.as_deref().into());
        j.set("title", self.title.as_deref().into());
        j.set("lastActive", self.last_active.into());
        j.set("permissionMode", self.mode.as_deref().into());
        j.set("effort", self.effort.as_deref().into());
        j.remove("lastText");
        j
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub session: String,
    pub cwd: Option<String>,
    pub at: u64,
    pub message: String,
    pub failed: bool,
}

/// An instruction typed in Dakor, delivered once by the session's companion mod.
#[derive(Clone, Debug)]
pub struct Instruction {
    pub text: String,
    pub at: u64,
    pub delivered: Option<u64>,
    pub failed: bool, // its mod took it, then said it did not go in (an unknown command, a refused prompt)
}

/// The permission mode and the effort a session's hooks last carried.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub mode: Option<String>,
    pub effort: Option<String>,
}

#[derive(Default)]
pub struct Board {
    pub requests: Vec<Request>,
    pub sessions: Vec<Session>, // `claude agents --json`, with their transcripts and hooks
    pub done: HashMap<String, Done>,
    pub agents: HashMap<String, HashSet<String>>, // session -> running subagents
    pub usage: HashMap<String, (u64, Json)>,      // session -> last report of its companion mod
    pub inbox: HashMap<String, Vec<Instruction>>, // session -> instructions typed for it, oldest first
    pub connected: HashSet<String>,               // sessions that sent a hook event
    pub environments: Json,                       // the user's patterns, ~/.dakor/environments.json
    settled: Vec<(u64, Request)>,                 // requests answered in the terminal, shown for a while
    costs: HashMap<String, Vec<(u64, f64)>>,      // session -> recent (time, cost in USD)
    quota: Vec<(u64, f64)>,                       // recent (time, 5-hour quota used in %)
    seq: u64,
    pub shown: HashMap<String, Shown>, // session -> what its last hook carried
}

/// What a hook event asks of the user: what tells its request from another of the same tool call.
struct Asked {
    kind: Kind,
    risk: Risk,
    suggestions: Vec<Json>,
    reason: Option<String>,
}

// How long a request answered elsewhere stays in view, and the span the rates are measured over.
const SETTLED_MS: u64 = 120_000;
const RATE_SPAN_MS: u64 = 60 * 60_000;
const RATE_MIN_MS: u64 = 5 * 60_000;

/// Keeps the samples of the last hour, adds this one, and gives the change per millisecond once they span
/// five minutes. A fall (a new quota window) starts over.
fn rate(samples: &mut Vec<(u64, f64)>, now: u64, value: f64) -> Option<f64> {
    if samples.last().is_some_and(|&(_, v)| value < v) {
        samples.clear();
    }
    samples.retain(|&(at, _)| now.saturating_sub(at) <= RATE_SPAN_MS);
    samples.push((now, value));
    let (&(t0, v0), &(t1, v1)) = (samples.first()?, samples.last()?);
    let span = t1.checked_sub(t0).filter(|&d| d >= RATE_MIN_MS)?;
    Some((v1 - v0) / span as f64)
}

/// Drawn once per process: a request id never names another request after a restart, so an answer the
/// page held back for its 5 s cannot land on a new request with the same number.
fn process_tag() -> &'static str {
    static TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TAG.get_or_init(|| crate::sys::random_hex(4).unwrap_or_else(|_| format!("{:x}", crate::sys::now_ms())))
}

// Plan approvals come as AskUserQuestion with a GO option.
fn is_go(label: &str) -> bool {
    label.trim().eq_ignore_ascii_case("go")
}

impl Board {
    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn request(&self, id: &str) -> Option<&Request> {
        self.requests.iter().find(|r| r.id == id)
    }

    /// What the companion mod reports: `$.session.usage()`, stamped on arrival.
    pub fn report(&mut self, session: &str, usage: &Json, now: u64) {
        let mut kept = obj([("context", usage.get("context").clone()), ("rateLimits", usage.get("rateLimits").clone()), ("cost", usage.get("cost").clone())]);
        if let Some(usd) = usage.get("cost").get("usd").num() {
            let per_ms = rate(self.costs.entry(session.to_string()).or_default(), now, usd);
            kept.set("rate", per_ms.map(|r| r * 3_600_000.0).into()); // USD per hour
        }
        self.usage.insert(session.to_string(), (now, kept));
        if let Some(pct) = self.quota().iter().find(|l| l.get("kind").str() == Some("five_hour")).and_then(|l| l.get("percentUsed").num()) {
            rate(&mut self.quota, now, pct);
        }
    }

    /// The account's quota is the same for every session, but each one has the windows of its own last
    /// response, an idle one an old reading: per window, the latest reset wins, then the most used.
    fn quota(&self) -> Vec<Json> {
        let key = |l: &Json| (l.get("resetsAt").str().and_then(crate::sys::parse_iso).unwrap_or(0), l.get("percentUsed").num().unwrap_or(0.0));
        let mut best: Vec<Json> = Vec::new();
        for l in self.usage.values().flat_map(|(_, u)| u.get("rateLimits").items()) {
            match best.iter_mut().find(|b| b.get("kind") == l.get("kind")) {
                Some(b) if key(l) > key(b) => *b = l.clone(),
                Some(_) => {}
                None => best.push(l.clone()),
            }
        }
        best.sort_by(|a, b| a.get("kind").str().cmp(&b.get("kind").str()));
        best
    }

    /// When the 5-hour quota runs dry at the pace of the last hour, if it rises.
    pub fn quota_dry_at(&self) -> Option<u64> {
        let (&(t0, v0), &(t1, v1)) = (self.quota.first()?, self.quota.last()?);
        let per_ms = (v1 - v0) / (t1.checked_sub(t0).filter(|&d| d >= RATE_MIN_MS)? as f64);
        (per_ms > 0.0).then(|| t1 + ((100.0 - v1).max(0.0) / per_ms) as u64)
    }

    /// Queues an instruction: none overwrites another. The delivered ones are kept for the page to say so.
    pub fn instruct(&mut self, session: &str, text: &str, now: u64) {
        self.inbox.entry(session.to_string()).or_default().push(Instruction { text: text.to_string(), at: now, delivered: None, failed: false });
    }

    /// What its mod took and could not hand over: the newest delivered instruction with this text is
    /// marked, for the page to say so. False when none is kept (Dakor restarted meanwhile).
    pub fn failed(&mut self, session: &str, text: &str) -> bool {
        let found = self.inbox.get_mut(session).and_then(|list| list.iter_mut().rev().find(|i| i.delivered.is_some() && !i.failed && i.text == text));
        found.map(|i| i.failed = true).is_some()
    }

    /// The oldest instruction waiting for this session, handed out once: one per sync of its mod.
    pub fn take(&mut self, session: &str, now: u64) -> Option<String> {
        let list = self.inbox.get_mut(session)?;
        let i = list.iter_mut().find(|i| i.delivered.is_none())?;
        i.delivered = Some(now);
        let text = i.text.clone();
        // ponytail: the 10 newest delivered are enough to show what became of the last messages sent.
        if list.iter().filter(|i| i.delivered.is_some()).count() > 10
            && let Some(old) = list.iter().position(|i| i.delivered.is_some())
        {
            list.remove(old);
        }
        Some(text)
    }

    /// A hook event arrived: the request to hold, if any, and the requests it ends.
    pub fn hook(&mut self, event: &str, body: &Json, now: u64) -> (Option<Request>, Vec<String>) {
        let session = body.text("session_id").to_string();
        let tool = body.text("tool_name").to_string();
        let input = if body.get("tool_input").is_null() { Json::empty() } else { body.get("tool_input").clone() };
        if !session.is_empty() {
            self.connected.insert(session.clone());
            // A subagent's hook carries the subagent's mode and effort, not the session's.
            if body.get("agent_id").is_null() {
                let (mode, effort) = (opt(body.get("permission_mode")), opt(body.get("effort").get("level")));
                let kept = self.shown.entry(session.clone()).or_default();
                kept.mode = mode.or(kept.mode.take());
                kept.effort = effort.or(kept.effort.take());
            }
        }
        let mut ended = Vec::new();
        let asked = match event {
            // Questions come through PermissionRequest too, in parallel with the terminal dialog. A held
            // PreToolUse hook would hide that dialog until it answers.
            "PermissionRequest" if tool == "AskUserQuestion" => {
                let plan = input.get("questions").items().iter().any(|q| q.get("options").items().iter().any(|o| is_go(o.text("label"))));
                let (kind, risk) = if plan { (Kind::Plan, Risk::Infra) } else { (Kind::Question, Risk::Read) };
                Some(Asked { kind, risk, suggestions: Vec::new(), reason: None })
            }
            "PermissionRequest" => {
                Some(Asked { kind: Kind::Permission, risk: classify(&tool, &input), suggestions: body.get("permission_suggestions").items().to_vec(), reason: None })
            }
            "PermissionDenied" => Some(Asked { kind: Kind::Denied, risk: classify(&tool, &input), suggestions: Vec::new(), reason: opt(body.get("reason")) }),
            // `dakor install` does not set `Stop` nor, below, `UserPromptSubmit`: settings written by
            // an earlier install send them until it runs again.
            "Stop" | "StopFailure" => {
                ended = self.drop(&session, now);
                let failed = event == "StopFailure";
                let message =
                    opt(body.get("last_assistant_message")).or_else(|| opt(body.get("error"))).unwrap_or_else(|| if failed { "Stopped on error.".into() } else { String::new() });
                self.done.insert(session.clone(), Done { session: session.clone(), cwd: opt(body.get("cwd")), at: now, message, failed });
                None
            }
            "UserPromptSubmit" => {
                ended = self.drop(&session, now);
                self.done.remove(&session);
                None
            }
            // An empty type is an internal agent.
            "SubagentStart" if body.get("agent_type").str().is_some_and(|t| !t.is_empty()) => {
                self.agents.entry(session.clone()).or_default().insert(body.text("agent_id").to_string());
                None
            }
            "SubagentStop" => {
                if let Some(set) = self.agents.get_mut(&session) {
                    set.remove(body.text("agent_id"));
                }
                None
            }
            _ => None,
        };
        let request = asked.map(|asked| {
            self.seq += 1;
            let mut r = Request {
                id: format!("{}-{}", process_tag(), self.seq),
                session,
                cwd: opt(body.get("cwd")),
                kind: asked.kind,
                at: now,
                steps: if matches!(tool.as_str(), "Bash" | "PowerShell") { crate::risk::steps(input.text("command")) } else { Json::Null },
                tool,
                input,
                risk: asked.risk,
                suggestions: asked.suggestions,
                mode: opt(body.get("permission_mode")),
                reason: asked.reason,
                seen_waiting: false,
                env: None,
                env_pattern: None,
            };
            if r.risk == Risk::Infra && matches!(r.kind, Kind::Permission | Kind::Denied) {
                let (env, pattern) = environment(&r.input, &self.environments);
                (r.env, r.env_pattern) = (Some(env), pattern);
            }
            self.requests.push(r.clone());
            r
        });
        (request, ended)
    }

    /// A new reading of `claude agents --json`: the requests whose session stopped waiting, i.e. answered
    /// in the terminal or gone.
    /// ponytail: per session, not per request. With parallel subagents, a request answered in the terminal
    /// while a sibling still waits stays on the board until the turn ends; answering it is harmless.
    pub fn sync(&mut self, list: Vec<Session>, now: u64) -> Vec<String> {
        let before = std::mem::replace(&mut self.sessions, list);
        let gone = |id: &str, now_list: &[Session]| before.iter().any(|s| s.id == id) && !now_list.iter().any(|s| s.id == id);
        let list = &self.sessions;
        self.done.retain(|id, _| !gone(id, list));
        self.agents.retain(|id, _| !gone(id, list));
        self.usage.retain(|id, _| !gone(id, list));
        self.inbox.retain(|id, _| !gone(id, list));
        self.connected.retain(|id| !gone(id, list));
        self.shown.retain(|id, _| !gone(id, list));
        // The mode and effort its hooks last carried go on the session's own entry, where a session that
        // stops is remembered from: it resumes in the mode it was in.
        for s in &mut self.sessions {
            if let Some(shown) = self.shown.get(&s.id) {
                s.mode = shown.mode.clone();
                s.effort = shown.effort.clone();
            }
        }

        // A turn that ended (busy or waiting, now idle) is done until read; a new turn (idle, now busy)
        // means the user typed or an instruction came in. Read off the status rather than from Stop and
        // UserPromptSubmit hooks, whose errors show in every session while Dakor is stopped.
        let mut ended = Vec::new();
        for s in self.sessions.clone() {
            let id = s.id.as_str();
            let was = before.iter().find(|b| b.id == id).map(|b| &b.status);
            if s.status == Status::Idle && was.is_some_and(Status::in_turn) {
                if !self.done.get(id).is_some_and(|d| d.failed) {
                    let cwd = Some(s.cwd.clone()).filter(|c| !c.is_empty());
                    self.done.insert(id.to_string(), Done { session: id.to_string(), cwd, at: now, message: s.last_text.clone().unwrap_or_default(), failed: false });
                }
                ended.extend(self.drop(id, now));
            } else if s.status == Status::Busy && was == Some(&Status::Idle) {
                self.done.remove(id);
            }
        }
        for r in &mut self.requests {
            if self.sessions.iter().any(|s| s.id == r.session && s.status == Status::Waiting) {
                r.seen_waiting = true;
            } else if r.seen_waiting {
                ended.push(r.id.clone());
            }
        }
        let (gone, kept): (Vec<Request>, Vec<Request>) = std::mem::take(&mut self.requests).into_iter().partition(|r| ended.contains(&r.id));
        self.requests = kept;
        self.settled.extend(gone.into_iter().map(|r| (now, r)));
        self.settled.retain(|(at, _)| now.saturating_sub(*at) < SETTLED_MS);
        ended
    }

    // Four ways a request leaves the board. `State::finish` answers its held hook call, then `end`s it.
    // `end` takes it off without a trace: it was answered from the page, or never held. `settle` moves
    // one request to the settled list, shown for a while as answered elsewhere. `drop` settles every
    // request of a session at once and gives their ids, for the caller to `finish`.

    /// A held request whose hook call Claude Code closed: answered in the terminal, or timed out.
    pub fn settle(&mut self, id: &str, now: u64) {
        if let Some(i) = self.requests.iter().position(|r| r.id == id) {
            let r = self.requests.remove(i);
            self.settled.push((now, r));
        }
    }

    pub fn end(&mut self, id: &str) {
        self.requests.retain(|r| r.id != id);
    }

    pub fn read(&mut self, session: &str) {
        self.done.remove(session);
    }

    // The turn moved on without the page: the session's requests were settled in the terminal.
    fn drop(&mut self, session: &str, now: u64) -> Vec<String> {
        let (gone, kept): (Vec<Request>, Vec<Request>) = std::mem::take(&mut self.requests).into_iter().partition(|r| r.session == session);
        self.requests = kept;
        let ids = gone.iter().map(|r| r.id.clone()).collect();
        self.settled.extend(gone.into_iter().map(|r| (now, r)));
        ids
    }

    pub fn snapshot(&self) -> Json {
        let mut requests: Vec<&Request> = self.requests.iter().collect();
        requests.sort_by(|a, b| b.risk.cmp(&a.risk).then(a.at.cmp(&b.at)));
        let sessions = self
            .sessions
            .iter()
            .map(|session| {
                let mut s = session.to_json();
                let id = session.id.clone();
                s.set("agents", self.agents.get(&id).map_or(0, HashSet::len).into());
                if let Some((at, u)) = self.usage.get(&id) {
                    let mut u = u.clone();
                    u.set("at", (*at).into());
                    s.set("usage", u);
                }
                if let Some(list) = self.inbox.get(&id) {
                    let all = list
                        .iter()
                        .map(|i| obj([("text", i.text.as_str().into()), ("at", i.at.into()), ("delivered", i.delivered.into()), ("failed", i.failed.then_some(true).into())]));
                    s.set("instructions", Json::Arr(all.collect()));
                }
                s.set("connected", self.connected.contains(&id).into());
                if let Some(shown) = self.shown.get(&id) {
                    s.set("permissionMode", shown.mode.as_deref().into());
                    s.set("effort", shown.effort.as_deref().into());
                }
                s
            })
            .collect();
        let mut done: Vec<&Done> = self.done.values().collect();
        done.sort_by_key(|d| d.at);
        let quota = self.quota();
        let quota = (!quota.is_empty()).then_some(Json::Arr(quota));
        obj([
            ("requests", Json::Arr(requests.iter().map(|r| r.to_json()).collect())),
            ("sessions", Json::Arr(sessions)),
            (
                "done",
                Json::Arr(
                    done.iter()
                        .map(|d| {
                            obj([
                                ("session", d.session.as_str().into()),
                                ("cwd", d.cwd.as_deref().into()),
                                ("at", d.at.into()),
                                ("message", d.message.as_str().into()),
                                ("failed", d.failed.then_some(true).into()),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("quota", quota.into()),
            ("quotaDryAt", self.quota_dry_at().into()),
            (
                "settled",
                Json::Arr(
                    self.settled
                        .iter()
                        .map(|(at, r)| {
                            let mut j = r.to_json();
                            j.set("settledAt", (*at).into());
                            j
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

/// What the page decides on a request: the `action` of its decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Allow,
    Rule,
    Deny,
    Answer,
    Retry,
    Dismiss,
}

impl Action {
    pub fn parse(word: &str) -> Option<Action> {
        Some(match word {
            "allow" => Action::Allow,
            "rule" => Action::Rule,
            "deny" => Action::Deny,
            "answer" => Action::Answer,
            "retry" => Action::Retry,
            "dismiss" => Action::Dismiss,
            _ => return None,
        })
    }

    /// Whether it lets nothing run: all that passes outside the validated versions of Claude Code.
    pub fn runs_nothing(self) -> bool {
        matches!(self, Action::Deny | Action::Dismiss)
    }
}

/// The hook answer for a decision taken on the page; an error for a decision the request does not allow.
/// The decision: its `action`, `None` for a word that is none of them, and `reason`, `mode`, `answers`,
/// `text`.
pub fn respond(r: &Request, action: Option<Action>, d: &Json) -> Result<Json, PageError> {
    let filled = |key: &str| d.get(key).str().filter(|s| !s.is_empty());
    if action == Some(Action::Dismiss) {
        return Ok(Json::empty()); // no decision: the terminal dialog stays
    }
    let asked = || d.text("action").to_string();
    let out = |event: &str, rest: Vec<(String, Json)>| {
        let mut inner = vec![("hookEventName".to_string(), Json::from(event))];
        inner.extend(rest);
        obj([("hookSpecificOutput", Json::Obj(inner))])
    };
    let decision = |d: Json| out("PermissionRequest", vec![("decision".into(), d)]);
    let deny = |message: &str| decision(obj([("behavior", "deny".into()), ("message", message.into())]));

    match r.kind {
        Kind::Permission => {
            let mut updates = match action {
                Some(Action::Deny) => return Ok(deny(filled("reason").unwrap_or("Denied from Dakor."))),
                Some(Action::Rule) if r.risk == Risk::Infra || r.suggestions.is_empty() => return Err(PageError::NoRule),
                Some(Action::Rule) => r.suggestions.clone(),
                Some(Action::Allow) => Vec::new(),
                _ => return Err(PageError::NotForPermission(asked())),
            };
            if let Some(mode) = filled("mode") {
                updates.push(obj([("type", "setMode".into()), ("mode", mode.into()), ("destination", "session".into())]));
            }
            Ok(decision(obj([("behavior", "allow".into()), ("updatedPermissions", (!updates.is_empty()).then_some(Json::Arr(updates)).into())])))
        }
        Kind::Question | Kind::Plan => {
            match action {
                Some(Action::Deny) => return Ok(deny(filled("reason").unwrap_or("The user declined to answer."))),
                Some(Action::Answer) => {}
                _ => return Err(PageError::NotForQuestion(asked())),
            }
            // A free answer goes back as the message of a deny: AskUserQuestion only accepts option labels.
            if let Some(text) = filled("text") {
                return Ok(deny(&format!("The user answered: {text}")));
            }
            let answers = if d.get("answers").is_null() { Json::empty() } else { d.get("answers").clone() };
            for q in r.input.get("questions").items() {
                let question = q.text("question");
                let labels: Vec<&str> = q.get("options").items().iter().filter_map(|o| o.get("label").str()).collect();
                let picked = answers.text(question);
                let picked: Vec<&str> = picked.split(", ").collect();
                if !picked.iter().all(|l| labels.contains(l)) {
                    return Err(PageError::NoAnswer(question.to_string()));
                }
            }
            let mut input = r.input.clone();
            input.set("answers", answers);
            Ok(decision(obj([("behavior", "allow".into()), ("updatedInput", input)])))
        }
        Kind::Denied if action == Some(Action::Retry) => Ok(out("PermissionDenied", vec![("retry".into(), true.into())])),
        Kind::Denied => Err(PageError::NotForDenial(asked())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "sess-orchard";

    fn j(text: &str) -> Json {
        Json::parse(text).unwrap()
    }

    fn permission(command: &str) -> Json {
        obj([("session_id", S.into()), ("tool_name", "Bash".into()), ("tool_input", obj([("command", command.into())])), ("permission_mode", "default".into())])
    }

    fn ask(labels: &[&str]) -> Json {
        let options = labels.iter().map(|l| obj([("label", (*l).into())])).collect();
        obj([
            ("session_id", S.into()),
            ("tool_name", "AskUserQuestion".into()),
            (
                "tool_input",
                obj([(
                    "questions",
                    Json::Arr(vec![obj([("question", "Ship the plan?".into()), ("header", "Plan".into()), ("multiSelect", false.into()), ("options", Json::Arr(options))])]),
                )]),
            ),
        ])
    }

    /// A decision as the page sends it, answered; an error as its English text.
    fn respond(r: &Request, decision: &Json) -> Result<Json, String> {
        super::respond(r, Action::parse(decision.text("action")), decision).map_err(|e| e.text())
    }

    #[test]
    fn an_action_that_is_none_of_them_applies_to_nothing() {
        let mut b = Board::default();
        let r = b.hook("PermissionRequest", &permission("npm test"), 1).0.unwrap();
        assert_eq!(respond(&r, &j(r#"{"action":"frobnicate"}"#)).unwrap_err(), "frobnicate does not apply to a permission");
        assert_eq!(respond(&r, &j(r#"{"action":"retry"}"#)).unwrap_err(), "retry does not apply to a permission");
        assert_eq!(respond(&r, &j("{}")).unwrap_err(), " does not apply to a permission");
        let q = b.hook("PermissionRequest", &ask(&["Red", "Blue"]), 1).0.unwrap();
        assert_eq!(respond(&q, &j(r#"{"action":"allow"}"#)).unwrap_err(), "allow does not apply to a question");
    }

    fn status(id: &str, status: &str) -> Session {
        obj([("sessionId", id.into()), ("status", status.into())]).into()
    }

    #[test]
    fn requests_are_sorted_by_risk_then_age() {
        let mut b = Board::default();
        for (i, c) in ["npm test", "ls", "git push origin main", "npm run build"].iter().enumerate() {
            b.hook("PermissionRequest", &permission(c), i as u64 + 1);
        }
        let snap = b.snapshot();
        let got: Vec<&str> = snap.get("requests").items().iter().map(|r| r.get("input").get("command").str().unwrap()).collect();
        assert_eq!(got, ["git push origin main", "npm test", "npm run build", "ls"]);
    }

    #[test]
    fn a_session_goes_to_the_page_with_what_came_and_what_was_read() {
        let mut s: Session =
            obj([("sessionId", "a".into()), ("pid", 7u64.into()), ("status", "waiting".into()), ("waitingFor", "permission prompt".into()), ("cwd", "/w".into())]).into();
        assert_eq!((s.pid, &s.status, s.cwd.as_str()), (Some(7), &Status::Waiting, "/w"));
        assert_eq!(
            s.to_json().to_string(),
            r#"{"sessionId":"a","pid":7,"status":"waiting","waitingFor":"permission prompt","cwd":"/w","name":null,"model":null,"title":null,"lastActive":null,"permissionMode":null,"effort":null}"#,
            "as it came, with what Dakor reads over it"
        );
        // A status Dakor does not know, or none at all, goes back as it came.
        for (came, status) in [(r#"{"sessionId":"a","status":"compacting"}"#, Status::Other("compacting".into())), (r#"{"sessionId":"a"}"#, Status::default())] {
            let odd: Session = Json::parse(came).unwrap().into();
            assert_eq!((&odd.status, odd.to_json().get("status").str()), (&status, Some(status.as_str())));
            assert!(!odd.status.in_turn());
        }
        for (word, status) in [("idle", Status::Idle), ("busy", Status::Busy), ("waiting", Status::Waiting)] {
            assert_eq!((Status::parse(word), status.as_str()), (status.clone(), word));
        }
        s.last_text = Some("Done.".into());
        s.mode = Some("plan".into());
        let j = s.to_json();
        assert_eq!(j.get("waitingFor").str(), Some("permission prompt"), "what Dakor does not read goes as it came");
        assert_eq!((j.get("sessionId").str(), j.get("pid").num(), j.get("permissionMode").str()), (Some("a"), Some(7.0), Some("plan")));
        assert!(j.get("lastText").is_null(), "the last text goes with a done card only");
    }

    #[test]
    fn a_big_input_goes_to_the_page_cut_and_stays_whole_on_the_board() {
        let mut b = Board::default();
        let content = "é".repeat(80_000); // 160 000 bytes
        let write = obj([("session_id", S.into()), ("tool_name", "Write".into()), ("tool_input", obj([("file_path", "a.txt".into()), ("content", content.as_str().into())]))]);
        b.hook("PermissionRequest", &write, 1);
        let shown = b.snapshot().get("requests").items()[0].get("input").get("content").str().unwrap().to_string();
        assert!(shown.len() < 100_100 && shown.ends_with("more bytes)"), "{}", shown.len());
        assert_eq!(b.requests[0].input.get("content").str(), Some(content.as_str()));
    }

    #[test]
    fn a_session_keeps_the_mode_its_hooks_carried_on_its_own_entry() {
        let mut b = Board::default();
        b.hook("PermissionRequest", &permission("npm test"), 1);
        b.sync(vec![status(S, "busy")], 2);
        assert_eq!(b.session(S).unwrap().mode.as_deref(), Some("default"), "a session that stops is remembered from this entry");
        b.sync(Vec::new(), 3);
        assert!(b.shown.is_empty(), "forgotten with the session");
    }

    #[test]
    fn a_request_leaves_once_its_session_stops_waiting_not_before_it_was_seen_waiting() {
        let mut b = Board::default();
        let (r, _) = b.hook("PermissionRequest", &permission("npm test"), 1);
        assert!(b.sync(vec![status(S, "busy")], 2).is_empty()); // the hook arrives before the poll shows it
        assert!(b.sync(vec![obj([("sessionId", S.into()), ("status", "waiting".into()), ("waitingFor", "permission prompt".into())]).into()], 3).is_empty());
        assert_eq!(b.sync(vec![status(S, "busy")], 4), [r.unwrap().id]); // answered in the terminal
        assert!(b.requests.is_empty());
    }

    #[test]
    fn stop_ends_the_session_requests_and_marks_it_done_until_read_or_a_new_prompt() {
        let mut b = Board::default();
        let (r, _) = b.hook("PermissionRequest", &permission("npm test"), 1);
        let (_, ended) = b.hook("Stop", &obj([("session_id", S.into()), ("last_assistant_message", "All green.".into())]), 2);
        assert_eq!(ended, [r.unwrap().id]);
        assert_eq!(b.done[S].message, "All green.");
        b.hook("UserPromptSubmit", &obj([("session_id", S.into()), ("prompt", "next".into())]), 3);
        assert!(b.done.is_empty());
        b.hook("Stop", &obj([("session_id", S.into()), ("last_assistant_message", "Done again.".into())]), 4);
        b.read(S);
        assert!(b.done.is_empty());
    }

    #[test]
    fn subagents_are_counted_internal_ones_ignored() {
        let mut b = Board::default();
        b.hook("SubagentStart", &obj([("session_id", S.into()), ("agent_id", "a1".into()), ("agent_type", "reviewer".into())]), 1);
        b.hook("SubagentStart", &obj([("session_id", S.into()), ("agent_id", "a2".into()), ("agent_type", "".into())]), 1);
        b.sync(vec![status(S, "busy")], 2);
        assert_eq!(b.snapshot().get("sessions").items()[0].get("agents").num(), Some(1.0));
        b.hook("SubagentStop", &obj([("session_id", S.into()), ("agent_id", "a1".into())]), 3);
        assert_eq!(b.snapshot().get("sessions").items()[0].get("agents").num(), Some(0.0));
    }

    #[test]
    fn permission_answers() {
        let mut b = Board::default();
        let suggestion = j(r#"{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test:*"}],"behavior":"allow","destination":"localSettings"}"#);
        let mut body = permission("npm test");
        body.set("permission_suggestions", Json::Arr(vec![suggestion.clone()]));
        let r = b.hook("PermissionRequest", &body, 1).0.unwrap();
        assert_eq!(
            respond(&r, &j(r#"{"action":"allow"}"#)).unwrap().to_string(),
            r#"{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}"#
        );
        let rule = respond(&r, &j(r#"{"action":"rule","mode":"acceptEdits"}"#)).unwrap();
        assert_eq!(
            rule.get("hookSpecificOutput").get("decision").get("updatedPermissions").items(),
            [suggestion, j(r#"{"type":"setMode","mode":"acceptEdits","destination":"session"}"#)]
        );
        let deny = respond(&r, &j(r#"{"action":"deny","reason":"use the test script"}"#)).unwrap();
        assert_eq!(deny.get("hookSpecificOutput").get("decision").get("message").str(), Some("use the test script"));
        assert_eq!(respond(&r, &j(r#"{"action":"dismiss"}"#)).unwrap().to_string(), "{}");
    }

    #[test]
    fn an_infrastructure_write_never_becomes_a_rule() {
        let mut b = Board::default();
        let mut body = permission("git push --force");
        body.set("permission_suggestions", j(r#"[{"type":"addRules"}]"#));
        let r = b.hook("PermissionRequest", &body, 1).0.unwrap();
        assert!(respond(&r, &j(r#"{"action":"rule"}"#)).unwrap_err().contains("no rule"));
        assert_eq!(respond(&r, &j(r#"{"action":"allow"}"#)).unwrap().get("hookSpecificOutput").get("decision").get("behavior").str(), Some("allow"));
        assert!(respond(&r, &j(r#"{"action":"deny"}"#)).is_ok());
    }

    #[test]
    fn questions_take_option_labels_a_free_answer_goes_back_as_a_deny_message() {
        let mut b = Board::default();
        let r = b.hook("PermissionRequest", &ask(&["Red", "Blue"]), 1).0.unwrap();
        assert_eq!(r.kind, Kind::Question);
        let allow = respond(&r, &j(r#"{"action":"answer","answers":{"Ship the plan?":"Blue"}}"#)).unwrap();
        assert_eq!(allow.get("hookSpecificOutput").get("decision").get("behavior").str(), Some("allow"));
        assert_eq!(allow.get("hookSpecificOutput").get("decision").get("updatedInput").get("answers").to_string(), r#"{"Ship the plan?":"Blue"}"#);
        assert!(respond(&r, &j(r#"{"action":"answer","answers":{"Ship the plan?":"Green"}}"#)).unwrap_err().contains("no valid answer"));
        let free = respond(&r, &j(r#"{"action":"answer","text":"Green, please"}"#)).unwrap();
        assert_eq!(free.get("hookSpecificOutput").get("decision").get("behavior").str(), Some("deny"));
        assert!(free.get("hookSpecificOutput").get("decision").get("message").str().unwrap().contains("Green, please"));
    }

    #[test]
    fn a_plan_is_an_infrastructure_request() {
        let mut b = Board::default();
        let r = b.hook("PermissionRequest", &ask(&["GO", "No"]), 1).0.unwrap();
        assert_eq!(r.kind, Kind::Plan);
        assert_eq!(b.snapshot().get("requests").items()[0].get("risk").str(), Some("infra"));
        assert!(respond(&r, &j(r#"{"action":"answer","answers":{"Ship the plan?":"GO"}}"#)).is_ok());
        assert!(respond(&r, &j(r#"{"action":"answer","answers":{"Ship the plan?":"No"}}"#)).is_ok());
    }

    #[test]
    fn auto_mode_denials_can_be_retried() {
        let mut b = Board::default();
        let body =
            obj([("session_id", S.into()), ("tool_name", "Bash".into()), ("tool_input", obj([("command", "git push --force".into())])), ("reason", "[Git Destructive]".into())]);
        let r = b.hook("PermissionDenied", &body, 1).0.unwrap();
        assert_eq!(r.reason.as_deref(), Some("[Git Destructive]"));
        assert_eq!(respond(&r, &j(r#"{"action":"retry"}"#)).unwrap().to_string(), r#"{"hookSpecificOutput":{"hookEventName":"PermissionDenied","retry":true}}"#);
        assert!(respond(&r, &j(r#"{"action":"allow"}"#)).is_err());
    }

    #[test]
    fn companion_mod_usage_per_session_freshest_quota_instructions_delivered_once() {
        let mut b = Board::default();
        b.sync(vec![status(S, "busy"), status("sess-quarry", "idle")], 1);
        b.report(S, &j(r#"{"context":{"window":200000,"percent":91},"rateLimits":[{"kind":"five_hour","percentUsed":40}],"cost":{"usd":1.5}}"#), 100);
        b.report("sess-quarry", &j(r#"{"context":{"window":200000,"percent":10},"rateLimits":[{"kind":"five_hour","percentUsed":42}]}"#), 200);
        let snap = b.snapshot();
        let mine = snap.get("sessions").items().iter().find(|s| s.get("sessionId").str() == Some(S)).unwrap().clone();
        assert_eq!(mine.get("usage").get("context").get("percent").num(), Some(91.0));
        assert_eq!(snap.get("quota").to_string(), r#"[{"kind":"five_hour","percentUsed":42}]"#);
        // An idle session reports the windows of its last response: an old one, or without the 5 hours.
        let w = |kind: &str, pct: u32, reset: &str| format!(r#"{{"kind":"{kind}","percentUsed":{pct},"resetsAt":"2026-11-{reset}:00:00Z"}}"#);
        b.report(S, &j(&format!(r#"{{"rateLimits":[{},{}]}}"#, w("five_hour", 30, "02T18"), w("seven_day", 49, "06T14"))), 210);
        b.report("sess-quarry", &j(&format!(r#"{{"rateLimits":[{},{}]}}"#, w("seven_day", 47, "06T14"), w("five_hour", 90, "02T09"))), 220);
        assert_eq!(b.snapshot().get("quota").to_string(), format!("[{},{}]", w("five_hour", 30, "02T18"), w("seven_day", 49, "06T14")));
        b.report("sess-quarry", &j(&format!(r#"{{"rateLimits":[{}]}}"#, w("seven_day", 47, "06T14"))), 230);
        assert_eq!(b.snapshot().get("quota").items().len(), 2, "the 5 hours stay shown");
        assert_eq!(b.take(S, 250), None);
        b.instruct(S, "Run the linter too.", 300);
        b.instruct(S, "Run the linter too.", 301); // a shortcut sent twice: both arrive, in turn
        assert_eq!(b.take(S, 310).as_deref(), Some("Run the linter too."));
        assert_eq!(b.take(S, 315).as_deref(), Some("Run the linter too."));
        assert_eq!(b.take(S, 320), None);
        assert_eq!(b.inbox[S].iter().map(|i| i.delivered).collect::<Vec<_>>(), [Some(310), Some(315)]);
        for n in 0..12 {
            b.instruct(S, &format!("step {n}"), 330 + n);
            b.take(S, 340 + n);
        }
        assert_eq!(b.inbox[S].len(), 10, "only the 10 newest delivered are kept");
        assert_eq!(b.inbox[S][0].text, "step 2");
        b.sync(vec![status("sess-quarry", "idle")], 400); // the session ended
        assert!(!b.usage.contains_key(S));
        assert!(!b.inbox.contains_key(S));
    }

    #[test]
    fn infrastructure_writes_carry_their_environment_and_settled_requests_stay_in_view() {
        let mut b = Board { environments: j(r#"{"prod":["db-prod"]}"#), ..Board::default() };
        let (prod, _) = b.hook("PermissionRequest", &permission("psql -h db-prod -c 'vacuum'"), 1);
        let (unknown, _) = b.hook("PermissionRequest", &permission("ssh bastion"), 1);
        let (local, _) = b.hook("PermissionRequest", &permission("npm test"), 1);
        assert_eq!((prod.unwrap().env.as_deref(), unknown.unwrap().env.as_deref(), local.unwrap().env), (Some("prod"), Some("unknown"), None));
        b.sync(vec![obj([("sessionId", S.into()), ("status", "waiting".into())]).into()], 2);
        let ended = b.sync(vec![status(S, "busy")], 3); // answered in the terminal
        assert_eq!(ended.len(), 3);
        assert_eq!(b.snapshot().get("settled").items().len(), 3);
        b.sync(vec![status(S, "busy")], 3 + SETTLED_MS);
        assert!(b.snapshot().get("settled").items().is_empty());
    }

    #[test]
    fn cost_rate_and_quota_running_dry() {
        let mut b = Board::default();
        let usage = |usd: f64, pct: f64| j(&format!(r#"{{"cost":{{"usd":{usd}}},"rateLimits":[{{"kind":"five_hour","percentUsed":{pct}}}]}}"#));
        b.report(S, &usage(1.0, 40.0), 0);
        assert!(b.usage[S].1.get("rate").is_null()); // one sample is no rate
        b.report(S, &usage(1.5, 50.0), 30 * 60_000);
        assert!(b.usage[S].1.get("rate").num().is_some_and(|r| (r - 1.0).abs() < 1e-9)); // 0.5 USD in half an hour
        assert_eq!(b.quota_dry_at(), Some(30 * 60_000 + 150 * 60_000)); // 10 points per half hour, 50 left
        b.report(S, &usage(1.6, 2.0), 31 * 60_000); // a new window: the measure starts over
        assert_eq!(b.quota_dry_at(), None);
    }

    #[test]
    fn a_turn_ending_or_starting_is_read_off_the_session_status() {
        let mut b = Board::default();
        b.sync(vec![status(S, "idle")], 1); // first sight: nothing to say yet
        assert!(b.done.is_empty());
        b.sync(vec![status(S, "busy")], 2);
        let (r, _) = b.hook("PermissionRequest", &permission("npm test"), 2);
        let ended = b.sync(vec![obj([("sessionId", S.into()), ("status", "idle".into()), ("lastText", "All green.".into())]).into()], 3);
        assert_eq!(ended, [r.unwrap().id]);
        assert_eq!(b.done[S], Done { session: S.into(), cwd: None, at: 3, message: "All green.".into(), failed: false });
        assert!(b.snapshot().get("sessions").items()[0].get("lastText").is_null());
        b.sync(vec![status(S, "busy")], 4); // the user typed something
        assert!(b.done.is_empty());
    }
}
