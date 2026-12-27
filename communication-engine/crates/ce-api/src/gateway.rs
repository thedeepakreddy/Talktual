//! The gateway: one transport-neutral request pipeline (ADR-0040 §Gateway).
//!
//! A host (the Talktual bridge) owns the transport. For each connection it
//! calls [`Gateway::connect`], passes every text frame to
//! [`Gateway::handle`], sends what [`Gateway::drain`] returns whenever
//! [`Connection::woken`] fires or a request was handled, and calls
//! [`Gateway::disconnect`] at the end. It runs [`Gateway::pump`] once, on
//! its own task, to feed engine events into the streams.
//!
//! Every request passes the same steps, in order: size limit, JSON, version,
//! request id, operation, deadline, principal (re-checked for keys on every
//! request), project, scope, idempotency rules, body, quota, execution,
//! metering, audit. A failed step answers with the error envelope; nothing
//! after it runs.
//!
//! Locks: one `std::sync::Mutex` over the gateway state, never held across
//! an `.await`. Engine calls run outside it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ce_core::event::{EventEnvelope, EventPayload};
use ce_core::health::{HealthStatus, RuntimeHealth};
use ce_core::ids::{ModeId, SessionId};
use ce_core::lifecycle::RuntimeState;
use ce_core::session::{SessionConfig, SessionState};
use ce_core::time::{Clock, WallTime};
use communication_engine::{Engine, EventSubscription, SubscriptionError};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::auth::{
    CredentialBackend, CredentialStore, LocalPrincipal, Principal, PrincipalKind, ProjectId,
};
use crate::contract::{
    API_REVISION, API_VERSION, AuthenticateBody, CreateCredentialBody, CreateSessionBody,
    CredentialBody, CreditBody, EVENT_SCHEMA_VERSION, Idempotency, ListBody, OpenStreamBody,
    Operation, RecentBody, RequestFrame, ResumeStreamBody, SUPPORTED_VERSIONS, Scope, SessionBody,
    StreamBody, catalog, valid_token,
};
use crate::error::{ApiError, ApiErrorCategory, sanitize_parse_message};
use crate::metering::{
    AuditLog, AuditRecord, Dimension, QuotaConfig, QuotaEnforcer, ReconcileLine, UsageDraft,
    UsageLedger,
};
use crate::stream::{EndReason, GapReason, StreamFrame, StreamItem, StreamState};

/// Longest request id.
const MAX_ID: usize = 64;
/// Longest idempotency key.
const MAX_KEY: usize = 128;

/// Gateway settings. There is deliberately no `Default`: every bound is the
/// host's choice (D-07, K-7). The bridge's values are labelled
/// local-development values.
#[derive(Clone, Debug)]
pub struct GatewayConfig {
    /// The principal a trusted local connection gets without a key (D-18).
    /// `None`: every connection must authenticate with a key.
    pub local: Option<LocalPrincipal>,
    /// Key hashing and generation (A-5). `None`: keys are unavailable.
    pub credentials: Option<CredentialBackend>,
    /// Largest request frame, in bytes.
    pub max_frame_bytes: usize,
    /// Largest `limit` a list may ask for (also its default).
    pub max_list: u32,
    /// Items one stream buffers; also the most credit it can hold.
    pub stream_capacity: u32,
    /// Streams the gateway keeps, all projects.
    pub max_streams: usize,
    /// Sessions the gateway indexes, all projects.
    pub max_sessions: usize,
    /// Usable keys per project.
    pub max_credentials_per_project: usize,
    /// Idempotency results kept, all projects.
    pub idempotency_capacity: usize,
    /// Usage events kept for listing (totals are kept apart).
    pub usage_recent: usize,
    /// Usage dedupe keys remembered.
    pub usage_dedupe: usize,
    /// Audit records kept for listing (counts are kept apart).
    pub audit_recent: usize,
    /// Quotas; empty limits nothing (A-6).
    pub quotas: QuotaConfig,
}

impl GatewayConfig {
    /// Check every bound.
    pub fn validate(&self) -> Result<(), ApiError> {
        let positive = [
            self.max_frame_bytes,
            self.max_list as usize,
            self.stream_capacity as usize,
            self.max_streams,
            self.max_sessions,
            self.max_credentials_per_project,
            self.idempotency_capacity,
            self.usage_recent,
            self.usage_dedupe,
            self.audit_recent,
        ];
        if positive.contains(&0) {
            return Err(ApiError::invalid(
                "gateway.config_invalid",
                "every gateway bound must be positive",
            ));
        }
        self.quotas.validate()
    }
}

/// A reply to one request.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResponseFrame {
    /// Major version.
    pub v: u32,
    /// The request id, when the frame had a valid one.
    pub id: Option<String>,
    /// Whether it succeeded.
    pub ok: bool,
    /// The result, on success.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// The error, on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
    /// The gateway's id for this request.
    pub correlation_id: String,
    /// Whether the result was replayed from an idempotency key.
    pub replayed: bool,
}

/// Anything the gateway sends.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum Outbound {
    /// A reply.
    Response(ResponseFrame),
    /// A stream item.
    Stream(StreamFrame),
}

/// One transport connection. Owned by the host's connection task.
#[derive(Debug)]
pub struct Connection {
    id: u64,
    trusted_local: bool,
    principal: Option<Principal>,
    /// The key's rotation count when it authenticated.
    rotations: Option<u32>,
    wake: Arc<Notify>,
}

impl Connection {
    /// Connection id (gateway-local).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The principal, if any.
    pub fn principal(&self) -> Option<&Principal> {
        self.principal.as_ref()
    }

    /// Resolves when a stream attached to this connection may have frames.
    pub async fn woken(&self) {
        self.wake.notified().await;
    }

    /// The wake signal itself, for a host loop that must borrow the
    /// connection mutably while it waits.
    pub fn notifier(&self) -> Arc<Notify> {
        self.wake.clone()
    }
}

