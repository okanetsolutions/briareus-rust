//! Port of core/models.c: what the client API answers with, read into the shapes the screens use. Unknown fields ride
//! along in `raw`.
//!
//! Each C `x_parse(const Json *, X *)` returning bool is `X::parse(&Json) -> Option<X>`; `x_json` is `X::to_json`;
//! `x_free`/`x_copy` are `Drop`/`Clone`. Tristates the C kept as `int` (-1 unset, else 0 or 1) stay `i32`, as
//! [`Json::bool_tristate`] gives them.

use crate::json::Json;

fn string_array_json(items: &[String]) -> Json {
    Json::Array(items.iter().map(Json::from).collect())
}

// MARK: - Connection

/// The token's own record (`client` in what `GET /` answers): this device's token.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub id: String,
    pub label: String,
    /// read, manage or admin
    pub permission: String,
    /// Empty for an admin token, which is held to no project list.
    pub repos: Vec<String>,
    /// Milliseconds since 1970.
    pub expires_at: f64,
    /// The user the token acts as; 0 from a server, or a saved connection, from before it was sent.
    pub user_id: i64,
}

impl Device {
    pub fn parse(value: &Json) -> Option<Device> {
        let id = value.get("id").str()?;
        let label = value.get("label").str()?;
        let permission = value.get("permission").str()?;
        let repos = value.get("repos");
        if !repos.is_array() {
            return None;
        }
        let expires_at = value.get("expiresAt").num()?;
        Some(Device {
            id: id.to_string(),
            label: label.to_string(),
            permission: permission.to_string(),
            repos: repos.dup_strings(),
            expires_at,
            user_id: value.get("userId").num_or(0.0) as i64,
        })
    }
    pub fn to_json(&self) -> Json {
        let mut o = Json::object();
        o.set("id", self.id.as_str());
        o.set("label", self.label.as_str());
        o.set("permission", self.permission.as_str());
        o.set("repos", string_array_json(&self.repos));
        o.set_num("expiresAt", self.expires_at);
        if self.user_id != 0 {
            o.set_num("userId", self.user_id as f64);
        }
        o
    }
    /// A manage or admin token may write.
    pub fn can_manage(&self) -> bool {
        permission_rank(Some(&self.permission)) >= 1
    }
    /// Seconds since 1970.
    pub fn expiry(&self) -> i64 {
        (self.expires_at / 1000.0) as i64
    }
}

/// read 0, manage 1, admin 2; -1 for a permission this app does not know, which may do nothing.
pub fn permission_rank(permission: Option<&str>) -> i32 {
    match permission {
        Some("read") => 0,
        Some("manage") => 1,
        Some("admin") => 2,
        _ => -1,
    }
}

/// What `GET /` answers. `transcribe` is -1 when the server left transcription out (a server from before voice notes),
/// else 0 or 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Discovery {
    pub version: i32,
    pub device: Device,
    pub transcribe: i32,
}

impl Discovery {
    pub fn parse(value: &Json) -> Option<Discovery> {
        let version = value.get("version").int_or(-1);
        if version < 0 {
            return None;
        }
        let device = Device::parse(value.get("client"))?;
        Some(Discovery { version, device, transcribe: value.get("transcribe").bool_tristate() })
    }
}

/// What the server's owner has to do before voice notes work, or `None` when they do.
pub fn discovery_voice_notes_off(transcribe: i32) -> Option<&'static str> {
    match transcribe {
        1 => None,
        0 => Some(
            "Voice notes are off: the server needs OPENAI_TRANSCRIBE_API_KEY and OPENAI_TRANSCRIBE_MODEL, and a restart once they are set.",
        ),
        _ => Some(
            "This server cannot transcribe voice notes yet. Update Briareus on the server to a version whose client API transcribes.",
        ),
    }
}

/// One route the server lists: its method, its path with `{...}` for each parameter, and the least permission that
/// may call it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Route {
    pub method: String,
    pub path: String,
    pub access: String,
}

const METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];

