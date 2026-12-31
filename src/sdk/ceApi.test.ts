import { describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { CeApiClient, CeApiError, type StreamItem, type Transport } from './ceApi';

/* eslint-disable @typescript-eslint/no-explicit-any */
type Json = any;

/**
 * A real exchange with the bridge's `/api/v1`, recorded by the bridge test
 * `the_api_runs_a_session_and_follows_a_lab_recognition` (scripted ASR, "hello world again"):
 * `{"c": request}` and `{"s": frame}` lines in the order they crossed the socket.
 */
const RECORDED: Json[] = readFileSync(join(__dirname, '__fixtures__/bridge-api-session.jsonl'), 'utf8')
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l));

/** A transport that answers like the recording: each request gets the frames that followed it. */
function replay() {
  const groups: { c: Json; s: Json[] }[] = [];
  for (const line of RECORDED) {
    if (line.c) groups.push({ c: line.c, s: [] });
    else groups[groups.length - 1].s.push(line.s);
  }
  const sent: Json[] = [];
  const t: Transport = {
    onMessage: null,
    onClose: null,
    close: () => {},
    send(text) {
      const f = JSON.parse(text);
      sent.push(f);
      const g = groups.shift();
      if (!g) throw new Error(`unexpected request ${f.op}`);
      expect(f.op).toBe(g.c.op);
      expect(f.project).toBe(g.c.project);
      expect(f.body).toEqual(g.c.body);
      if (g.c.idempotency_key) expect(f.idempotency_key).toBe(g.c.idempotency_key);
      queueMicrotask(() => {
        for (const s of g.s) t.onMessage?.(JSON.stringify(s.frame === 'response' && s.id === g.c.id ? { ...s, id: f.id } : s));
      });
    },
  };
  return { t, sent, left: () => groups.length };
}

/** A transport the test drives by hand. */
function manual() {
  const sent: Json[] = [];
  const t: Transport & { push(f: Json): void; drop(reason: string): void } = {
    onMessage: null,
    onClose: null,
    close: vi.fn(),
    send: (text) => void sent.push(JSON.parse(text)),
    push: (f) => t.onMessage?.(JSON.stringify(f)),
    drop: (reason) => t.onClose?.(reason),
  };
  return { t, sent };
}

const ok = (id: string, result: Json, extra: Json = {}) => ({ frame: 'response', v: 1, id, ok: true, result, correlation_id: 'gw_1', replayed: false, ...extra });
const fail = (id: string, error: Json) => ({ frame: 'response', v: 1, id, ok: false, error, correlation_id: 'gw_2', replayed: false });
const item = (stream: string, seq: number, extra: Json = {}) => ({ frame: 'stream', v: 1, stream, seq, terminal: false, item: 'event', event: { topic: 'speech', kind: 'transcript', redacted: false }, ...extra });

describe('CE API client against a recorded bridge exchange (CE-P14-R009)', () => {
  it('runs a session and follows a Lab recognition exactly as the bridge answered', async () => {
    const { t, left } = replay();
    const api = new CeApiClient(t, { project: 'local' });

    const info = await api.info();
    expect(info.result.api_version).toBe(1);
    expect(info.result.auth).toEqual({ local: true, api_keys: false });
    expect(info.correlationId).toMatch(/^gw_/);
    expect((await api.health()).result.ready).toBe(true);

    const created = await api.createSession({ idempotencyKey: 'sdk-demo-1' });
    expect(created.replayed).toBe(false);
    expect(created.idempotencyKey).toBe('sdk-demo-1');
    const again = await api.createSession({ idempotencyKey: 'sdk-demo-1' });
    expect(again.replayed).toBe(true);
    expect(again.result.session).toBe(created.result.session);

    const items: StreamItem[] = [];
    const stream = await api.openStream(created.result.session, { includeContent: true, window: 32, onItem: (i) => items.push(i) });
    const closed = await api.closeSession(created.result.session, { idempotencyKey: 'sdk-demo-close' });
    expect(closed.result.state).toBe('closed');
    await Promise.resolve();
    expect(stream.ended).toBe(true);
    expect(stream.endReason).toBe('session_closed');
    expect(items.at(-1)).toMatchObject({ item: 'end', reason: 'session_closed' });

    // The Lab's own recognition, adopted read-only into the project.
    const list = await api.listSessions();
    const host = list.result.sessions.find((s) => s.origin === 'host' && s.state === 'active')!;
    expect(host.closable).toBe(false);
    await expect(api.closeSession(host.session, { idempotencyKey: 'not-mine' })).rejects.toMatchObject({ category: 'conflict', code: 'session.not_owned', retryable: false });
    const heard: StreamItem[] = [];
    const lab = await api.openStream(host.session, { includeContent: true, window: 256, onItem: (i) => heard.push(i) });
    await Promise.resolve();
    expect(lab.ended).toBe(true);
    const fin = heard.find((i) => i.item === 'event' && i.event.kind === 'transcript' && i.event.data?.status === 'final');
    expect(fin && fin.item === 'event' && fin.event.data.text.committed).toBe('hello world again');
    expect(heard.map((i) => i.seq)).toEqual(heard.map((_, n) => n + 1));
    expect(lab.duplicates).toBe(0);

    expect((await api.reconcile()).result.matches).toBe(true);
    expect(left()).toBe(0);
  });
});