/// Who opened a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionOrigin {
    /// `sessions.create`.
    Api,
    /// The host, adopted into a project (read-only to the API).
    Host,
}

/// A session as clients see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionView {
    /// Public id.
    pub session: String,
    /// State.
    pub state: SessionState,
    /// Who opened it.
    pub origin: SessionOrigin,
    /// Creation time, Unix milliseconds.
    pub created_at_ms: u64,
    /// Mode id.
    pub mode: Option<String>,
    /// Whether the API may close it.
    pub closable: bool,
}

#[derive(Clone, Debug)]
struct SessionEntry {
    id: SessionId,
    public: String,
    project: ProjectId,
    origin: SessionOrigin,
    state: SessionState,
    created_at_ms: u64,
    mode: Option<String>,
}

impl SessionEntry {
    fn open(&self) -> bool {
        matches!(self.state, SessionState::Created | SessionState::Active)
    }

    fn view(&self) -> SessionView {
        SessionView {
            session: self.public.clone(),
            state: self.state,
            origin: self.origin,
            created_at_ms: self.created_at_ms,
            mode: self.mode.clone(),
            closable: self.origin == SessionOrigin::Api && self.open(),
        }
    }
}

#[derive(Debug, Default)]
struct SessionIndex {
    by_public: HashMap<String, SessionEntry>,
    order: VecDeque<String>,
    created: BTreeMap<ProjectId, u64>,
}

impl SessionIndex {
    /// Make room for one entry: evict the oldest ended session.
    fn make_room(&mut self, cap: usize) -> bool {
        if self.by_public.len() < cap {
            return true;
        }
        let victim = self
            .order
            .iter()
            .position(|p| self.by_public.get(p).is_some_and(|e| !e.open()));
        match victim {
            Some(i) => {
                if let Some(p) = self.order.remove(i) {
                    self.by_public.remove(&p);
                }
                true
            }
            None => false,
        }
    }

    fn insert(&mut self, e: SessionEntry) {
        self.order.push_back(e.public.clone());
        self.by_public.insert(e.public.clone(), e);
    }

    fn get(&self, project: &ProjectId, public: &str) -> Result<&SessionEntry, ApiError> {
        match self.by_public.get(public) {
            Some(e) if &e.project == project => Ok(e),
            _ => Err(ApiError::not_found("session.not_found")),
        }
    }

    fn by_id_mut(&mut self, id: SessionId) -> Option<&mut SessionEntry> {
        self.by_public.get_mut(&id.to_string())
    }
}

#[derive(Debug)]
enum IdemEntry {
    Pending {
        op: &'static str,
        fingerprint: String,
    },
    Done {
        op: &'static str,
        fingerprint: String,
        result: Value,
    },
}

#[derive(Debug, Default)]
struct IdempotencyStore {
    map: HashMap<(ProjectId, String), IdemEntry>,
    order: VecDeque<(ProjectId, String)>,
}

impl IdempotencyStore {
    /// Start a keyed request: replay, refuse, or reserve the key.
    fn begin(
        &mut self,
        cap: usize,
        project: &ProjectId,
        key: &str,
        op: &'static str,
        fingerprint: &str,
    ) -> Result<Option<Value>, ApiError> {
        let k = (project.clone(), key.to_owned());
        match self.map.get(&k) {
            Some(IdemEntry::Done {
                op: o,
                fingerprint: f,
                result,
            }) if *o == op && f == fingerprint => return Ok(Some(result.clone())),
            Some(IdemEntry::Pending {
                op: o,
                fingerprint: f,
            }) if *o == op && f == fingerprint => {
                return Err(ApiError::conflict(
                    "idempotency.in_progress",
                    "a request with this idempotency key is still running",
                )
                .retryable(true));
            }
            Some(_) => {
                return Err(ApiError::conflict(
                    "idempotency.key_reused",
                    "this idempotency key was used for a different request",
                ));
            }
            None => {}
        }
        while self.map.len() >= cap {
            let victim = self
                .order
                .iter()
                .position(|k| matches!(self.map.get(k), Some(IdemEntry::Done { .. })));
            match victim.and_then(|i| self.order.remove(i)) {
                Some(old) => {
                    self.map.remove(&old);
                }
                None => {
                    return Err(ApiError::unavailable(
                        "idempotency.full",
                        "too many keyed requests are running; try again",
                    )
                    .retryable(true));
                }
            }
        }
        self.map.insert(
            k.clone(),
            IdemEntry::Pending {
                op,
                fingerprint: fingerprint.to_owned(),
            },
        );
        self.order.push_back(k);
        Ok(None)
    }

    fn complete(&mut self, project: &ProjectId, key: &str, result: &Value) {
        let k = (project.clone(), key.to_owned());
        if let Some(IdemEntry::Pending { op, fingerprint }) = self.map.remove(&k) {
            self.map.insert(
                k,
                IdemEntry::Done {
                    op,
                    fingerprint,
                    result: result.clone(),
                },
            );
        }
    }

    /// A failed request frees its key: failures change nothing, so the same
    /// request may run again.
    fn abandon(&mut self, project: &ProjectId, key: &str) {
        let k = (project.clone(), key.to_owned());
        if matches!(self.map.get(&k), Some(IdemEntry::Pending { .. })) {
            self.map.remove(&k);
            self.order.retain(|o| o != &k);
        }
    }
}

/// Privacy-safe counters (no ids, no content).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct GatewayStats {
    /// Requests received.
    pub requests: u64,
    /// Requests refused or failed.
    pub refused: u64,
    /// Results replayed from idempotency keys.
    pub replayed: u64,
    /// Stream frames delivered (including redeliveries after resume).
    pub frames_delivered: u64,
    /// Engine events dropped as duplicates by streams.
    pub duplicate_events: u64,
    /// Gap items appended after the engine subscription lagged.
    pub gaps: u64,
    /// Streams evicted to make room.
    pub streams_evicted: u64,
}