/// Reads the server's OpenAPI document (`paths`, with `x-briareus-access` on each operation) or a saved list of routes.
pub fn routes_parse(value: &Json) -> Option<Vec<Route>> {
    let mut routes = Vec::new();
    if let Some(saved) = value.as_array() {
        for entry in saved {
            let method = entry.get("method").str()?;
            let path = entry.get("path").str()?;
            let access = entry.get("access").str()?;
            routes.push(Route { method: method.into(), path: path.into(), access: access.into() });
        }
    } else {
        // The OpenAPI document: paths, each with its operations by lower-case method.
        let paths = value.get("paths").as_object()?;
        for (path, ops) in paths.iter() {
            for method in METHODS {
                let op = ops.get(&method.to_ascii_lowercase());
                if !op.is_object() {
                    continue;
                }
                // A route that says nothing about who may call it is the operator's.
                let access = op.get("x-briareus-access").str().unwrap_or("admin");
                routes.push(Route { method: method.into(), path: path.into(), access: access.into() });
            }
        }
    }
    Some(routes)
}

pub fn routes_json(routes: &[Route]) -> Json {
    Json::Array(
        routes
            .iter()
            .map(|r| {
                let mut o = Json::object();
                o.set("method", r.method.as_str());
                o.set("path", r.path.as_str());
                o.set("access", r.access.as_str());
                o
            })
            .collect(),
    )
}

/// Segment by segment, a parameter standing for any one segment. Leading and trailing slashes do not count.
/// `None` when the paths differ, else how many segments are a parameter on one side only.
fn paths_match(a: &str, b: &str) -> Option<i32> {
    let sa: Vec<&str> = a.split('/').filter(|s| !s.is_empty()).collect();
    let sb: Vec<&str> = b.split('/').filter(|s| !s.is_empty()).collect();
    // Runs of slashes collapse, as the C skips them between segments.
    if sa.len() != sb.len() {
        return None;
    }
    let mut loose = 0;
    for (x, y) in sa.iter().zip(&sb) {
        let (px, py) = (x.starts_with('{'), y.starts_with('{'));
        if !px && !py && x != y {
            return None;
        }
        if px != py {
            loose += 1;
        }
    }
    Some(loose)
}

/// Whether the server has `method path` (a `{...}` segment on either side matches any) and `permission` ranks high
/// enough. The closest route speaks for the path, as a server's router picks a literal segment over a parameter.
pub fn routes_allow(routes: &[Route], method: &str, path: &str, permission: Option<&str>) -> bool {
    let rank = permission_rank(permission);
    if rank < 0 {
        return false;
    }
    let mut best: Option<(&Route, i32)> = None;
    for r in routes {
        if !r.method.eq_ignore_ascii_case(method) {
            continue;
        }
        if let Some(loose) = paths_match(&r.path, path)
            && best.is_none_or(|(_, b)| loose < b)
        {
            best = Some((r, loose));
        }
    }
    let Some((best, _)) = best else { return false };
    let needed = permission_rank(Some(&best.access));
    needed >= 0 && rank >= needed
}

/// What pairing learned about this device, saved so the next launch opens without asking again first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Connection {
    pub device: Device,
    pub routes: Vec<Route>,
    pub transcribe: i32,
}

impl Connection {
    pub fn parse(value: &Json) -> Option<Connection> {
        let device = Device::parse(value.get("device"))?;
        let routes = value.get("routes");
        if !routes.is_array() {
            return None;
        }
        let routes = routes_parse(routes)?;
        Some(Connection { device, routes, transcribe: value.get("transcribe").bool_tristate() })
    }
    pub fn to_json(&self) -> Json {
        let mut o = Json::object();
        o.set("device", self.device.to_json());
        o.set("routes", routes_json(&self.routes));
        if self.transcribe >= 0 {
            o.set_bool("transcribe", self.transcribe == 1);
        }
        o
    }
}

// MARK: - Projects

/// `has_local`: a local checkout a session can work in; `has_board`: a GitHub Projects board `project_board` reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Project {
    pub repo: String,
    pub label: Option<String>,
    pub has_local: bool,
    pub has_board: bool,
}

