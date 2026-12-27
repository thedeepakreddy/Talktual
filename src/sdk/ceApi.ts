// A TypeScript client for CE's versioned public API, v1 (Phase 14,
// ADR-0040). It speaks JSON frames over one WebSocket to a gateway, such as
// the Talktual bridge's `/api/v1`.
//
// What it does and does not do:
//   * Requests are matched to responses by id; every response carries the
//     server's correlation id, and errors become typed `CeApiError`s.
//   * Keyed writes (sessions.create, sessions.close, credentials.revoke) get
//     an idempotency key automatically. Pass your own key to retry one
//     safely; the server replays the stored result instead of running it
//     again.
//   * Nothing is retried behind your back. `error.retryable` says whether a
//     retry can help; retrying an unkeyed write is your decision.
//   * Streams keep their cursor, drop items they already delivered, and
//     grant credit as you consume, so the server never sends more than the
//     window you allow. After a reconnect, `resume` continues from the
//     cursor.

/* eslint-disable @typescript-eslint/no-explicit-any */
type Json = any;

export const API_VERSION = 1;
export const API_PATH = '/api/v1';

export type ApiErrorCategory =
  | 'invalid_request'
  | 'unsupported_version'
  | 'unauthenticated'
  | 'forbidden'
  | 'not_found'
  | 'conflict'
  | 'rate_limited'
  | 'quota_exceeded'
  | 'deadline_exceeded'
  | 'payload_too_large'
  | 'unavailable'
  | 'cancelled'
  | 'internal';

/** A refusal or failure, as the gateway reported it (or as the client saw it). */
export class CeApiError extends Error {
  readonly category: ApiErrorCategory;
  readonly code: string;
  readonly retryable: boolean;
  readonly details: Record<string, Json>;
  readonly correlationId: string | null;
  readonly requestId: string | null;

  constructor(e: { category: ApiErrorCategory; code: string; message: string; retryable?: boolean; details?: Record<string, Json> }, correlationId: string | null = null, requestId: string | null = null) {
    super(e.message);
    this.name = 'CeApiError';
    this.category = e.category;
    this.code = e.code;
    this.retryable = e.retryable ?? false;
    this.details = e.details ?? {};
    this.correlationId = correlationId;
    this.requestId = requestId;
  }
}

/** Client-side failures share the server's categories. */
const local = (category: ApiErrorCategory, code: string, message: string, retryable = false) => new CeApiError({ category, code, message, retryable });

/** Ops whose writes are deduplicated by an idempotency key. */
export const KEYED_OPS = new Set(['sessions.create', 'sessions.close', 'credentials.revoke']);

export type Scope = 'system:read' | 'sessions:read' | 'sessions:write' | 'streams:read' | 'content:read' | 'usage:read' | 'audit:read' | 'credentials:manage';

export interface SessionView {
  session: string;
  state: 'created' | 'active' | 'closing' | 'closed' | 'failed';
  origin: 'api' | 'host';
  created_at_ms: number;
  mode: string | null;
  closable: boolean;
}

export interface PublicEvent {
  schema_version: number;
  topic: string;
  kind: string;
  privacy: 'public' | 'operational' | 'personal' | 'content' | 'biometric' | 'secret';
  session: string;
  emitted_at_ms: number;
  redacted: boolean;
  data?: Json;
}

export type StreamItem =
  | { item: 'event'; seq: number; skipped?: { from: number; to: number }; event: PublicEvent }
  | { item: 'gap'; seq: number; skipped?: { from: number; to: number }; reason: 'engine_lagged'; missed: number }
  | { item: 'end'; seq: number; skipped?: { from: number; to: number }; reason: 'cancelled' | 'session_closed' | 'shutdown' };

/** What the client needs from a socket. `webSocketTransport` adapts a WebSocket. */
export interface Transport {
  send(text: string): void;
  close(): void;
  onMessage: ((text: string) => void) | null;
  onClose: ((reason: string) => void) | null;
}

/** The part of a WebSocket the client uses (a browser WebSocket fits). */
export interface SocketLike {
  onopen: (() => void) | null;
  onmessage: ((e: { data: unknown }) => void) | null;
  onerror: (() => void) | null;
  onclose: ((e?: { code?: number; reason?: string }) => void) | null;
  send(data: string): void;
  close(): void;
}