#[derive(Debug)]
struct State {
    sessions: SessionIndex,
    streams: HashMap<String, StreamState>,
    stream_order: VecDeque<String>,
    opened_by: HashMap<String, String>,
    wakers: HashMap<u64, Arc<Notify>>,
    credentials: CredentialStore,
    idempotency: IdempotencyStore,
    usage: UsageLedger,
    quotas: QuotaEnforcer,
    audit: AuditLog,
    evicted_deliveries: BTreeMap<ProjectId, u64>,
    stats: GatewayStats,
    shut_down: bool,
}

/// What one request resolved to before execution.
#[derive(Debug)]
struct Prepared {
    op: Operation,
    frame: RequestFrame,
    project: Option<ProjectId>,
    principal: Option<Principal>,
}

/// The gateway.
#[derive(Debug)]
pub struct Gateway {
    cfg: GatewayConfig,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    next_conn: AtomicU64,
    next_corr: AtomicU64,
}

fn ms(t: WallTime) -> u64 {
    t.unix_nanos() / 1_000_000
}

fn body<T: DeserializeOwned>(v: Value) -> Result<T, ApiError> {
    let v = if v.is_null() {
        Value::Object(serde_json::Map::new())
    } else {
        v
    };
    serde_json::from_value(v).map_err(|e| {
        ApiError::new(
            ApiErrorCategory::InvalidRequest,
            "request.body_invalid",
            sanitize_parse_message(&e.to_string()),
        )
    })
}

fn to_value(v: impl Serialize) -> Result<Value, ApiError> {
    serde_json::to_value(v).map_err(|_| {
        ApiError::new(
            ApiErrorCategory::Internal,
            "gateway.encode_failed",
            "the result could not be encoded",
        )
    })
}

fn missing_scope(scope: Scope) -> ApiError {
    ApiError::new(
        ApiErrorCategory::Forbidden,
        "scope.missing",
        "the principal lacks the scope this operation needs",
    )
    .detail("scope", scope.as_str())
}

fn health_view(h: &RuntimeHealth) -> Value {
    let (status, reason) = match &h.overall {
        HealthStatus::Unknown => ("unknown", None),
        HealthStatus::Healthy => ("healthy", None),
        HealthStatus::Degraded(r) => ("degraded", Some(r.clone())),
        HealthStatus::Unhealthy(r) => ("unhealthy", Some(r.clone())),
    };
    let ready =
        h.state == RuntimeState::Running && !matches!(h.overall, HealthStatus::Unhealthy(_));
    json!({
        "state": h.state,
        "overall": { "status": status, "reason": reason },
        "ready": ready,
        "modules": h.modules.iter().map(|m| json!({
            "module": m.module.as_str(),
            "state": m.state,
            "health": m.health,
        })).collect::<Vec<_>>(),
    })
}