describe('CE API client behavior (CE-P14-R009)', () => {
  it('turns refusals into typed errors with the server correlation id', async () => {
    const { t, sent } = manual();
    const api = new CeApiClient(t, { project: 'local' });
    const p = api.listSessions();
    t.push(fail(sent[0].id, { category: 'rate_limited', code: 'quota.rate_limited', message: 'slow down', retryable: true, details: { retry_after_ms: 900 } }));
    const e = await p.catch((x) => x);
    expect(e).toBeInstanceOf(CeApiError);
    expect(e).toMatchObject({ category: 'rate_limited', code: 'quota.rate_limited', retryable: true, correlationId: 'gw_2', details: { retry_after_ms: 900 } });
    // Never retried behind the caller's back.
    expect(sent).toHaveLength(1);
  });

  it('keys keyed writes, reuses a given key and refuses keys elsewhere', async () => {
    const { t, sent } = manual();
    const api = new CeApiClient(t, { project: 'local' });
    void api.createSession();
    void api.createSession();
    expect(sent[0].idempotency_key).toMatch(/^k-[0-9a-f-]+$/);
    expect(sent[1].idempotency_key).not.toBe(sent[0].idempotency_key);
    void api.closeSession('ses_1', { idempotencyKey: 'retry-me' });
    expect(sent[2]).toMatchObject({ op: 'sessions.close', idempotency_key: 'retry-me', project: 'local', v: 1 });
    await expect(api.closeSession('ses_1', { idempotencyKey: 'has space' })).rejects.toMatchObject({ code: 'idempotency.key_invalid' });
    await expect(api.request('sessions.list', {}, { idempotencyKey: 'x' })).rejects.toMatchObject({ code: 'idempotency.not_supported' });
    // system.info and auth.authenticate carry no project.
    void api.info();
    expect(sent.at(-1).project).toBeUndefined();
    expect(sent).toHaveLength(4);
  });

  it('times out without claiming the write failed, and ignores the late answer', async () => {
    vi.useFakeTimers();
    try {
      const { t, sent } = manual();
      const api = new CeApiClient(t, { project: 'local', timeoutMs: 1000 });
      const p = api.createSession({ idempotencyKey: 'slow' }).catch((x) => x);
      vi.advanceTimersByTime(1001);
      const e = await p;
      expect(e).toMatchObject({ category: 'deadline_exceeded', code: 'client.timeout', retryable: true });
      expect(e.message).toContain('may still have completed');
      t.push(ok(sent[0].id, { session: 'ses_1' }));
      const unkeyed = api.listSessions().catch((x) => x);
      vi.advanceTimersByTime(1001);
      expect(await unkeyed).toMatchObject({ code: 'client.timeout', retryable: false });
    } finally {
      vi.useRealTimers();
    }
  });

  it('fails what is in flight when the connection drops, and refuses new requests', async () => {
    const { t } = manual();
    const api = new CeApiClient(t, { project: 'local' });
    const keyed = api.closeSession('ses_1').catch((x) => x);
    const read = api.listSessions().catch((x) => x);
    t.drop('server went away');
    expect(await keyed).toMatchObject({ code: 'transport.closed', retryable: true });
    expect(await read).toMatchObject({ code: 'transport.closed', retryable: false });
    expect(api.isClosed).toBe(true);
    await expect(api.listSessions()).rejects.toMatchObject({ code: 'transport.closed' });
  });

  it('delivers stream items once, in order, and grants credit as they are consumed', async () => {
    const { t, sent } = manual();
    const api = new CeApiClient(t, { project: 'local' });
    const got: StreamItem[] = [];
    const opening = api.openStream('ses_1', { window: 4, onItem: (i) => got.push(i) });
    expect(sent[0]).toMatchObject({ op: 'streams.open', body: { session: 'ses_1', include_content: false, credit: 4 } });
    t.push(ok(sent[0].id, { stream: 'stm_a', capacity: 256 }));
    const s = await opening;
    t.push(item('stm_a', 1));
    t.push(item('stm_a', 1)); // duplicate
    t.push(item('stm_a', 2));
    expect(sent[1]).toMatchObject({ op: 'streams.credit', body: { stream: 'stm_a', credit: 2 } });
    t.push(item('stm_a', 5, { skipped: { from: 3, to: 4 } }));
    t.push(item('stm_b', 1)); // another stream: not ours
    expect(got.map((i) => i.seq)).toEqual([1, 2, 5]);
    expect(s.duplicates).toBe(1);
    expect(s.skipped).toEqual([{ from: 3, to: 4 }]);
    t.push({ frame: 'stream', v: 1, stream: 'stm_a', seq: 6, terminal: true, item: 'end', reason: 'cancelled' });
    t.push(item('stm_a', 7));
    expect(s.ended).toBe(true);
    expect(got.at(-1)).toEqual({ item: 'end', seq: 6, reason: 'cancelled' });
    expect(got).toHaveLength(4);
  });

  it('resumes from the cursor on a new connection', async () => {
    const first = manual();
    const api = new CeApiClient(first.t, { project: 'local' });
    const opening = api.openStream('ses_1', { window: 8 });
    first.t.push(ok(first.sent[0].id, { stream: 'stm_a', capacity: 8 }));
    const s = await opening;
    first.t.push(item('stm_a', 1));
    first.t.push(item('stm_a', 2));
    first.t.drop('network');
    expect(s.attached).toBe(false);

    const second = manual();
    const again = new CeApiClient(second.t, { project: 'local' });
    const got: StreamItem[] = [];
    const resuming = again.resumeStream({ id: s.id, session: s.session, cursor: s.cursor }, { window: 8, onItem: (i) => got.push(i) });
    expect(second.sent[0]).toMatchObject({ op: 'streams.resume', body: { stream: 'stm_a', after: 2, credit: 8 } });
    second.t.push(ok(second.sent[0].id, { stream: 'stm_a', next_seq: 4, gap: null }));
    const r = await resuming;
    second.t.push(item('stm_a', 2));
    second.t.push(item('stm_a', 3));
    expect(got.map((i) => i.seq)).toEqual([3]);
    expect(r.cursor).toBe(3);
  });
});