impl Project {
    pub fn parse(value: &Json) -> Option<Project> {
        let repo = value.get("repo").str()?;
        Some(Project {
            repo: repo.to_string(),
            label: value.get("label").dup_str(),
            has_local: value.get("hasLocal").bool_is(true),
            has_board: value.get("hasBoard").bool_is(true),
        })
    }
    pub fn to_json(&self) -> Json {
        let mut o = Json::object();
        o.set("repo", self.repo.as_str());
        o.set("label", Json::string_or_null(self.label.as_deref()));
        if self.has_local {
            o.set_bool("hasLocal", true);
        }
        if self.has_board {
            o.set_bool("hasBoard", true);
        }
        o
    }
    /// The label when it has one, else the repository name.
    pub fn title(&self) -> &str {
        match self.label.as_deref() {
            Some(l) if !l.is_empty() => l,
            _ => &self.repo,
        }
    }
}

/// A `projects` answer or a bare array; the elements that do not read are skipped. `None` without a list.
pub fn projects_parse(value: &Json) -> Option<Vec<Project>> {
    let list = if value.is_array() { value } else { value.get("projects") };
    list.as_array().map(|a| a.iter().filter_map(Project::parse).collect())
}

pub fn projects_json(projects: &[Project]) -> Json {
    Json::Array(projects.iter().map(Project::to_json).collect())
}

// MARK: - Sessions

/// A conversation as the server sent it. The object is kept whole, so saved lists round-trip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub raw: Json,
}

impl Session {
    pub fn parse(value: &Json) -> Option<Session> {
        (value.get("id").str().is_some() && value.get("status").str().is_some()).then(|| Session { raw: value.clone() })
    }
    pub fn id(&self) -> &str {
        self.raw.get("id").str_or("")
    }
    pub fn repo(&self) -> Option<&str> {
        self.raw.get("repo").str()
    }
    pub fn status(&self) -> &str {
        self.raw.get("status").str_or("")
    }
    pub fn model(&self) -> Option<&str> {
        self.raw.get("model").str_nonempty()
    }
    pub fn provider(&self) -> Option<&str> {
        self.raw.get("provider").str_nonempty()
    }
    pub fn display_title(&self) -> &str {
        self.raw.get("title").str_nonempty().unwrap_or("New conversation")
    }
    pub fn is_active(&self) -> bool {
        matches!(self.status(), "queued" | "preparing" | "running" | "starting")
    }
    pub fn live_input(&self) -> bool {
        self.raw.get("liveInput").bool_is(true)
    }
    pub fn qa_loop_on(&self) -> bool {
        self.raw.get("qaLoop").is_object()
    }
    pub fn queued(&self) -> &Json {
        self.raw.get("queued")
    }
    /// The pull request this conversation works on, once it has one; 0 without.
    pub fn pull_number(&self) -> i32 {
        let n = self.raw.get("prStatus").get("number").num().or_else(|| self.raw.get("startedOnPr").num());
        match n {
            Some(n) if n >= 1.0 => n as i32,
            _ => 0,
        }
    }
    /// Whether it was started on issue `number`: such a session is named by its prompt's first line, `Issue #N: title`.
    pub fn on_issue(&self, number: i32) -> bool {
        match self.raw.get("title").str() {
            Some(t) if number >= 1 => t.starts_with(&format!("Issue #{number}:")),
            _ => false,
        }
    }
}

pub fn sessions_parse(value: &Json) -> Option<Vec<Session>> {
    let list = if value.is_array() { value } else { value.get("sessions") };
    list.as_array().map(|a| a.iter().filter_map(Session::parse).collect())
}

pub fn sessions_json(sessions: &[Session]) -> Json {
    Json::Array(sessions.iter().map(|s| s.raw.clone()).collect())
}

// MARK: - Transcript

/// One transcript event. The C kept borrowed pointers into `raw`; here they are accessor methods.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    pub raw: Json,
    pub seq: i32,
    pub has_cost: bool,
    pub cost_usd: f64,
    pub has_duration: bool,
    pub duration_ms: f64,
    /// -1 unset, else 0 or 1.
    pub is_error: i32,
}