impl Gateway {
    /// A gateway over `clock`. The host passes the engine to each call.
    pub fn new(cfg: GatewayConfig, clock: Arc<dyn Clock>) -> Result<Self, ApiError> {
        cfg.validate()?;
        let state = State {
            sessions: SessionIndex::default(),
            streams: HashMap::new(),
            stream_order: VecDeque::new(),
            opened_by: HashMap::new(),
            wakers: HashMap::new(),
            credentials: CredentialStore::new(
                cfg.credentials.clone(),
                cfg.max_credentials_per_project,
            ),
            idempotency: IdempotencyStore::default(),
            usage: UsageLedger::new(cfg.usage_recent, cfg.usage_dedupe),
            quotas: QuotaEnforcer::new(cfg.quotas.clone()),
            audit: AuditLog::new(cfg.audit_recent),
            evicted_deliveries: BTreeMap::new(),
            stats: GatewayStats::default(),
            shut_down: false,
        };
        Ok(Self {
            cfg,
            clock,
            state: Mutex::new(state),
            next_conn: AtomicU64::new(1),
            next_corr: AtomicU64::new(1),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves plain data behind; keep
        // serving rather than poisoning every later request.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn now(&self) -> WallTime {
        self.clock.wall()
    }

    /// Open a connection. `trusted_local` says the transport is the one the
    /// host trusts for the local principal (the bridge: loopback with an
    /// allowed origin).
    pub fn connect(&self, trusted_local: bool) -> Connection {
        let id = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let wake = Arc::new(Notify::new());
        self.lock().wakers.insert(id, wake.clone());
        let principal = match (&self.cfg.local, trusted_local) {
            (Some(l), true) => Some(Principal {
                kind: PrincipalKind::Local,
                project: l.project.clone(),
                scopes: l.scopes.clone(),
            }),
            _ => None,
        };
        Connection {
            id,
            trusted_local,
            principal,
            rotations: None,
            wake,
        }
    }

    /// Close a connection: its streams stay resumable, without credit.
    pub fn disconnect(&self, conn: &Connection) {
        let mut st = self.lock();
        st.wakers.remove(&conn.id);
        for s in st.streams.values_mut() {
            if s.attached == Some(conn.id) {
                s.detach();
            }
        }
    }

    /// Put a host session into `project`, read-only to the API (D-18).
    /// Returns false when the index is full of open sessions.
    pub fn adopt(&self, project: &ProjectId, session: SessionId, created_at: WallTime) -> bool {
        let mut st = self.lock();
        let public = session.to_string();
        if st.sessions.by_public.contains_key(&public) {
            return true;
        }
        if !st.sessions.make_room(self.cfg.max_sessions) {
            return false;
        }
        st.sessions.insert(SessionEntry {
            id: session,
            public,
            project: project.clone(),
            origin: SessionOrigin::Host,
            state: SessionState::Active,
            created_at_ms: ms(created_at),
            mode: None,
        });
        true
    }

    /// Issue a key for `project` on the host's authority (operator
    /// provisioning: a project's first key cannot come from the API, since
    /// a principal acts only in its own project). Returns the key once.
    pub fn provision_credential(
        &self,
        project: &ProjectId,
        scopes: &[Scope],
        expires_at_ms: Option<u64>,
    ) -> Result<crate::auth::IssuedCredential, ApiError> {
        let issuer = Principal {
            kind: PrincipalKind::Local,
            project: project.clone(),
            scopes: Scope::all(),
        };
        let now = self.now();
        self.lock()
            .credentials
            .create(&issuer, scopes, expires_at_ms, now)
    }

    /// Feed one engine event to the index and the streams.
    pub fn ingest(&self, env: &EventEnvelope) {
        let Some(sid) = env.session_id else {
            return;
        };
        let mut wake = Vec::new();
        {
            let mut st = self.lock();
            if let EventPayload::SessionStateChanged { to, .. } = &env.payload {
                if let Some(e) = st.sessions.by_id_mut(sid) {
                    e.state = *to;
                }
            }
            let mut dups = 0;
            for s in st.streams.values_mut() {
                if s.session_id == sid && !s.ended() {
                    let before = s.duplicates();
                    s.push_event(env);
                    dups += s.duplicates() - before;
                    wake.extend(s.attached);
                }
            }
            st.stats.duplicate_events += dups;
            for c in &wake {
                if let Some(w) = st.wakers.get(c) {
                    w.notify_one();
                }
            }
        }
    }

    /// The engine subscription lagged: every open stream gets a gap.
    pub fn lagged(&self, missed: u64) {
        self.push_all(StreamItem::Gap {
            reason: GapReason::EngineLagged,
            missed,
        });
    }

    /// The engine is going away: every open stream ends.
    pub fn shutdown(&self) {
        self.push_all(StreamItem::End {
            reason: EndReason::Shutdown,
        });
        self.lock().shut_down = true;
    }

    fn push_all(&self, item: StreamItem) {
        let mut st = self.lock();
        let is_gap = matches!(item, StreamItem::Gap { .. });
        let mut wake = Vec::new();
        let mut gaps = 0;
        for s in st.streams.values_mut() {
            if !s.ended() && s.push(item.clone()) {
                gaps += u64::from(is_gap);
                wake.extend(s.attached);
            }
        }
        st.stats.gaps += gaps;
        for c in wake {
            if let Some(w) = st.wakers.get(&c) {
                w.notify_one();
            }
        }
    }

    /// Feed engine events until the subscription closes, then end every
    /// stream. The host runs this on its own task.
    pub async fn pump(&self, mut events: EventSubscription) {
        loop {
            match events.recv().await {
                Ok(env) => self.ingest(&env),
                Err(SubscriptionError::Lagged { missed }) => self.lagged(missed),
                Err(_) => break,
            }
        }
        self.shutdown();
    }

    /// Frames ready for `conn`, within each stream's credit.
    pub fn drain(&self, conn: &mut Connection) -> Vec<Outbound> {
        let now = self.now();
        let mut st = self.lock();
        // Revocation, rotation and expiry stop delivery at once.
        if let Some(Principal {
            kind: PrincipalKind::Credential(id),
            ..
        }) = &conn.principal
        {
            if !st.credentials.still_valid(id, now)
                || st.credentials.rotations(id) != conn.rotations
            {
                conn.principal = None;
                conn.rotations = None;
                for s in st.streams.values_mut() {
                    if s.attached == Some(conn.id) {
                        s.detach();
                    }
                }
                return Vec::new();
            }
        }
        let order: Vec<String> = st.stream_order.iter().cloned().collect();
        let mut out = Vec::new();
        for id in order {
            let State {
                streams,
                usage,
                opened_by,
                ..
            } = &mut *st;
            let Some(s) = streams.get_mut(&id) else {
                continue;
            };
            if s.attached != Some(conn.id) {
                continue;
            }
            let (frames, fresh) = s.deliver();
            if let Some(r) = fresh {
                let quantity = frames.iter().filter(|f| f.seq >= r.from).count() as u64;
                usage.record(
                    UsageDraft {
                        project: s.project.clone(),
                        dimension: Dimension::StreamItemsDelivered,
                        quantity,
                        operation: None,
                        request_id: None,
                        correlation_id: format!("stream:{id}"),
                        principal: opened_by.get(&id).cloned().unwrap_or_default(),
                        dedupe_key: format!("deliver:{id}:{}-{}", r.from, r.to),
                    },
                    ms(now),
                );
            }
            out.extend(frames.into_iter().map(Outbound::Stream));
        }
        st.stats.frames_delivered += out.len() as u64;
        out
    }

    fn correlation(&self) -> String {
        format!("gw_{}", self.next_corr.fetch_add(1, Ordering::Relaxed))
    }

    /// Handle one request frame.
    pub async fn handle(&self, engine: &Engine, conn: &mut Connection, raw: &str) -> Outbound {
        let correlation_id = self.correlation();
        let mut request_id = None;
        let mut audit_op = None;
        let mut audit_project = None;
        let outcome = self
            .process(
                engine,
                conn,
                raw,
                &correlation_id,
                &mut request_id,
                &mut audit_op,
                &mut audit_project,
            )
            .await;
        let now = ms(self.now());
        let principal = conn
            .principal
            .as_ref()
            .map_or_else(|| "anonymous".to_owned(), Principal::label);
        let mut st = self.lock();
        st.stats.requests += 1;
        let frame = match outcome {
            Ok((result, replayed)) => {
                st.stats.replayed += u64::from(replayed);
                st.audit.record(AuditRecord {
                    at_ms: now,
                    correlation_id: correlation_id.clone(),
                    request_id: request_id.clone(),
                    op: audit_op,
                    project: audit_project,
                    principal,
                    outcome: "ok".into(),
                    replayed,
                });
                ResponseFrame {
                    v: API_VERSION,
                    id: request_id,
                    ok: true,
                    result: Some(result),
                    error: None,
                    correlation_id,
                    replayed,
                }
            }
            Err(e) => {
                st.stats.refused += 1;
                st.audit.record(AuditRecord {
                    at_ms: now,
                    correlation_id: correlation_id.clone(),
                    request_id: request_id.clone(),
                    op: audit_op,
                    project: audit_project,
                    principal,
                    outcome: e.code.clone().into_owned(),
                    replayed: false,
                });
                ResponseFrame {
                    v: API_VERSION,
                    id: request_id,
                    ok: false,
                    result: None,
                    error: Some(e),
                    correlation_id,
                    replayed: false,
                }
            }
        };
        Outbound::Response(frame)
    }

    /// Validate and authorise a frame. Fills the audit fields as it learns
    /// them.
    fn prepare(
        &self,
        conn: &mut Connection,
        raw: &str,
        request_id: &mut Option<String>,
        audit_op: &mut Option<&'static str>,
        audit_project: &mut Option<ProjectId>,
    ) -> Result<Prepared, ApiError> {
        if raw.len() > self.cfg.max_frame_bytes {
            return Err(ApiError::new(
                ApiErrorCategory::PayloadTooLarge,
                "request.too_large",
                "the request frame is larger than this gateway accepts",
            )
            .detail("max_bytes", self.cfg.max_frame_bytes));
        }
        let value: Value = serde_json::from_str(raw).map_err(|e| {
            ApiError::new(
                ApiErrorCategory::InvalidRequest,
                "request.malformed",
                sanitize_parse_message(&e.to_string()),
            )
        })?;
        *request_id = value
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| valid_token(s, MAX_ID))
            .map(str::to_owned);
        if let Some(v) = value.get("v").and_then(Value::as_u64) {
            if !SUPPORTED_VERSIONS.iter().any(|s| u64::from(*s) == v) {
                return Err(ApiError::new(
                    ApiErrorCategory::UnsupportedVersion,
                    "version.unsupported",
                    "this gateway does not speak that API version",
                )
                .detail("supported", SUPPORTED_VERSIONS.to_vec()));
            }
        }
        let frame: RequestFrame = serde_json::from_value(value).map_err(|e| {
            ApiError::new(
                ApiErrorCategory::InvalidRequest,
                "request.malformed",
                sanitize_parse_message(&e.to_string()),
            )
        })?;
        if request_id.is_none() {
            return Err(ApiError::invalid(
                "request.id_invalid",
                "the request id must be 1 to 64 of A-Z a-z 0-9 . _ : -",
            ));
        }
        let op = Operation::parse(&frame.op)
            .ok_or_else(|| ApiError::invalid("op.unknown", "no such operation in this version"))?;
        *audit_op = Some(op.name());
        if frame.deadline_ms == Some(0) {
            return Err(ApiError::invalid(
                "deadline.invalid",
                "a deadline must be at least 1 ms",
            ));
        }
        let now = self.now();
        // A key principal is re-checked on every request.
        if let Some(Principal {
            kind: PrincipalKind::Credential(id),
            ..
        }) = &conn.principal
        {
            let st = self.lock();
            if !st.credentials.still_valid(id, now)
                || st.credentials.rotations(id) != conn.rotations
            {
                drop(st);
                conn.principal = None;
                conn.rotations = None;
                return Err(ApiError::new(
                    ApiErrorCategory::Unauthenticated,
                    "credential.invalid",
                    "the API key is not valid",
                ));
            }
        }
        let principal = conn.principal.clone();
        if !op.anonymous() && principal.is_none() {
            return Err(ApiError::new(
                ApiErrorCategory::Unauthenticated,
                "auth.required",
                "authenticate with an API key first",
            ));
        }
        let project = if op.project_scoped() {
            let raw_project = frame.project.as_deref().ok_or_else(|| {
                ApiError::invalid("project.required", "this operation needs a project")
            })?;
            let project = ProjectId::new(raw_project)?;
            let p = principal.as_ref().map(|p| &p.project);
            if p != Some(&project) {
                return Err(ApiError::new(
                    ApiErrorCategory::Forbidden,
                    "project.forbidden",
                    "this principal does not act in that project",
                ));
            }
            *audit_project = Some(project.clone());
            Some(project)
        } else {
            if frame.project.is_some() {
                return Err(ApiError::invalid(
                    "project.unexpected",
                    "this operation does not take a project",
                ));
            }
            None
        };
        if let (Some(scope), Some(p)) = (op.scope(), &principal) {
            if !p.scopes.contains(&scope) {
                return Err(missing_scope(scope));
            }
        }
        match (op.idempotency(), &frame.idempotency_key) {
            (Idempotency::Key, None) => {
                return Err(ApiError::invalid(
                    "idempotency.key_required",
                    "this operation needs an idempotency key",
                ));
            }
            (Idempotency::Key, Some(k)) if !valid_token(k, MAX_KEY) => {
                return Err(ApiError::invalid(
                    "idempotency.key_invalid",
                    "an idempotency key is 1 to 128 of A-Z a-z 0-9 . _ : -",
                ));
            }
            (Idempotency::Natural | Idempotency::Unsafe, Some(_)) => {
                return Err(ApiError::invalid(
                    "idempotency.not_supported",
                    "this operation does not take an idempotency key",
                ));
            }
            _ => {}
        }
        Ok(Prepared {
            op,
            frame,
            project,
            principal,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn process(
        &self,
        engine: &Engine,
        conn: &mut Connection,
        raw: &str,
        correlation_id: &str,
        request_id: &mut Option<String>,
        audit_op: &mut Option<&'static str>,
        audit_project: &mut Option<ProjectId>,
    ) -> Result<(Value, bool), ApiError> {
        let p = self.prepare(conn, raw, request_id, audit_op, audit_project)?;
        let now = self.now();
        // Keyed requests: replay, refuse or reserve.
        let keyed = match (&p.project, &p.frame.idempotency_key) {
            (Some(project), Some(key)) if p.op.idempotency() == Idempotency::Key => {
                let fingerprint = p.frame.body.to_string();
                let replay = self.lock().idempotency.begin(
                    self.cfg.idempotency_capacity,
                    project,
                    key,
                    p.op.name(),
                    &fingerprint,
                )?;
                if let Some(result) = replay {
                    return Ok((result, true));
                }
                Some((project.clone(), key.clone()))
            }
            _ => None,
        };
        if let Some(project) = &p.project {
            let st = self.lock();
            let checked = st
                .quotas
                .check(project, Dimension::Requests, 1, ms(now))
                .and_then(|()| match p.op {
                    Operation::SessionsCreate => {
                        st.quotas
                            .check(project, Dimension::SessionsCreated, 1, ms(now))
                    }
                    _ => Ok(()),
                });
            if let Err(e) = checked {
                drop(st);
                if let Some((project, key)) = &keyed {
                    self.lock().idempotency.abandon(project, key);
                }
                return Err(e);
            }
        }
        let result = self.execute(engine, conn, &p, correlation_id).await;
        let mut st = self.lock();
        match result {
            Ok(value) => {
                // `auth.authenticate` is attributed to the key's project.
                let project = p
                    .project
                    .clone()
                    .or_else(|| conn.principal.as_ref().map(|pr| pr.project.clone()));
                if let Some((kp, key)) = &keyed {
                    st.idempotency.complete(kp, key, &value);
                }
                if let Some(project) = project {
                    if p.project.is_none() {
                        *audit_project = Some(project.clone());
                    }
                    let dedupe_key = match &keyed {
                        Some((kp, key)) => format!("idem:{kp}:{}:{key}", p.op.name()),
                        None => format!("req:{correlation_id}"),
                    };
                    st.usage.record(
                        UsageDraft {
                            project: project.clone(),
                            dimension: Dimension::Requests,
                            quantity: 1,
                            operation: Some(p.op.name()),
                            request_id: request_id.clone(),
                            correlation_id: correlation_id.to_owned(),
                            principal: conn
                                .principal
                                .as_ref()
                                .map_or_else(String::new, Principal::label),
                            dedupe_key,
                        },
                        ms(now),
                    );
                    st.quotas.consume(&project, Dimension::Requests, 1, ms(now));
                }
                Ok((value, false))
            }
            Err(e) => {
                if let Some((kp, key)) = &keyed {
                    st.idempotency.abandon(kp, key);
                }
                Err(e)
            }
        }
    }

    async fn execute(
        &self,
        engine: &Engine,
        conn: &mut Connection,
        p: &Prepared,
        correlation_id: &str,
    ) -> Result<Value, ApiError> {
        let now = self.now();
        let body_v = p.frame.body.clone();
        // `prepare` guarantees both for every operation but the anonymous
        // two, which do not use them.
        let project = p.project.clone();
        let principal = p.principal.clone();
        let need = |o: Option<ProjectId>| {
            o.ok_or_else(|| {
                ApiError::new(
                    ApiErrorCategory::Internal,
                    "gateway.no_project",
                    "internal error",
                )
            })
        };
        match p.op {
            Operation::SystemInfo => {
                let st = self.lock();
                to_value(json!({
                    "api_version": API_VERSION,
                    "revision": API_REVISION,
                    "supported_versions": SUPPORTED_VERSIONS,
                    "event_schema_version": EVENT_SCHEMA_VERSION,
                    "catalog": catalog(),
                    "limits": {
                        "max_frame_bytes": self.cfg.max_frame_bytes,
                        "max_list": self.cfg.max_list,
                        "stream_capacity": self.cfg.stream_capacity,
                        "max_request_id": MAX_ID,
                        "max_idempotency_key": MAX_KEY,
                    },
                    "auth": {
                        "local": conn.trusted_local && self.cfg.local.is_some(),
                        "api_keys": st.credentials.available(),
                    },
                    "quotas_configured": st.quotas.configured(),
                }))
            }
            Operation::SystemHealth => {
                let project = need(project)?;
                let health = match p.frame.deadline_ms {
                    Some(d) => tokio::time::timeout(Duration::from_millis(d), engine.health())
                        .await
                        .map_err(|_| {
                            ApiError::new(
                                ApiErrorCategory::DeadlineExceeded,
                                "deadline.exceeded",
                                "the deadline passed before the engine answered",
                            )
                        })?,
                    None => engine.health().await,
                }
                .map_err(|e| ApiError::from_engine(&e))?;
                let st = self.lock();
                let mut v = health_view(&health);
                let sessions = st
                    .sessions
                    .by_public
                    .values()
                    .filter(|e| e.project == project && e.open())
                    .count();
                let streams = st
                    .streams
                    .values()
                    .filter(|s| s.project == project && !s.ended())
                    .count();
                v["project"] = json!({ "open_sessions": sessions, "open_streams": streams });
                v["gateway"] = to_value(&st.stats)?;
                v["gateway"]["shut_down"] = json!(st.shut_down);
                Ok(v)
            }
            Operation::AuthAuthenticate => {
                let b: AuthenticateBody = body(body_v)?;
                let mut st = self.lock();
                let principal = st.credentials.authenticate(&b.key, now)?;
                if let PrincipalKind::Credential(id) = &principal.kind {
                    st.quotas
                        .check(&principal.project, Dimension::Requests, 1, ms(now))?;
                    conn.rotations = st.credentials.rotations(id);
                }
                let v = json!({
                    "principal": principal.label(),
                    "project": principal.project,
                    "scopes": principal.scopes,
                });
                conn.principal = Some(principal);
                Ok(v)
            }
            Operation::SessionsCreate => {
                let project = need(project)?;
                let b: CreateSessionBody = body(body_v)?;
                let mode = match &b.mode {
                    Some(m) => Some(ModeId::new(m.clone()).map_err(|_| {
                        ApiError::invalid(
                            "session.mode_invalid",
                            "a mode is a lowercase dot-namespaced name",
                        )
                    })?),
                    None => None,
                };
                if !self.lock().sessions.make_room(self.cfg.max_sessions) {
                    return Err(ApiError::conflict(
                        "session.limit",
                        "the gateway holds the most open sessions it keeps",
                    )
                    .retryable(true));
                }
                let config = SessionConfig {
                    mode,
                    ..SessionConfig::default()
                };
                let info = engine
                    .create_session(config)
                    .await
                    .map_err(|e| ApiError::from_engine(&e))?;
                let entry = SessionEntry {
                    id: info.id,
                    public: info.id.to_string(),
                    project: project.clone(),
                    origin: SessionOrigin::Api,
                    state: info.state,
                    created_at_ms: ms(info.created_at),
                    mode: b.mode.clone(),
                };
                let view = entry.view();
                let mut st = self.lock();
                // A full index evicts an ended session; the engine session
                // exists either way and is always indexed.
                st.sessions.make_room(self.cfg.max_sessions);
                st.sessions.insert(entry);
                *st.sessions.created.entry(project.clone()).or_insert(0) += 1;
                st.usage.record(
                    UsageDraft {
                        project: project.clone(),
                        dimension: Dimension::SessionsCreated,
                        quantity: 1,
                        operation: Some(p.op.name()),
                        request_id: Some(p.frame.id.clone()),
                        correlation_id: correlation_id.to_owned(),
                        principal: principal
                            .as_ref()
                            .map_or_else(String::new, Principal::label),
                        dedupe_key: format!("session:{}", view.session),
                    },
                    ms(now),
                );
                st.quotas
                    .consume(&project, Dimension::SessionsCreated, 1, ms(now));
                to_value(view)
            }
            Operation::SessionsGet => {
                let project = need(project)?;
                let b: SessionBody = body(body_v)?;
                let st = self.lock();
                to_value(st.sessions.get(&project, &b.session)?.view())
            }
            Operation::SessionsList => {
                let project = need(project)?;
                let b: ListBody = body(body_v)?;
                let limit = self.limit(b.limit)?;
                let st = self.lock();
                let sessions: Vec<SessionView> = st
                    .sessions
                    .order
                    .iter()
                    .rev()
                    .filter_map(|k| st.sessions.by_public.get(k))
                    .filter(|e| e.project == project)
                    .take(limit)
                    .map(SessionEntry::view)
                    .collect();
                to_value(json!({ "sessions": sessions }))
            }
            Operation::SessionsClose => {
                let project = need(project)?;
                let b: SessionBody = body(body_v)?;
                let (id, origin, open) = {
                    let st = self.lock();
                    let e = st.sessions.get(&project, &b.session)?;
                    (e.id, e.origin, e.open())
                };
                if origin == SessionOrigin::Host {
                    return Err(ApiError::conflict(
                        "session.not_owned",
                        "this session belongs to its host; the API can only read it",
                    ));
                }
                if open {
                    let info = engine
                        .close_session(id)
                        .await
                        .map_err(|e| ApiError::from_engine(&e))?;
                    if let Some(e) = self.lock().sessions.by_id_mut(id) {
                        e.state = info.state;
                    }
                }
                let st = self.lock();
                to_value(st.sessions.get(&project, &b.session)?.view())
            }
            Operation::StreamsOpen => {
                let project = need(project)?;
                let b: OpenStreamBody = body(body_v)?;
                if b.include_content
                    && !principal
                        .as_ref()
                        .is_some_and(|p| p.scopes.contains(&Scope::ContentRead))
                {
                    return Err(missing_scope(Scope::ContentRead));
                }
                let mut st = self.lock();
                let (sid, open) = {
                    let e = st.sessions.get(&project, &b.session)?;
                    (e.id, e.open())
                };
                if !open {
                    return Err(ApiError::conflict(
                        "session.closed",
                        "the session has ended; there is nothing to follow",
                    ));
                }
                self.make_stream_room(&mut st)?;
                let id = format!("stm_{}", uuid::Uuid::new_v4().simple());
                let mut s = StreamState::new(
                    id.clone(),
                    project,
                    b.session.clone(),
                    sid,
                    b.include_content,
                    self.cfg.stream_capacity,
                    b.credit.unwrap_or(0),
                );
                s.attach_new(conn.id);
                let view = s.view();
                st.streams.insert(id.clone(), s);
                st.stream_order.push_back(id.clone());
                st.opened_by.insert(
                    id,
                    principal
                        .as_ref()
                        .map_or_else(String::new, Principal::label),
                );
                to_value(view)
            }
            Operation::StreamsResume => {
                let project = need(project)?;
                let b: ResumeStreamBody = body(body_v)?;
                let mut st = self.lock();
                let s = Self::own_stream(&mut st, &project, &b.stream)?;
                let info = s.resume(conn.id, b.after, b.credit.unwrap_or(0))?;
                conn.wake.notify_one();
                to_value(info)
            }
            Operation::StreamsCredit => {
                let project = need(project)?;
                let b: CreditBody = body(body_v)?;
                if b.credit == 0 {
                    return Err(ApiError::invalid(
                        "stream.credit_invalid",
                        "credit must be at least 1",
                    ));
                }
                let mut st = self.lock();
                let s = Self::own_stream(&mut st, &project, &b.stream)?;
                if s.attached != Some(conn.id) {
                    return Err(ApiError::conflict(
                        "stream.not_attached",
                        "resume the stream on this connection first",
                    ));
                }
                let credit = s.add_credit(b.credit);
                conn.wake.notify_one();
                to_value(json!({ "stream": b.stream, "credit": credit }))
            }
            Operation::StreamsCancel => {
                let project = need(project)?;
                let b: StreamBody = body(body_v)?;
                let mut st = self.lock();
                let s = Self::own_stream(&mut st, &project, &b.stream)?;
                if !s.ended() {
                    s.push(StreamItem::End {
                        reason: EndReason::Cancelled,
                    });
                }
                let view = s.view();
                let attached = s.attached;
                if let Some(w) = attached.and_then(|c| st.wakers.get(&c)) {
                    w.notify_one();
                }
                to_value(view)
            }
            Operation::UsageSummary => {
                let project = need(project)?;
                let b: RecentBody = body(body_v)?;
                let limit = self.limit(b.limit)?;
                let st = self.lock();
                to_value(json!({
                    "project": project,
                    "totals": st.usage.totals(&project),
                    "duplicates_refused": st.usage.duplicates(&project),
                    "recent": st.usage.recent(&project, limit),
                    "pricing": Value::Null,
                }))
            }
            Operation::UsageReconcile => {
                let project = need(project)?;
                let st = self.lock();
                let delivered: u64 = st
                    .streams
                    .values()
                    .filter(|s| s.project == project)
                    .map(StreamState::first_deliveries)
                    .sum::<u64>()
                    + st.evicted_deliveries.get(&project).copied().unwrap_or(0);
                let line = |dimension, observed, observed_from| {
                    let ledger = st.usage.total(&project, dimension);
                    ReconcileLine {
                        dimension,
                        ledger,
                        observed,
                        observed_from,
                        matches: ledger == observed,
                    }
                };
                let lines = vec![
                    line(
                        Dimension::Requests,
                        st.audit.counts(&project).ok,
                        "audit trail (successful, not replayed)",
                    ),
                    line(
                        Dimension::SessionsCreated,
                        st.sessions.created.get(&project).copied().unwrap_or(0),
                        "session index",
                    ),
                    line(
                        Dimension::StreamItemsDelivered,
                        delivered,
                        "stream first deliveries",
                    ),
                ];
                let all = lines.iter().all(|l| l.matches);
                to_value(json!({
                    "project": project,
                    "lines": lines,
                    "matches": all,
                    "duplicates_refused": st.usage.duplicates(&project),
                }))
            }
            Operation::QuotaStatus => {
                let project = need(project)?;
                let st = self.lock();
                to_value(json!({
                    "configured": st.quotas.configured(),
                    "limits": st.quotas.status(&project, ms(now)),
                }))
            }
            Operation::AuditList => {
                let project = need(project)?;
                let b: RecentBody = body(body_v)?;
                let limit = self.limit(b.limit)?;
                let st = self.lock();
                to_value(json!({
                    "records": st.audit.recent(&project, limit),
                    "counts": st.audit.counts(&project),
                }))
            }
            Operation::CredentialsCreate => {
                let b: CreateCredentialBody = body(body_v)?;
                let issuer = principal.ok_or_else(|| {
                    ApiError::new(
                        ApiErrorCategory::Internal,
                        "gateway.no_principal",
                        "internal error",
                    )
                })?;
                let issued =
                    self.lock()
                        .credentials
                        .create(&issuer, &b.scopes, b.expires_at_ms, now)?;
                to_value(json!({ "credential": issued.credential, "key": issued.key }))
            }
            Operation::CredentialsList => {
                let project = need(project)?;
                let st = self.lock();
                to_value(json!({ "credentials": st.credentials.list(&project, now)? }))
            }
            Operation::CredentialsRotate => {
                let project = need(project)?;
                let b: CredentialBody = body(body_v)?;
                let issued = self
                    .lock()
                    .credentials
                    .rotate(&project, &b.credential, now)?;
                to_value(json!({ "credential": issued.credential, "key": issued.key }))
            }
            Operation::CredentialsRevoke => {
                let project = need(project)?;
                let b: CredentialBody = body(body_v)?;
                let view = self
                    .lock()
                    .credentials
                    .revoke(&project, &b.credential, now)?;
                to_value(json!({ "credential": view }))
            }
        }
    }

    fn limit(&self, asked: Option<u32>) -> Result<usize, ApiError> {
        match asked {
            None => Ok(self.cfg.max_list as usize),
            Some(0) => Err(ApiError::invalid(
                "list.limit_invalid",
                "a limit must be at least 1",
            )),
            Some(n) if n > self.cfg.max_list => Err(ApiError::invalid(
                "list.limit_invalid",
                "the limit is larger than this gateway allows",
            )
            .detail("max", self.cfg.max_list)),
            Some(n) => Ok(n as usize),
        }
    }

    fn own_stream<'a>(
        st: &'a mut State,
        project: &ProjectId,
        id: &str,
    ) -> Result<&'a mut StreamState, ApiError> {
        match st.streams.get_mut(id) {
            Some(s) if &s.project == project => Ok(s),
            _ => Err(ApiError::not_found("stream.not_found")),
        }
    }

    /// Evict the oldest ended, detached stream when full.
    fn make_stream_room(&self, st: &mut State) -> Result<(), ApiError> {
        if st.streams.len() < self.cfg.max_streams {
            return Ok(());
        }
        let victim = st.stream_order.iter().position(|id| {
            st.streams
                .get(id)
                .is_some_and(|s| s.ended() && s.attached.is_none())
        });
        let Some(id) = victim.and_then(|i| st.stream_order.remove(i)) else {
            return Err(ApiError::conflict(
                "stream.limit",
                "the gateway holds the most streams it keeps",
            )
            .retryable(true));
        };
        if let Some(s) = st.streams.remove(&id) {
            *st.evicted_deliveries.entry(s.project.clone()).or_insert(0) += s.first_deliveries();
        }
        st.opened_by.remove(&id);
        st.stats.streams_evicted += 1;
        Ok(())
    }
}
