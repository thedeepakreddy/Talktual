//! The gateway through a real engine (Phase 14, ADR-0040).
//!
//! The key digest here is a **test-only** byte reversal, not a hash: no
//! hashing library is approved (A-5). Quota values are test values; none
//! ships with the crate (A-6).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ce_api::auth::{CredentialBackend, LocalPrincipal, ProjectId, SecretDigest, SecretSource};
use ce_api::contract::Scope;
use ce_api::gateway::{Connection, Gateway, GatewayConfig, Outbound};
use ce_api::metering::{Dimension, QuotaConfig, QuotaLimit, QuotaWindow};
use ce_core::event::{EVENT_SCHEMA_VERSION, EventEnvelope, EventPayload, EventSource};
use ce_core::ids::{EventId, SessionId};
use ce_core::privacy::DataClass;
use ce_core::session::SessionState;
use ce_core::time::{MonotonicTime, WallTime};
use ce_testkit::ManualClock;
use ce_testkit::fixtures::test_config;
use communication_engine::Engine;
use serde_json::{Value, json};

#[derive(Debug)]
struct ReverseDigest;

impl SecretDigest for ReverseDigest {
    fn algorithm(&self) -> &'static str {
        "test-only-reverse"
    }
    fn digest(&self, secret: &str) -> Vec<u8> {
        secret.bytes().rev().collect()
    }
}

#[derive(Debug, Default)]
struct CountingSecrets(AtomicU64);

impl SecretSource for CountingSecrets {
    fn generate(&self) -> String {
        format!("secret{:04}", self.0.fetch_add(1, Ordering::Relaxed))
    }
}

const T0: u64 = 1_800_000_000_000_000_000;

fn config(keys: bool, quotas: QuotaConfig) -> GatewayConfig {
    GatewayConfig {
        local: Some(LocalPrincipal {
            project: ProjectId::new("local").unwrap(),
            scopes: Scope::all(),
        }),
        credentials: keys.then(|| CredentialBackend {
            digest: Arc::new(ReverseDigest),
            secrets: Arc::new(CountingSecrets::default()),
        }),
        max_frame_bytes: 4_096,
        max_list: 50,
        stream_capacity: 4,
        max_streams: 8,
        max_sessions: 16,
        max_credentials_per_project: 3,
        idempotency_capacity: 64,
        usage_recent: 100,
        usage_dedupe: 1_000,
        audit_recent: 100,
        quotas,
    }
}

struct Rig {
    engine: Engine,
    gw: Gateway,
    clock: Arc<ManualClock>,
}

async fn rig_with(keys: bool, quotas: QuotaConfig) -> Rig {
    let engine = Engine::builder().config(test_config()).build().unwrap();
    engine.start().await.unwrap();
    let clock = Arc::new(ManualClock::new(T0));
    let gw = Gateway::new(config(keys, quotas), clock.clone()).unwrap();
    Rig { engine, gw, clock }
}

async fn rig() -> Rig {
    rig_with(true, QuotaConfig::default()).await
}

impl Rig {
    async fn raw(&self, c: &mut Connection, raw: &str) -> Value {
        match self.gw.handle(&self.engine, c, raw).await {
            Outbound::Response(r) => serde_json::to_value(r).unwrap(),
            Outbound::Stream(_) => panic!("a request is answered by a response"),
        }
    }

    async fn call(
        &self,
        c: &mut Connection,
        op: &str,
        project: Option<&str>,
        body: Value,
    ) -> Value {
        let mut req = json!({ "v": 1, "id": "r1", "op": op, "body": body });
        if let Some(p) = project {
            req["project"] = json!(p);
        }
        self.raw(c, &req.to_string()).await
    }

    async fn keyed(
        &self,
        c: &mut Connection,
        op: &str,
        project: &str,
        key: &str,
        body: Value,
    ) -> Value {
        let req = json!({ "v": 1, "id": "r2", "op": op, "project": project,
                          "idempotency_key": key, "body": body });
        self.raw(c, &req.to_string()).await
    }

    fn stream_frames(&self, c: &mut Connection) -> Vec<Value> {
        self.gw
            .drain(c)
            .into_iter()
            .map(|o| serde_json::to_value(o).unwrap())
            .collect()
    }
}

fn ok(v: &Value) -> &Value {
    assert_eq!(v["ok"], true, "expected success: {v}");
    &v["result"]
}

fn err(v: &Value) -> (String, String) {
    assert_eq!(v["ok"], false, "expected an error: {v}");
    (
        v["error"]["category"].as_str().unwrap().to_owned(),
        v["error"]["code"].as_str().unwrap().to_owned(),
    )
}