/** Open a WebSocket and resolve once it is connected. */
export function webSocketTransport(url: string, make: (url: string) => SocketLike = (u) => new WebSocket(u) as unknown as SocketLike): Promise<Transport> {
  return new Promise((resolve, reject) => {
    const ws = make(url);
    const t: Transport = {
      send: (text) => ws.send(text),
      close: () => ws.close(),
      onMessage: null,
      onClose: null,
    };
    let open = false;
    ws.onopen = () => {
      open = true;
      resolve(t);
    };
    ws.onmessage = (e) => typeof e.data === 'string' && t.onMessage?.(e.data);
    ws.onerror = () => !open && reject(local('unavailable', 'transport.connect_failed', `could not connect to ${url}`, true));
    ws.onclose = (e) => (open ? t.onClose?.(e?.reason || `closed (${e?.code ?? 'no code'})`) : reject(local('unavailable', 'transport.connect_failed', `could not connect to ${url}`, true)));
  });
}

export interface RequestOptions {
  /** Overrides the client's project. `null`: send none (system.info, auth.authenticate). */
  project?: string | null;
  /** For keyed ops: reuse this key to retry safely. Generated when absent. */
  idempotencyKey?: string;
  /** Asks the server to give up after this long (it bounds engine reads). */
  deadlineMs?: number;
  /** Client-side wait for the response. The request may still complete on the server. */
  timeoutMs?: number;
}

export interface Reply<T = Json> {
  result: T;
  replayed: boolean;
  correlationId: string;
  /** The key that was sent, for keyed ops (keep it to retry safely). */
  idempotencyKey?: string;
}

interface Pending {
  resolve: (r: Reply) => void;
  reject: (e: CeApiError) => void;
  timer: ReturnType<typeof setTimeout> | null;
  key?: string;
  /** Runs as the success frame is read, before anything after it. */
  onOk?: (result: Json) => void;
}

const TOKEN = /^[A-Za-z0-9._:-]{1,128}$/;

function newKey(): string {
  const c = (globalThis as Json).crypto;
  if (c?.randomUUID) return `k-${c.randomUUID()}`;
  if (c?.getRandomValues) return `k-${Array.from(c.getRandomValues(new Uint8Array(16)) as Uint8Array, (b) => b.toString(16).padStart(2, '0')).join('')}`;
  throw local('unavailable', 'client.no_random', 'no secure random source for an idempotency key; pass idempotencyKey');
}

export interface ClientOptions {
  /** The project requests act in (the bridge's local project is `local`). */
  project?: string;
  /** Default client-side wait for a response. */
  timeoutMs?: number;
}

export class CeApiClient {
  readonly project: string | null;
  private readonly t: Transport;
  private readonly timeoutMs: number;
  private n = 0;
  private readonly pending = new Map<string, Pending>();
  private readonly streams = new Map<string, CeStream>();
  private closedReason: string | null = null;

  constructor(transport: Transport, opts: ClientOptions = {}) {
    this.t = transport;
    this.project = opts.project ?? null;
    this.timeoutMs = opts.timeoutMs ?? 15_000;
    transport.onMessage = (text) => this.receive(text);
    transport.onClose = (reason) => this.closed(reason);
  }

  /** Connect to a bridge (`ws://host:port`) or a full API URL. */
  static async connect(url: string, opts: ClientOptions = {}, make?: (url: string) => SocketLike): Promise<CeApiClient> {
    const base = url.replace(/\/$/, '');
    const full = base.endsWith(API_PATH) ? base : `${base}${API_PATH}`;
    return new CeApiClient(await webSocketTransport(full, make), opts);
  }

  get isClosed(): boolean {
    return this.closedReason != null;
  }

  close(): void {
    this.t.close();
    this.closed('closed by the client');
  }

  /** Send one request. Rejects with `CeApiError`. */
  request<T = Json>(op: string, body: Json = {}, opts: RequestOptions = {}): Promise<Reply<T>> {
    return this.send<T>(op, body, opts);
  }