impl Event {
    pub fn parse(value: &Json) -> Option<Event> {
        value.get("kind").str()?;
        let seq = value.get("seq").num()?;
        let cost = value.get("costUsd").num();
        let duration = value.get("durationMs").num();
        Some(Event {
            raw: value.clone(),
            seq: seq as i32,
            has_cost: cost.is_some(),
            cost_usd: cost.unwrap_or(0.0),
            has_duration: duration.is_some(),
            duration_ms: duration.unwrap_or(0.0),
            is_error: value.get("isError").bool_tristate(),
        })
    }
    pub fn kind(&self) -> Option<&str> {
        self.raw.get("kind").str()
    }
    pub fn t(&self) -> Option<&str> {
        self.raw.get("t").str()
    }
    pub fn text(&self) -> Option<&str> {
        self.raw.get("text").str()
    }
    pub fn name(&self) -> Option<&str> {
        self.raw.get("name").str()
    }
    pub fn summary(&self) -> Option<&str> {
        self.raw.get("summary").str()
    }
    pub fn question(&self) -> Option<&str> {
        self.raw.get("question").str()
    }
    /// The `options` array, or `None` when it is not one.
    pub fn options(&self) -> Option<&Json> {
        Some(self.raw.get("options")).filter(|v| v.is_array())
    }
    /// The `attachments` array, or `None` when it is not one.
    pub fn attachments(&self) -> Option<&Json> {
        Some(self.raw.get("attachments")).filter(|v| v.is_array())
    }
    /// Tool events carry their detail in `summary`; other kinds use `text`.
    pub fn detail(&self) -> Option<&str> {
        self.text().or_else(|| self.summary())
    }
    /// Status and workspace setup output are dashboard plumbing, not part of the conversation.
    pub fn visible(&self) -> bool {
        let kind = self.kind();
        if kind == Some("status") {
            return false;
        }
        self.text().is_some() || self.question().is_some() || matches!(kind, Some("tool" | "tool_error" | "result"))
    }
    /// When the server logged it, in seconds since 1970; `None` without a readable time.
    pub fn time(&self) -> Option<i64> {
        board_date_parse(self.t()?)
    }
}

/// The per-session SSE route sends numbered transcript lines and unnumbered session snapshots.
pub enum SessionEvent {
    Transcript(Event),
    Snapshot(Session),
}

impl SessionEvent {
    pub fn parse(name: &str, value: &Json) -> Option<Self> {
        match name {
            // The server puts the same seq in the message payload and on the SSE id line.
            "message" => Event::parse(value).filter(|event| event.seq > 0).map(Self::Transcript),
            "session" => Session::parse(value).map(Self::Snapshot),
            _ => None,
        }
    }
}

/// Cursor and transcript have one lifetime: saved events restore both, and an empty transcript starts at zero.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    pub events: Vec<Event>,
    pub cursor: i32,
}

impl Transcript {
    pub fn new() -> Self {
        Self::default()
    }
    /// Appends every event of a JSON array not already held, sorted by sequence, and advances the cursor.
    pub fn append(&mut self, events: &Json) {
        let mut added = false;
        for value in events.items() {
            let Some(e) = Event::parse(value) else { continue };
            if self.events.iter().any(|held| held.seq == e.seq) {
                continue;
            }
            self.events.push(e);
            added = true;
        }
        if added {
            self.events.sort_by_key(|e| e.seq);
        }
        let last = self.events.last().map_or(0, |e| e.seq);
        if last > self.cursor {
            self.cursor = last;
        }
    }
    pub fn to_json(&self) -> Json {
        Json::Array(self.events.iter().map(|e| e.raw.clone()).collect())
    }
}

// MARK: - Runtimes

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeModel {
    pub id: String,
    pub label: Option<String>,
    /// `None` when the server sent no `efforts` array.
    pub efforts: Option<Vec<String>>,
    pub default_effort: Option<String>,
}