fn envelope(
    n: u128,
    session: SessionId,
    privacy: DataClass,
    payload: EventPayload,
) -> EventEnvelope {
    EventEnvelope {
        schema_version: EVENT_SCHEMA_VERSION,
        id: EventId::from_uuid(uuid::Uuid::from_u128(n)),
        sequence: n as u64,
        emitted_at: WallTime::from_unix_nanos(T0),
        monotonic: MonotonicTime::from_nanos(n as u64),
        source: EventSource::Runtime,
        session_id: Some(session),
        correlation_id: None,
        causation_id: None,
        privacy,
        payload,
    }
}

fn state(from: SessionState, to: SessionState) -> EventPayload {
    EventPayload::SessionStateChanged { from, to }
}

/// Create a session through the API and return its public id and engine id.
async fn session(r: &Rig, c: &mut Connection, key: &str) -> (String, SessionId) {
    let v = r.keyed(c, "sessions.create", "local", key, json!({})).await;
    let public = ok(&v)["session"].as_str().unwrap().to_owned();
    let hex = public.strip_prefix("ses_").unwrap();
    let id = SessionId::from_uuid(uuid::Uuid::parse_str(hex).unwrap());
    (public, id)
}

// CE-P14-R001, R002
#[tokio::test]
async fn the_contract_is_versioned_and_strict() {
    let r = rig().await;
    let mut anon = r.gw.connect(false);
    let info = r.call(&mut anon, "system.info", None, json!({})).await;
    let info = ok(&info);
    assert_eq!(info["api_version"], 1);
    assert_eq!(info["supported_versions"], json!([1]));
    assert_eq!(info["catalog"].as_array().unwrap().len(), 19);
    assert_eq!(info["auth"]["local"], false);
    assert_eq!(info["auth"]["api_keys"], true);

    let v = r
        .raw(&mut anon, r#"{"v":2,"id":"a","op":"system.info"}"#)
        .await;
    assert_eq!(err(&v).0, "unsupported_version");
    assert_eq!(v["error"]["details"]["supported"], json!([1]));
    assert_eq!(v["id"], "a");

    let v = r.raw(&mut anon, r#"{"v":1,"id":"b","op":"no.such"}"#).await;
    assert_eq!(err(&v).1, "op.unknown");
    let v = r
        .raw(
            &mut anon,
            r#"{"v":1,"id":"c","op":"system.info","extra":1}"#,
        )
        .await;
    assert_eq!(err(&v).1, "request.malformed");
    let v = r
        .raw(&mut anon, r#"{"v":1,"id":"bad id","op":"system.info"}"#)
        .await;
    assert_eq!(err(&v).1, "request.id_invalid");
    assert_eq!(v["id"], Value::Null);
    let v = r
        .raw(
            &mut anon,
            r#"{"v":1,"id":"d","op":"system.info","deadline_ms":0}"#,
        )
        .await;
    assert_eq!(err(&v).1, "deadline.invalid");
    let big = format!(
        r#"{{"v":1,"id":"e","op":"system.info","body":{{"x":"{}"}}}}"#,
        "a".repeat(5_000)
    );
    let v = r.raw(&mut anon, &big).await;
    assert_eq!(err(&v).0, "payload_too_large");
    // A parse error never echoes the client's values.
    let v = r
        .raw(
            &mut anon,
            r#"{"v":1,"id":"f","op":"auth.authenticate","body":{"key":7,"x":"hunter2"}}"#,
        )
        .await;
    assert!(!v.to_string().contains("hunter2"), "{v}");
    // Every reply names a correlation id.
    assert!(v["correlation_id"].as_str().unwrap().starts_with("gw_"));
}

// CE-P14-R003, R008
#[tokio::test]
async fn the_local_principal_needs_a_trusted_transport_and_a_project() {
    let r = rig().await;
    let mut anon = r.gw.connect(false);
    let v = r
        .call(&mut anon, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(err(&v), ("unauthenticated".into(), "auth.required".into()));

    let mut local = r.gw.connect(true);
    let v = r.call(&mut local, "sessions.list", None, json!({})).await;
    assert_eq!(err(&v).1, "project.required");
    let v = r
        .call(&mut local, "sessions.list", Some("other"), json!({}))
        .await;
    assert_eq!(err(&v), ("forbidden".into(), "project.forbidden".into()));
    let v = r
        .call(&mut local, "system.info", Some("local"), json!({}))
        .await;
    assert_eq!(err(&v).1, "project.unexpected");
    let v = r
        .call(&mut local, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(ok(&v)["sessions"], json!([]));
}

// CE-P14-R002, R006
#[tokio::test]
async fn keyed_writes_replay_and_never_run_twice() {
    let r = rig().await;
    let mut c = r.gw.connect(true);
    let first = r
        .keyed(
            &mut c,
            "sessions.create",
            "local",
            "k-1",
            json!({"mode": "example.chat"}),
        )
        .await;
    let again = r
        .keyed(
            &mut c,
            "sessions.create",
            "local",
            "k-1",
            json!({"mode": "example.chat"}),
        )
        .await;
    assert_eq!(ok(&first), ok(&again));
    assert_eq!(first["replayed"], false);
    assert_eq!(again["replayed"], true);
    assert_eq!(ok(&first)["mode"], "example.chat");
    assert_eq!(ok(&first)["origin"], "api");

    let other = r
        .keyed(&mut c, "sessions.create", "local", "k-1", json!({}))
        .await;
    assert_eq!(
        err(&other),
        ("conflict".into(), "idempotency.key_reused".into())
    );
    let v = r
        .call(&mut c, "sessions.create", Some("local"), json!({}))
        .await;
    assert_eq!(err(&v).1, "idempotency.key_required");
    let v = r
        .keyed(&mut c, "sessions.list", "local", "k-2", json!({}))
        .await;
    assert_eq!(err(&v).1, "idempotency.not_supported");
    let v = r
        .keyed(&mut c, "sessions.create", "local", "k 3", json!({}))
        .await;
    assert_eq!(err(&v).1, "idempotency.key_invalid");
    let v = r
        .keyed(
            &mut c,
            "sessions.create",
            "local",
            "k-4",
            json!({"mode": "Not A Mode"}),
        )
        .await;
    assert_eq!(err(&v).1, "session.mode_invalid");

    let list = r
        .call(&mut c, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(ok(&list)["sessions"].as_array().unwrap().len(), 1);

    let id = ok(&first)["session"].as_str().unwrap().to_owned();
    let closed = r
        .keyed(
            &mut c,
            "sessions.close",
            "local",
            "c-1",
            json!({"session": id}),
        )
        .await;
    assert_eq!(ok(&closed)["state"], "closed");
    assert_eq!(ok(&closed)["closable"], false);
    let replay = r
        .keyed(
            &mut c,
            "sessions.close",
            "local",
            "c-1",
            json!({"session": id}),
        )
        .await;
    assert_eq!(replay["replayed"], true);
    // Closing a closed session with a new key is a no-op, not an error.
    let v = r
        .keyed(
            &mut c,
            "sessions.close",
            "local",
            "c-2",
            json!({"session": id}),
        )
        .await;
    assert_eq!(ok(&v)["state"], "closed");

    // Replays and refusals are not usage; the ledger reconciles.
    let usage = r
        .call(&mut c, "usage.summary", Some("local"), json!({}))
        .await;
    let totals = &ok(&usage)["totals"];
    assert_eq!(totals["sessions_created"], 1);
    // create, list, close, close(c-2): four requests did work.
    assert_eq!(totals["requests"], 4);
    assert_eq!(ok(&usage)["pricing"], Value::Null);
    let rec = r
        .call(&mut c, "usage.reconcile", Some("local"), json!({}))
        .await;
    assert_eq!(ok(&rec)["matches"], true, "{rec}");
}

// CE-P14-R002 (concurrency)
#[tokio::test]
async fn the_same_key_at_the_same_time_creates_one_session() {
    let r = rig().await;
    let mut a = r.gw.connect(true);
    let mut b = r.gw.connect(true);
    let (x, y) = tokio::join!(
        r.keyed(&mut a, "sessions.create", "local", "race", json!({})),
        r.keyed(&mut b, "sessions.create", "local", "race", json!({})),
    );
    let outcomes = [&x, &y];
    let created = outcomes
        .iter()
        .filter(|v| v["ok"] == true && v["replayed"] == false)
        .count();
    assert_eq!(created, 1, "{x} {y}");
    for v in outcomes {
        if v["ok"] == false {
            assert_eq!(err(v).1, "idempotency.in_progress");
            assert_eq!(v["error"]["retryable"], true);
        }
    }
    let list = r
        .call(&mut a, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(ok(&list)["sessions"].as_array().unwrap().len(), 1);
}

async fn key_for(r: &Rig, issuer: &mut Connection, scopes: Value) -> (String, String) {
    let v = r
        .call(
            issuer,
            "credentials.create",
            Some("local"),
            json!({ "scopes": scopes }),
        )
        .await;
    let res = ok(&v);
    (
        res["credential"]["id"].as_str().unwrap().to_owned(),
        res["key"].as_str().unwrap().to_owned(),
    )
}

// CE-P14-R004
#[tokio::test]
async fn keys_are_scoped_shown_once_rotated_revoked_and_expire() {
    let r = rig().await;
    let mut local = r.gw.connect(true);
    let (id, key) = key_for(&r, &mut local, json!(["sessions:read"])).await;
    assert!(key.starts_with(&format!("cek_{id}.")));

    let list = r
        .call(&mut local, "credentials.list", Some("local"), json!({}))
        .await;
    let listed = ok(&list).to_string();
    assert!(
        !listed.contains(&key) && !listed.contains("secret0"),
        "{listed}"
    );
    assert_eq!(
        ok(&list)["credentials"][0]["algorithm"],
        "test-only-reverse"
    );

    // Sign in on a fresh, untrusted connection.
    let mut k = r.gw.connect(false);
    let v = r
        .call(&mut k, "auth.authenticate", None, json!({ "key": key }))
        .await;
    assert_eq!(ok(&v)["principal"], format!("credential:{id}"));
    assert_eq!(
        ok(&r
            .call(&mut k, "sessions.list", Some("local"), json!({}))
            .await)["sessions"],
        json!([])
    );
    let v = r
        .keyed(&mut k, "sessions.create", "local", "x", json!({}))
        .await;
    assert_eq!(err(&v), ("forbidden".into(), "scope.missing".into()));
    assert_eq!(v["error"]["details"]["scope"], "sessions:write");

    // A key cannot mint a key with more than it holds.
    let (_, mkey) = key_for(&r, &mut local, json!(["credentials:manage"])).await;
    let mut m = r.gw.connect(false);
    ok(&r
        .call(&mut m, "auth.authenticate", None, json!({ "key": mkey }))
        .await);
    let v = r
        .call(
            &mut m,
            "credentials.create",
            Some("local"),
            json!({"scopes": ["sessions:read"]}),
        )
        .await;
    assert_eq!(err(&v).1, "credential.scope_escalation");

    // Wrong keys fail identically.
    let mut anon = r.gw.connect(false);
    for bad in ["cek_crd_1.wrong", "cek_crd_99.secret0000", "nonsense"] {
        let v = r
            .call(&mut anon, "auth.authenticate", None, json!({ "key": bad }))
            .await;
        assert_eq!(
            err(&v),
            ("unauthenticated".into(), "credential.invalid".into())
        );
    }

    // Rotation ends the old secret, and the connection that used it.
    let v = r
        .call(
            &mut local,
            "credentials.rotate",
            Some("local"),
            json!({"credential": id}),
        )
        .await;
    let new_key = ok(&v)["key"].as_str().unwrap().to_owned();
    assert_ne!(new_key, key);
    assert_eq!(ok(&v)["credential"]["rotations"], 1);
    let v = r
        .call(&mut k, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(err(&v).1, "credential.invalid");
    let v = r
        .call(&mut anon, "auth.authenticate", None, json!({ "key": key }))
        .await;
    assert_eq!(err(&v).1, "credential.invalid");
    ok(&r
        .call(&mut k, "auth.authenticate", None, json!({ "key": new_key }))
        .await);

    // Revocation applies to the very next request; revoking twice is fine.
    let v = r
        .keyed(
            &mut local,
            "credentials.revoke",
            "local",
            "rv",
            json!({"credential": id}),
        )
        .await;
    assert_eq!(ok(&v)["credential"]["state"], "revoked");
    let v = r
        .call(&mut k, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(err(&v).1, "credential.invalid");
    let v = r
        .call(
            &mut local,
            "credentials.rotate",
            Some("local"),
            json!({"credential": id}),
        )
        .await;
    assert_eq!(err(&v).1, "credential.revoked");

    // Expiry.
    let soon = T0 / 1_000_000 + 60_000;
    let v = r
        .call(
            &mut local,
            "credentials.create",
            Some("local"),
            json!({"scopes": ["sessions:read"], "expires_at_ms": soon}),
        )
        .await;
    let short = ok(&v)["key"].as_str().unwrap().to_owned();
    let mut e = r.gw.connect(false);
    ok(&r
        .call(&mut e, "auth.authenticate", None, json!({ "key": short }))
        .await);
    r.clock.advance(Duration::from_secs(61));
    let v = r
        .call(&mut e, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(err(&v).1, "credential.invalid");
    let v = r
        .call(
            &mut local,
            "credentials.create",
            Some("local"),
            json!({"scopes": ["sessions:read"], "expires_at_ms": 1}),
        )
        .await;
    assert_eq!(err(&v).1, "credential.expiry_past");

    // Audit records hold no keys or bodies.
    let audit = r
        .call(&mut local, "audit.list", Some("local"), json!({}))
        .await;
    let text = audit.to_string();
    assert!(!text.contains("secret0"), "{text}");
    assert!(ok(&audit)["counts"]["refused"].as_u64().unwrap() >= 1);
}

// CE-P14-R004 (no digest approved)
#[tokio::test]
async fn without_a_digest_keys_are_unavailable_and_local_still_works() {
    let r = rig_with(false, QuotaConfig::default()).await;
    let mut local = r.gw.connect(true);
    let v = r
        .call(
            &mut local,
            "credentials.create",
            Some("local"),
            json!({"scopes": ["system:read"]}),
        )
        .await;
    assert_eq!(
        err(&v),
        ("unavailable".into(), "credentials.unavailable".into())
    );
    let mut anon = r.gw.connect(false);
    let v = r
        .call(
            &mut anon,
            "auth.authenticate",
            None,
            json!({"key": "cek_crd_1.x"}),
        )
        .await;
    assert_eq!(err(&v).1, "credentials.unavailable");
    let info = r.call(&mut local, "system.info", None, json!({})).await;
    assert_eq!(ok(&info)["auth"]["api_keys"], false);
    assert_eq!(ok(&info)["auth"]["local"], true);
    let h = r
        .call(&mut local, "system.health", Some("local"), json!({}))
        .await;
    assert_eq!(ok(&h)["ready"], true);
}

// CE-P14-R003
#[tokio::test]
async fn other_projects_resources_do_not_exist() {
    let r = rig().await;
    let mut local = r.gw.connect(true);
    let (sid, _) = session(&r, &mut local, "s").await;
    let open = r
        .call(
            &mut local,
            "streams.open",
            Some("local"),
            json!({"session": sid, "include_content": false}),
        )
        .await;
    let stream = ok(&open)["stream"].as_str().unwrap().to_owned();
    let (cid, _) = key_for(&r, &mut local, json!(["sessions:read"])).await;

    // The host provisions a key for a second project on the same gateway.
    let other = ProjectId::new("other").unwrap();
    let issued =
        r.gw.provision_credential(&other, &Scope::ALL, None)
            .unwrap();
    let mut o = r.gw.connect(false);
    let v = r
        .call(
            &mut o,
            "auth.authenticate",
            None,
            json!({"key": issued.key}),
        )
        .await;
    assert_eq!(ok(&v)["project"], "other");

    // Its principal cannot act in "local" ...
    let v = r
        .call(&mut o, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(err(&v), ("forbidden".into(), "project.forbidden".into()));
    // ... and "local"'s resources answer exactly like ids that never existed.
    let unknown = r
        .call(
            &mut o,
            "sessions.get",
            Some("other"),
            json!({"session": "ses_00000000000000000000000000000000"}),
        )
        .await;
    let theirs = r
        .call(
            &mut o,
            "sessions.get",
            Some("other"),
            json!({"session": sid}),
        )
        .await;
    assert_eq!(unknown["error"], theirs["error"]);
    assert_eq!(
        err(&theirs),
        ("not_found".into(), "session.not_found".into())
    );
    assert_eq!(
        theirs["error"]["message"],
        "no such resource in this project"
    );
    let v = r
        .call(
            &mut o,
            "streams.resume",
            Some("other"),
            json!({"stream": stream, "after": 0}),
        )
        .await;
    assert_eq!(err(&v).1, "stream.not_found");
    let v = r
        .keyed(
            &mut o,
            "sessions.close",
            "other",
            "k",
            json!({"session": sid}),
        )
        .await;
    assert_eq!(err(&v).1, "session.not_found");
    let v = r
        .keyed(
            &mut o,
            "credentials.revoke",
            "other",
            "k",
            json!({"credential": cid}),
        )
        .await;
    assert_eq!(err(&v).1, "credential.not_found");
    let list = r
        .call(&mut o, "sessions.list", Some("other"), json!({}))
        .await;
    assert_eq!(ok(&list)["sessions"], json!([]));
    let creds = r
        .call(&mut o, "credentials.list", Some("other"), json!({}))
        .await;
    assert_eq!(ok(&creds)["credentials"].as_array().unwrap().len(), 1);
    // Idempotency keys are per project: "k" above did not collide.
    let usage = r
        .call(&mut o, "usage.summary", Some("other"), json!({}))
        .await;
    assert_eq!(ok(&usage)["totals"]["sessions_created"], 0);
}

// CE-P14-R005
#[tokio::test]
async fn streams_are_ordered_credited_resumable_and_end_once() {
    let r = rig().await;
    let mut c = r.gw.connect(true);
    let (sid, id) = session(&r, &mut c, "s").await;
    let v = r
        .call(
            &mut c,
            "streams.open",
            Some("local"),
            json!({"session": sid, "include_content": false, "credit": 2}),
        )
        .await;
    let stream = ok(&v)["stream"].as_str().unwrap().to_owned();
    assert!(stream.starts_with("stm_"));
    assert_eq!(ok(&v)["capacity"], 4);

    let e1 = envelope(
        1,
        id,
        DataClass::Operational,
        state(SessionState::Created, SessionState::Active),
    );
    r.gw.ingest(&e1);
    r.gw.ingest(&e1); // duplicate: dropped
    r.gw.ingest(&envelope(
        2,
        id,
        DataClass::Content,
        state(SessionState::Active, SessionState::Active),
    ));
    r.gw.ingest(&envelope(
        3,
        id,
        DataClass::Biometric,
        state(SessionState::Active, SessionState::Active),
    ));
    // Credit 2: two frames.
    let f = r.stream_frames(&mut c);
    assert_eq!(f.len(), 2);
    assert_eq!(f[0]["frame"], "stream");
    assert_eq!(f[0]["seq"], 1);
    assert_eq!(f[0]["item"], "event");
    assert_eq!(f[0]["event"]["topic"], "session_state_changed");
    assert_eq!(f[0]["event"]["data"]["to"], "active");
    assert_eq!(f[1]["seq"], 2);
    assert_eq!(f[1]["event"]["redacted"], true);
    assert!(f[1]["event"].get("data").is_none());
    assert!(r.stream_frames(&mut c).is_empty());

    let v = r
        .call(
            &mut c,
            "streams.credit",
            Some("local"),
            json!({"stream": stream, "credit": 10}),
        )
        .await;
    assert_eq!(ok(&v)["credit"], 4); // saturates at capacity
    let f = r.stream_frames(&mut c);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0]["seq"], 3);
    assert_eq!(f[0]["event"]["privacy"], "biometric");
    assert_eq!(f[0]["event"]["redacted"], true);

    // Resume after 1 on a new connection: 2 and 3 again, nothing twice.
    r.gw.disconnect(&c);
    let mut c2 = r.gw.connect(true);
    let v = r
        .call(
            &mut c2,
            "streams.resume",
            Some("local"),
            json!({"stream": stream, "after": 1, "credit": 4}),
        )
        .await;
    assert_eq!(ok(&v)["next_seq"], 4);
    assert_eq!(ok(&v)["gap"], Value::Null);
    let seqs: Vec<u64> = r
        .stream_frames(&mut c2)
        .iter()
        .map(|f| f["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [2, 3]);
    let v = r
        .call(
            &mut c2,
            "streams.resume",
            Some("local"),
            json!({"stream": stream, "after": 9}),
        )
        .await;
    assert_eq!(err(&v).1, "stream.cursor_ahead");
    // The old connection cannot credit a stream it no longer holds.
    let v = r
        .call(
            &mut c,
            "streams.credit",
            Some("local"),
            json!({"stream": stream, "credit": 1}),
        )
        .await;
    assert_eq!(err(&v).1, "stream.not_attached");

    // Closing the session ends the stream with a terminal item.
    let mut events = r.engine.subscribe().unwrap();
    let v = r
        .keyed(
            &mut c2,
            "sessions.close",
            "local",
            "close",
            json!({"session": sid}),
        )
        .await;
    ok(&v);
    while let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(200), events.recv()).await {
        r.gw.ingest(&env);
    }
    // Two credits were left: the end item waits for more, like any item.
    let f = r.stream_frames(&mut c2);
    assert_eq!(f.len(), 2);
    assert!(f.iter().all(|x| x["item"] == "event"));
    ok(&r
        .call(
            &mut c2,
            "streams.credit",
            Some("local"),
            json!({"stream": stream, "credit": 4}),
        )
        .await);
    let f = r.stream_frames(&mut c2);
    let last = f.last().expect("frames after close");
    assert_eq!(last["item"], "end");
    assert_eq!(last["reason"], "session_closed");
    assert_eq!(last["terminal"], true);
    r.gw.ingest(&envelope(
        9,
        id,
        DataClass::Operational,
        state(SessionState::Closed, SessionState::Closed),
    ));
    let v = r
        .call(
            &mut c2,
            "streams.credit",
            Some("local"),
            json!({"stream": stream, "credit": 4}),
        )
        .await;
    ok(&v);
    assert!(r.stream_frames(&mut c2).is_empty(), "nothing follows end");

    let v = r
        .call(
            &mut c2,
            "streams.open",
            Some("local"),
            json!({"session": sid, "include_content": false}),
        )
        .await;
    assert_eq!(err(&v).1, "session.closed");

    let rec = r
        .call(&mut c2, "usage.reconcile", Some("local"), json!({}))
        .await;
    assert_eq!(ok(&rec)["matches"], true, "{rec}");
}

// CE-P14-R005 (backpressure, gaps, cancel, shutdown, content scope)
#[tokio::test]
async fn full_buffers_skip_gaps_are_reported_and_cancel_is_terminal() {
    let r = rig().await;
    let mut c = r.gw.connect(true);
    let (sid, id) = session(&r, &mut c, "s").await;
    let v = r
        .call(
            &mut c,
            "streams.open",
            Some("local"),
            json!({"session": sid, "include_content": true}),
        )
        .await;
    let stream = ok(&v)["stream"].as_str().unwrap().to_owned();
    for n in 1..=6 {
        r.gw.ingest(&envelope(
            n,
            id,
            DataClass::Content,
            state(SessionState::Active, SessionState::Active),
        ));
    }
    r.gw.lagged(5);
    // Capacity 4: items 1-3 were evicted; credit 0 delivered nothing.
    assert!(r.stream_frames(&mut c).is_empty());
    ok(&r
        .call(
            &mut c,
            "streams.credit",
            Some("local"),
            json!({"stream": stream, "credit": 4}),
        )
        .await);
    let f = r.stream_frames(&mut c);
    assert_eq!(f[0]["seq"], 4);
    assert_eq!(f[0]["skipped"], json!({"from": 1, "to": 3}));
    assert_eq!(
        f[0]["event"]["redacted"], false,
        "content was asked for and allowed"
    );
    let gap = f.last().unwrap();
    assert_eq!(gap["item"], "gap");
    assert_eq!(gap["missed"], 5);

    let v = r
        .call(
            &mut c,
            "streams.cancel",
            Some("local"),
            json!({"stream": stream}),
        )
        .await;
    assert_eq!(ok(&v)["ended"], true);
    ok(&r
        .call(
            &mut c,
            "streams.credit",
            Some("local"),
            json!({"stream": stream, "credit": 1}),
        )
        .await);
    let f = r.stream_frames(&mut c);
    assert_eq!(f[0]["item"], "end");
    assert_eq!(f[0]["reason"], "cancelled");

    // Content needs content:read.
    let (_, key) = key_for(&r, &mut c, json!(["streams:read"])).await;
    let mut k = r.gw.connect(false);
    ok(&r
        .call(&mut k, "auth.authenticate", None, json!({"key": key}))
        .await);
    let v = r
        .call(
            &mut k,
            "streams.open",
            Some("local"),
            json!({"session": sid, "include_content": true}),
        )
        .await;
    assert_eq!(err(&v).1, "scope.missing");
    assert_eq!(v["error"]["details"]["scope"], "content:read");

    // A stream opened by a key stops delivering once the key is revoked.
    let v = r
        .call(
            &mut k,
            "streams.open",
            Some("local"),
            json!({"session": sid, "include_content": false, "credit": 4}),
        )
        .await;
    ok(&v);
    let kid = key
        .strip_prefix("cek_")
        .unwrap()
        .split('.')
        .next()
        .unwrap()
        .to_owned();
    ok(&r
        .keyed(
            &mut c,
            "credentials.revoke",
            "local",
            "rv",
            json!({"credential": kid}),
        )
        .await);
    r.gw.ingest(&envelope(
        20,
        id,
        DataClass::Operational,
        state(SessionState::Active, SessionState::Active),
    ));
    assert!(
        r.stream_frames(&mut k).is_empty(),
        "revoked keys receive nothing"
    );

    // Shutdown ends every open stream.
    let v = r
        .call(
            &mut c,
            "streams.open",
            Some("local"),
            json!({"session": sid, "include_content": false, "credit": 4}),
        )
        .await;
    ok(&v);
    r.gw.shutdown();
    let f = r.stream_frames(&mut c);
    assert_eq!(f.last().unwrap()["reason"], "shutdown");
}

// CE-P14-R007
#[tokio::test]
async fn configured_quotas_refuse_and_replays_are_free() {
    let quotas = QuotaConfig {
        limits: vec![
            QuotaLimit {
                dimension: Dimension::Requests,
                project: None,
                window: QuotaWindow::Fixed { seconds: 60 },
                max: 4,
            },
            QuotaLimit {
                dimension: Dimension::SessionsCreated,
                project: None,
                window: QuotaWindow::Total,
                max: 1,
            },
        ],
    };
    let r = rig_with(true, quotas).await;
    let mut c = r.gw.connect(true);
    let (_, _) = session(&r, &mut c, "s1").await; // request 1, session 1
    let again = r
        .keyed(&mut c, "sessions.create", "local", "s1", json!({}))
        .await;
    assert_eq!(again["replayed"], true); // free
    let v = r
        .keyed(&mut c, "sessions.create", "local", "s2", json!({}))
        .await;
    assert_eq!(err(&v), ("quota_exceeded".into(), "quota.exceeded".into()));
    assert_eq!(v["error"]["retryable"], false);
    let st = r
        .call(&mut c, "quota.status", Some("local"), json!({}))
        .await; // 2
    assert_eq!(ok(&st)["configured"], true);
    ok(&r
        .call(&mut c, "sessions.list", Some("local"), json!({}))
        .await); // 3
    ok(&r
        .call(&mut c, "sessions.list", Some("local"), json!({}))
        .await); // 4
    let v = r
        .call(&mut c, "sessions.list", Some("local"), json!({}))
        .await;
    assert_eq!(err(&v).0, "rate_limited");
    assert_eq!(v["error"]["retryable"], true);
    assert!(v["error"]["details"]["retry_after_ms"].as_u64().unwrap() <= 60_000);
    r.clock.advance(Duration::from_secs(60));
    ok(&r
        .call(&mut c, "sessions.list", Some("local"), json!({}))
        .await);
}

// CE-P14-R010
#[tokio::test]
async fn health_is_project_safe_and_host_sessions_are_read_only() {
    let r = rig().await;
    let mut c = r.gw.connect(true);
    let h = r
        .call(&mut c, "system.health", Some("local"), json!({}))
        .await;
    let h = ok(&h);
    assert_eq!(h["state"], "running");
    assert_eq!(h["ready"], true);
    assert!(
        h.get("open_sessions").is_none(),
        "engine-wide counts are not exposed"
    );
    assert_eq!(h["project"]["open_sessions"], 0);
    assert!(h["gateway"]["requests"].as_u64().is_some());

    // A host (Lab) session adopted into the project: readable, not closable.
    let info = r.engine.create_session(Default::default()).await.unwrap();
    assert!(r.gw.adopt(&ProjectId::new("local").unwrap(), info.id, info.created_at));
    let sid = info.id.to_string();
    let v = r
        .call(
            &mut c,
            "sessions.get",
            Some("local"),
            json!({"session": sid}),
        )
        .await;
    assert_eq!(ok(&v)["origin"], "host");
    assert_eq!(ok(&v)["closable"], false);
    let v = r
        .keyed(
            &mut c,
            "sessions.close",
            "local",
            "x",
            json!({"session": sid}),
        )
        .await;
    assert_eq!(err(&v).1, "session.not_owned");
    let h = r
        .call(&mut c, "system.health", Some("local"), json!({}))
        .await;
    assert_eq!(ok(&h)["project"]["open_sessions"], 1);
    let v = r
        .call(&mut c, "sessions.list", Some("local"), json!({"limit": 0}))
        .await;
    assert_eq!(err(&v).1, "list.limit_invalid");
    let v = r
        .call(&mut c, "sessions.list", Some("local"), json!({"limit": 51}))
        .await;
    assert_eq!(err(&v).1, "list.limit_invalid");

    let audit = r
        .call(&mut c, "audit.list", Some("local"), json!({"limit": 2}))
        .await;
    let recs = ok(&audit)["records"].as_array().unwrap();
    assert_eq!(recs.len(), 2);
    assert_eq!(recs[0]["outcome"], "list.limit_invalid");
    assert_eq!(recs[0]["principal"], "local");
}

// CE-P14-R005 (the pump)
#[tokio::test]
async fn the_pump_feeds_streams_and_ends_them_when_the_engine_stops() {
    let r = rig().await;
    let gw = Arc::new(r.gw);
    let engine = r.engine;
    let events = engine.subscribe().unwrap();
    let pump = {
        let gw = gw.clone();
        tokio::spawn(async move { gw.pump(events).await })
    };
    let mut c = gw.connect(true);
    let create = json!({"v":1,"id":"a","op":"sessions.create","project":"local","idempotency_key":"p","body":{}});
    let v = serde_json::to_value(gw.handle(&engine, &mut c, &create.to_string()).await).unwrap();
    let sid = v["result"]["session"].as_str().unwrap().to_owned();
    let open = json!({"v":1,"id":"b","op":"streams.open","project":"local","body":{"session": sid, "include_content": false, "credit": 4}});
    serde_json::to_value(gw.handle(&engine, &mut c, &open.to_string()).await).unwrap();
    engine.shutdown().await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), pump)
        .await
        .unwrap()
        .unwrap();
    let frames: Vec<Value> = gw
        .drain(&mut c)
        .into_iter()
        .map(|o| serde_json::to_value(o).unwrap())
        .collect();
    let last = frames.last().expect("a terminal frame");
    assert_eq!(last["item"], "end", "{frames:?}");
    assert!(["shutdown", "session_closed"].contains(&last["reason"].as_str().unwrap()));
}