  private send<T>(op: string, body: Json, opts: RequestOptions, onOk?: (result: Json) => void): Promise<Reply<T>> {
    if (this.closedReason != null) return Promise.reject(local('unavailable', 'transport.closed', `the connection is closed: ${this.closedReason}`, true));
    const id = `r${++this.n}`;
    const frame: Json = { v: API_VERSION, id, op, body };
    const project = opts.project === undefined ? this.project : opts.project;
    if (project != null) frame.project = project;
    let key: string | undefined;
    if (KEYED_OPS.has(op)) {
      key = opts.idempotencyKey ?? newKey();
      if (!TOKEN.test(key)) return Promise.reject(local('invalid_request', 'idempotency.key_invalid', 'an idempotency key is 1-128 of A-Z a-z 0-9 . _ : -'));
      frame.idempotency_key = key;
    } else if (opts.idempotencyKey != null) {
      return Promise.reject(local('invalid_request', 'idempotency.not_supported', `${op} takes no idempotency key`));
    }
    if (opts.deadlineMs != null) frame.deadline_ms = opts.deadlineMs;
    return new Promise<Reply<T>>((resolve, reject) => {
      const wait = opts.timeoutMs ?? this.timeoutMs;
      const timer =
        wait > 0
          ? setTimeout(() => {
              this.pending.delete(id);
              // A timeout says nothing about whether the server did the work.
              reject(local('deadline_exceeded', 'client.timeout', `no response to ${op} within ${wait} ms; it may still have completed${key ? ' (retry with the same idempotency key)' : ''}`, key != null));
            }, wait)
          : null;
      this.pending.set(id, { resolve: resolve as (r: Reply) => void, reject, timer, key, onOk });
      try {
        this.t.send(JSON.stringify(frame));
      } catch {
        this.settle(id);
        reject(local('unavailable', 'transport.send_failed', 'the request could not be sent', true));
      }
    });
  }

  // --- Typed operations -------------------------------------------------------

  info() {
    return this.request('system.info', {}, { project: null });
  }
  health(deadlineMs?: number) {
    return this.request('system.health', {}, { deadlineMs });
  }
  authenticate(key: string) {
    return this.request('auth.authenticate', { key }, { project: null });
  }
  createSession(opts: { mode?: string; idempotencyKey?: string } = {}) {
    return this.request<SessionView>('sessions.create', opts.mode ? { mode: opts.mode } : {}, { idempotencyKey: opts.idempotencyKey });
  }
  getSession(session: string) {
    return this.request<SessionView>('sessions.get', { session });
  }
  listSessions(limit?: number) {
    return this.request<{ sessions: SessionView[] }>('sessions.list', limit ? { limit } : {});
  }
  closeSession(session: string, opts: { idempotencyKey?: string } = {}) {
    return this.request<SessionView>('sessions.close', { session }, { idempotencyKey: opts.idempotencyKey });
  }
  usageSummary() {
    return this.request('usage.summary');
  }
  reconcile() {
    return this.request('usage.reconcile');
  }
  quotaStatus() {
    return this.request('quota.status');
  }
  audit(limit?: number) {
    return this.request('audit.list', limit ? { limit } : {});
  }
  createCredential(scopes: Scope[], expiresAtMs?: number) {
    return this.request('credentials.create', { scopes, ...(expiresAtMs != null && { expires_at_ms: expiresAtMs }) });
  }
  listCredentials() {
    return this.request('credentials.list');
  }
  rotateCredential(credential: string) {
    return this.request('credentials.rotate', { credential });
  }
  revokeCredential(credential: string, opts: { idempotencyKey?: string } = {}) {
    return this.request('credentials.revoke', { credential }, { idempotencyKey: opts.idempotencyKey });
  }

  /** Open a stream of a session's events. */
  async openStream(session: string, opts: StreamOptions = {}): Promise<CeStream> {
    const window = opts.window ?? 64;
    let s: CeStream | null = null;
    // The stream is registered as its response is read: its first items
    // can follow in the very next frames.
    await this.send('streams.open', { session, include_content: opts.includeContent ?? false, credit: window }, {}, (result) => {
      s = new CeStream(this, result.stream, session, Math.min(window, result.capacity ?? window), opts.onItem ?? null);
      this.streams.set(s.id, s);
    });
    return s!;
  }