impl RuntimeModel {
    pub fn title(&self) -> &str {
        match self.label.as_deref() {
            Some(l) if !l.is_empty() => l,
            _ => &self.id,
        }
    }
    fn efforts(&self) -> &[String] {
        self.efforts.as_deref().unwrap_or(&[])
    }
    /// The model's own default effort, else its first.
    fn default_effort(&self) -> Option<&str> {
        self.default_effort.as_deref().or_else(|| self.efforts().first().map(String::as_str))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeProvider {
    pub id: i32,
    pub label: String,
    /// -1 when the server left it out, else 0 or 1.
    pub available: i32,
    pub models: Vec<RuntimeModel>,
    pub default_model: Option<String>,
    pub binary: Option<String>,
}

impl RuntimeProvider {
    /// Only an explicit false greys a provider out; older servers omit the field.
    pub fn is_available(&self) -> bool {
        self.available != 0
    }
}

/// What a start is asked to run on (`provider`, `model`, `effort`). The server may still fall back to a default model
/// or effort.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeChoice {
    pub provider_id: i32,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl RuntimeChoice {
    fn parse(value: &Json) -> Option<RuntimeChoice> {
        let id = value.get("providerId").num()?;
        Some(RuntimeChoice { provider_id: id as i32, model: value.get("model").dup_str(), effort: value.get("effort").dup_str() })
    }
    fn to_json(&self) -> Json {
        let mut o = Json::object();
        o.set_num("providerId", self.provider_id as f64);
        o.set("model", Json::string_or_null(self.model.as_deref()));
        o.set("effort", Json::string_or_null(self.effort.as_deref()));
        o
    }
    /// The start arguments: `provider`, and `model` and `effort` when they are not empty.
    pub fn arguments(&self) -> Json {
        let mut o = Json::object();
        o.set_num("provider", self.provider_id as f64);
        if let Some(m) = self.model.as_deref().filter(|m| !m.is_empty()) {
            o.set("model", m);
        }
        if let Some(e) = self.effort.as_deref().filter(|e| !e.is_empty()) {
            o.set("effort", e);
        }
        o
    }
    /// A choice as text to keep between launches.
    pub fn saved(&self) -> String {
        self.to_json().serialize(true)
    }
    /// Reads [`RuntimeChoice::saved`] back; `None` for text that names no provider.
    pub fn from_saved(text: &str) -> Option<RuntimeChoice> {
        if text.is_empty() {
            return None;
        }
        Self::parse(&Json::parse_str(text)?)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeCatalog {
    /// The project's default runtime (`default`), when it has one.
    pub default: Option<RuntimeChoice>,
    pub providers: Vec<RuntimeProvider>,
}

impl RuntimeCatalog {
    pub fn parse(value: &Json) -> Option<RuntimeCatalog> {
        let providers = value.get("providers").as_array()?;
        let mut out = RuntimeCatalog { default: RuntimeChoice::parse(value.get("default")), providers: Vec::new() };
        for pv in providers {
            let id = pv.get("id").num()?;
            let label = pv.get("label").str()?;
            let models = pv.get("models").as_array()?;
            let mut p = RuntimeProvider {
                id: id as i32,
                label: label.to_string(),
                available: pv.get("available").bool_tristate(),
                models: Vec::with_capacity(models.len()),
                default_model: pv.get("defaultModel").dup_str(),
                binary: pv.get("binary").dup_str(),
            };
            for mv in models {
                let mid = mv.get("id").str()?;
                let efforts = mv.get("efforts");
                p.models.push(RuntimeModel {
                    id: mid.to_string(),
                    label: mv.get("label").dup_str(),
                    efforts: efforts.is_array().then(|| efforts.dup_strings()),
                    default_effort: mv.get("defaultEffort").dup_str(),
                });
            }
            out.providers.push(p);
        }
        Some(out)
    }

    /// Filters runtimes by explicit CLI metadata (`binary`), joined by provider id from `/providers` when older runtimes
    /// omit it. Never infers identity from a label or model name. /runtimes and /providers use the first active
    /// member's id for each account group.
    pub fn for_binary(value: &Json, providers: &Json, binary: Option<&str>) -> Option<RuntimeCatalog> {
        let mut out = Self::parse(value)?;
        let entries = providers.get("providers");
        out.providers.retain_mut(|p| {
            let mut available = p.is_available();
            if p.binary.as_deref().is_none_or(str::is_empty)
                && let Some(entry) = entries.items().iter().find(|e| e.get("id").int_or(0) == p.id)
            {
                p.binary = entry.get("binary").dup_str();
                available = available && !entry.get("available").bool_is(false) && !entry.get("auth").get("loggedIn").bool_is(false);
            }
            available && p.binary.as_deref() == binary && !p.models.is_empty()
        });
        if let Some(def) = out.default.take() {
            out.default = out.offered(&def);
        }
        Some(out)
    }

    pub fn to_json(&self) -> Json {
        let mut o = Json::object();
        o.set("default", self.default.as_ref().map_or(Json::Null, RuntimeChoice::to_json));
        let providers = self
            .providers
            .iter()
            .map(|p| {
                let mut pj = Json::object();
                if let Some(b) = &p.binary {
                    pj.set("binary", b.as_str());
                }
                pj.set_num("id", p.id as f64);
                pj.set("label", p.label.as_str());
                if p.available >= 0 {
                    pj.set_bool("available", p.available == 1);
                }
                pj.set("defaultModel", Json::string_or_null(p.default_model.as_deref()));
                let models = p
                    .models
                    .iter()
                    .map(|m| {
                        let mut mj = Json::object();
                        mj.set("id", m.id.as_str());
                        mj.set("label", Json::string_or_null(m.label.as_deref()));
                        mj.set("efforts", m.efforts.as_deref().map_or(Json::Null, string_array_json));
                        mj.set("defaultEffort", Json::string_or_null(m.default_effort.as_deref()));
                        mj
                    })
                    .collect();
                pj.set("models", Json::Array(models));
                pj
            })
            .collect();
        o.set("providers", Json::Array(providers));
        o
    }

    pub fn provider(&self, id: i32) -> Option<&RuntimeProvider> {
        self.providers.iter().find(|p| p.id == id)
    }
    pub fn model(&self, choice: &RuntimeChoice) -> Option<&RuntimeModel> {
        let p = self.provider(choice.provider_id)?;
        let model = choice.model.as_deref()?;
        p.models.iter().find(|m| m.id == model)
    }
    /// The efforts the chosen model offers; empty without any.
    pub fn efforts(&self, choice: &RuntimeChoice) -> &[String] {
        self.model(choice).map_or(&[], RuntimeModel::efforts)
    }
    /// A provider's model (`model`, else its default, else its first) with that model's own default effort, since
    /// efforts differ between models. `None` for an unknown provider.
    pub fn choice(&self, provider_id: i32, model: Option<&str>) -> Option<RuntimeChoice> {
        let p = self.provider(provider_id)?;
        let picked = model
            .and_then(|m| p.models.iter().find(|x| x.id == m))
            .or_else(|| p.default_model.as_deref().and_then(|d| p.models.iter().find(|x| x.id == d)))
            .or_else(|| p.models.first());
        Some(RuntimeChoice {
            provider_id,
            model: picked.map(|m| m.id.clone()),
            effort: picked.and_then(|m| m.default_effort().map(str::to_string)),
        })
    }
    /// Used when the project has no default runtime and a start therefore needs a provider.
    pub fn first_available(&self) -> Option<RuntimeChoice> {
        let p = self.providers.iter().find(|p| p.is_available())?;
        self.choice(p.id, None)
    }
    /// A pick saved earlier, as this catalog still offers it: `None` once its provider is gone or unavailable or its
    /// model gone; an effort the model no longer offers falls back to the model's default, else its first.
    pub fn offered(&self, saved: &RuntimeChoice) -> Option<RuntimeChoice> {
        let p = self.provider(saved.provider_id).filter(|p| p.is_available())?;
        if saved.model.is_none() {
            if !p.models.is_empty() {
                return None;
            }
            return Some(RuntimeChoice { provider_id: p.id, model: None, effort: saved.effort.clone() });
        }
        let m = self.model(saved)?;
        let effort = saved
            .effort
            .as_deref()
            .and_then(|e| m.efforts().iter().find(|x| *x == e).map(String::as_str))
            .or_else(|| m.default_effort());
        Some(RuntimeChoice { provider_id: p.id, model: Some(m.id.clone()), effort: effort.map(str::to_string) })
    }
    /// "Provider · Model".
    pub fn label(&self, choice: &RuntimeChoice) -> String {
        let p = self.provider(choice.provider_id);
        let model = self.model(choice).map(RuntimeModel::title).or(choice.model.as_deref());
        let mut s = String::new();
        if let Some(p) = p.filter(|p| !p.label.is_empty()) {
            s.push_str(&p.label);
        }
        if let Some(m) = model.filter(|m| !m.is_empty()) {
            if !s.is_empty() {
                s.push_str(" \u{B7} ");
            }
            s.push_str(m);
        }
        s
    }
}

// MARK: - Pull request files

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PullFile {
    pub filename: String,
    pub previous_filename: Option<String>,
    pub status: Option<String>,
    pub patch: Option<String>,
    pub url: Option<String>,
    /// -1 when the server sent none.
    pub additions: i32,
    pub deletions: i32,
}

impl PullFile {
    pub fn parse(value: &Json) -> Option<PullFile> {
        let filename = value.get("filename").str()?;
        Some(PullFile {
            filename: filename.to_string(),
            previous_filename: value.get("previousFilename").dup_str(),
            status: value.get("status").dup_str(),
            patch: value.get("patch").dup_str(),
            url: value.get("url").dup_str(),
            additions: value.get("additions").int_or(-1),
            deletions: value.get("deletions").int_or(-1),
        })
    }
    pub fn to_json(&self) -> Json {
        let count = |n: i32| if n >= 0 { Json::Number(n as f64) } else { Json::Null };
        let mut o = Json::object();
        o.set("filename", self.filename.as_str());
        o.set("previousFilename", Json::string_or_null(self.previous_filename.as_deref()));
        o.set("status", Json::string_or_null(self.status.as_deref()));
        o.set("additions", count(self.additions));
        o.set("deletions", count(self.deletions));
        o.set("patch", Json::string_or_null(self.patch.as_deref()));
        o.set("url", Json::string_or_null(self.url.as_deref()));
        o
    }
}

fn parse_files(list: &Json) -> Option<Vec<PullFile>> {
    list.as_array().map(|a| a.iter().filter_map(PullFile::parse).collect())
}

/// One page of `pull_files`. `next_page` 0 = none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PullFilesPage {
    pub pr: Json,
    pub files: Vec<PullFile>,
    pub next_page: i32,
    pub truncated: bool,
}

impl PullFilesPage {
    pub fn parse(value: &Json) -> Option<PullFilesPage> {
        if !value.is_object() {
            return None;
        }
        Some(PullFilesPage {
            files: parse_files(value.get("files"))?,
            pr: value.get("pr").clone(),
            next_page: value.get("nextPage").int_or(0),
            truncated: value.get("truncated").bool_is(true),
        })
    }
}

/// Pages of one pull request revision. Later pages are pinned to page 1's commits.
#[derive(Clone, Debug, PartialEq)]
pub struct PullFileList {
    pub pr: Json,
    pub files: Vec<PullFile>,
    pub next_page: i32,
    pub truncated: bool,
}

impl Default for PullFileList {
    /// An empty list that starts at page 1.
    fn default() -> Self {
        PullFileList { pr: Json::Null, files: Vec::new(), next_page: 1, truncated: false }
    }
}

impl PullFileList {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn parse(value: &Json) -> Option<PullFileList> {
        if !value.is_object() {
            return None;
        }
        Some(PullFileList {
            files: parse_files(value.get("files"))?,
            pr: value.get("pr").clone(),
            next_page: value.get("nextPage").int_or(0),
            truncated: value.get("truncated").bool_is(true),
        })
    }
    pub fn to_json(&self) -> Json {
        let mut o = Json::object();
        o.set("pr", self.pr.clone());
        o.set("files", Json::Array(self.files.iter().map(PullFile::to_json).collect()));
        o.set("nextPage", if self.next_page != 0 { Json::Number(self.next_page as f64) } else { Json::Null });
        o.set_bool("truncated", self.truncated);
        o
    }
    /// The arguments for the next page, or `None` once every page was read.
    pub fn arguments(&self, repo: Option<&str>, number: i32) -> Option<Json> {
        if self.next_page == 0 {
            return None;
        }
        let mut args = Json::object();
        args.set_str("repo", repo);
        args.set_num("pr", number as f64);
        if self.next_page > 1 {
            args.set_num("page", self.next_page as f64);
            args.set_str("headSha", self.pr.get("headSha").str());
            args.set_str("baseSha", self.pr.get("baseSha").str());
        }
        Some(args)
    }
    pub fn append(&mut self, page: &PullFilesPage) {
        if self.files.is_empty() {
            self.pr = page.pr.clone();
        }
        for f in &page.files {
            if !self.files.iter().any(|held| held.filename == f.filename) {
                self.files.push(f.clone());
            }
        }
        self.next_page = page.next_page;
        self.truncated = page.truncated;
    }
    /// A saved list of the revision this first page belongs to keeps its files and takes the page's details.
    pub fn confirm(&mut self, page: &PullFilesPage) -> bool {
        let Some(head) = page.pr.get("headSha").str() else { return false };
        if Some(head) != self.pr.get("headSha").str() {
            return false;
        }
        if !page.pr.get("baseSha").equal(self.pr.get("baseSha")) {
            return false;
        }
        self.pr = page.pr.clone();
        true
    }
}

// MARK: - Dates

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// GitHub's timestamps come with and without fractional seconds, `Z` or an offset. Seconds since 1970, UTC.
pub fn board_date_parse(value: &str) -> Option<i64> {
    let b = value.as_bytes();
    let mut p = 0usize;
    let at = |p: usize| b.get(p).copied().unwrap_or(0);
    let digits = |p: &mut usize, count: usize| -> Option<i64> {
        let mut v = 0i64;
        for i in 0..count {
            let c = b.get(*p + i).copied().filter(u8::is_ascii_digit)?;
            v = v * 10 + (c - b'0') as i64;
        }
        *p += count;
        Some(v)
    };
    let expect = |p: &mut usize, c: u8| -> Option<()> {
        let ok = b.get(*p) == Some(&c);
        *p += 1;
        ok.then_some(())
    };
    let y = digits(&mut p, 4)?;
    expect(&mut p, b'-')?;
    let mo = digits(&mut p, 2)?;
    expect(&mut p, b'-')?;
    let d = digits(&mut p, 2)?;
    if !matches!(at(p), b'T' | b't' | b' ') {
        return None;
    }
    p += 1;
    let h = digits(&mut p, 2)?;
    expect(&mut p, b':')?;
    let mi = digits(&mut p, 2)?;
    let mut s = 0;
    if at(p) == b':' {
        p += 1;
        s = digits(&mut p, 2)?;
    }
    if matches!(at(p), b'.' | b',') {
        p += 1;
        if !at(p).is_ascii_digit() {
            return None;
        }
        while at(p).is_ascii_digit() {
            p += 1;
        }
    }
    let mut offset = 0i64;
    match at(p) {
        b'Z' | b'z' => p += 1,
        sign @ (b'+' | b'-') => {
            p += 1;
            let oh = digits(&mut p, 2)?;
            if at(p) == b':' {
                p += 1;
            }
            let mut om = 0;
            if at(p).is_ascii_digit() {
                om = digits(&mut p, 2)?;
            }
            offset = if sign == b'-' { -1 } else { 1 } * (oh * 3600 + om * 60);
        }
        _ => return None,
    }
    if p != b.len() {
        return None;
    }
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + s - offset)
}