  /** Re-attach a stream (for example after reconnecting) from its cursor. */
  async resumeStream(stream: CeStream | { id: string; session: string; cursor: number }, opts: StreamOptions = {}): Promise<CeStream> {
    const window = opts.window ?? 64;
    const s = stream instanceof CeStream && stream.client === this ? stream : new CeStream(this, stream.id, stream.session, window, opts.onItem ?? null, stream.cursor);
    if (opts.onItem) s.onItem = opts.onItem;
    await this.send('streams.resume', { stream: stream.id, after: stream.cursor, credit: window }, {}, (result) => {
      s.reattached(Math.min(window, result.capacity ?? window));
      this.streams.set(s.id, s);
    });
    return s;
  }

  // --- Internals ------------------------------------------------------------

  private settle(id: string): Pending | undefined {
    const p = this.pending.get(id);
    if (p) {
      if (p.timer) clearTimeout(p.timer);
      this.pending.delete(id);
    }
    return p;
  }

  private receive(text: string) {
    let f: Json;
    try {
      f = JSON.parse(text);
    } catch {
      return;
    }
    if (f?.frame === 'stream') {
      this.streams.get(f.stream)?.receive(f);
      return;
    }
    if (f?.frame !== 'response') return;
    const p = f.id != null ? this.settle(String(f.id)) : undefined;
    if (!p) return; // late (timed out) or unmatched: nothing waits for it
    if (f.ok) p.onOk?.(f.result);
    if (f.ok) p.resolve({ result: f.result, replayed: !!f.replayed, correlationId: f.correlation_id, ...(p.key && { idempotencyKey: p.key }) });
    else p.reject(new CeApiError(f.error, f.correlation_id ?? null, f.id ?? null));
  }

  private closed(reason: string) {
    if (this.closedReason != null) return;
    this.closedReason = reason;
    for (const [id, p] of [...this.pending]) {
      this.settle(id);
      p.reject(local('unavailable', 'transport.closed', `the connection closed before a response: ${reason}`, p.key != null));
    }
    for (const s of this.streams.values()) s.detached();
  }

  /** @internal */
  forget(stream: CeStream) {
    this.streams.delete(stream.id);
  }
}

export interface StreamOptions {
  includeContent?: boolean;
  /** How many items may be in flight; the server caps it at its capacity. */
  window?: number;
  onItem?: ((item: StreamItem) => void) | null;
}

/** One stream. Items arrive in order, at most once, within the credit window. */
export class CeStream {
  readonly id: string;
  readonly session: string;
  /** The highest sequence delivered to `onItem`. */
  cursor: number;
  ended = false;
  endReason: string | null = null;
  attached = true;
  /** Items dropped because they had already been delivered. */
  duplicates = 0;
  /** Sequence ranges the server reported as skipped (evicted while full). */
  readonly skipped: { from: number; to: number }[] = [];
  onItem: ((item: StreamItem) => void) | null;
  /** @internal */
  readonly client: CeApiClient;
  private window: number;
  private unacked = 0;

  constructor(client: CeApiClient, id: string, session: string, window: number, onItem: ((item: StreamItem) => void) | null, cursor = 0) {
    this.client = client;
    this.id = id;
    this.session = session;
    this.window = Math.max(1, window);
    this.onItem = onItem;
    this.cursor = cursor;
  }

  /** @internal */
  receive(f: Json) {
    if (this.ended || typeof f.seq !== 'number') return;
    if (f.seq <= this.cursor) {
      this.duplicates++;
      return;
    }
    this.cursor = f.seq;
    if (f.skipped) this.skipped.push(f.skipped);
    const item = { ...f } as Json;
    delete item.frame;
    delete item.v;
    delete item.stream;
    delete item.terminal;
    if (f.terminal) {
      this.ended = true;
      this.endReason = f.reason ?? null;
      this.client.forget(this);
    }
    this.onItem?.(item as StreamItem);
    if (!this.ended && ++this.unacked >= Math.ceil(this.window / 2)) {
      // Replenish what was consumed. A failed credit is harmless: delivery
      // pauses until the next grant or a resume.
      const credit = this.unacked;
      this.unacked = 0;
      this.client.request('streams.credit', { stream: this.id, credit }).catch(() => {});
    }
  }

  /** @internal */
  reattached(window: number) {
    this.window = Math.max(1, window);
    this.unacked = 0;
    this.attached = true;
  }

  /** @internal */
  detached() {
    this.attached = false;
  }

  /** Stop the stream; the server sends a final `end` item. */
  cancel() {
    return this.client.request('streams.cancel', { stream: this.id });
  }
}
