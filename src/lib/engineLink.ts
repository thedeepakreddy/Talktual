// Talktual ↔ Communication Engine, on the server.
//
// When the server says so (`/api/capabilities` → `engine: true`), the cloud
// steps of Talktual go through the engine at `<server>/engine`:
//
//   * translation: each phrase is sent as heard text to an engine text
//     session for its language pair; the engine turns it into an utterance,
//     translates it (`talktual.default`: Talktual's own models, with the
//     server's providers only as a fallback when the server runs them) and
//     answers in order (`translated` / `untranslated`);
//   * voice: an engine speech output speaks each phrase (`talktual.default`:
//     Talktual's own voice, else the server's) and streams the audio back,
//     paced by the engine. With the own voice, the speaker's coarse voice
//     hints (pitch, tempo) shape it; a language it has no voice for is
//     refused and spoken with the device's voice.
//
// Nothing here runs in "On-device only" mode: callers only reach the cloud
// steps when the user allowed cloud processing, and only then does a
// session ask the engine for remote processing (`cloud: true`).
//
// If the engine cannot be reached, callers use the direct server path and
// `engineState()` says so (Settings shows it). An answer from the engine is
// never replaced by a second attempt elsewhere: a phrase the engine could
// not translate is reported untranslated, not silently retried.

import { SIGNALING_URL } from "./config";
import { knownCapabilities } from "./translate";

/** Where the engine is (same server as the API). */
export const ENGINE_URL = `${SIGNALING_URL}/engine`;
/** Build switch: VITE_ENGINE=0 keeps the direct path even if the server has the engine. */
const ENGINE_FLAG = !["0", "off", "false"].includes(String(import.meta.env?.VITE_ENGINE ?? "").toLowerCase());

/** After a failed connection, the engine is not tried again for this long. */
export const ENGINE_RETRY_MS = 30_000;
/** A connection that is not ready in this long is abandoned. */
export const ENGINE_CONNECT_MS = 4_000;
/** Language pairs with an open session, at most. */
const MAX_PAIRS = 4;
/** Phrases waiting on one pair, at most (the bridge holds 64). */
const MAX_PENDING = 32;

export type EngineState = "off" | "connecting" | "connected" | "unavailable";

export interface EngineSocket {
  binaryType: string;
  readyState: number;
  onopen: (() => void) | null;
  onmessage: ((e: { data: unknown }) => void) | null;
  onerror: (() => void) | null;
  onclose: (() => void) | null;
  send(data: string): void;
  close(): void;
}

/** The engine could not be used: the caller should take its direct path. */
export class EngineUnavailable extends Error {
  constructor(message: string) {
    super(message);
    this.name = "EngineUnavailable";
  }
}

/** The engine answered that this phrase has no translation. */
export class EngineUntranslated extends Error {
  constructor(readonly reason: string, readonly rateLimited = false) {
    super(rateLimited ? "too many requests" : `no translation (${reason})`);
    this.name = "EngineUntranslated";
  }
}

type Msg = Record<string, unknown> & { type?: string };

/** A translation and what the engine's verifier asks the reader to check. */
export interface EngineTranslation {
  text: string;
  /** `number_mismatch` (a number of the source is not in the translation), `protected_span_lost`. */
  check: string[];
}

const CHECKS = new Set(["number_mismatch", "protected_span_lost"]);
const checks = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && CHECKS.has(x)).slice(0, 4) : [];

interface Pending {
  resolve: (t: EngineTranslation) => void;
  reject: (err: Error) => void;
  utterance?: number;
  /** The caller gave up; its answer is dropped when it comes. */
  abandoned: boolean;
}

/** One engine text session: a language pair. */
class PairSession {
  private ws: EngineSocket;
  private queue: Pending[] = [];
  private readyWait: Promise<void>;
  closed = false;
  lastUsed = Date.now();

  constructor(
    open: (url: string) => EngineSocket,
    readonly from: string,
    readonly to: string,
    private onFail: () => void
  ) {
    this.ws = open(ENGINE_URL);
    this.readyWait = new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => fail("the engine did not answer"), ENGINE_CONNECT_MS);
      const fail = (why: string) => {
        clearTimeout(timer);
        reject(new EngineUnavailable(why));
        this.shutdown(new EngineUnavailable(why));
      };
      this.ws.onopen = () => {
        this.ws.send(
          JSON.stringify({
            type: "start",
            lang: from,
            sampleRate: 16000,
            input: "text",
            cloud: true,
            translation: {
              target: to,
              adapter: "talktual.default",
              source: { policy: "explicit", language: from },
              privacy: { allow_remote: true },
              budget: { deadline_ms: 10_000 },
            },
          })
        );
      };
      this.ws.onerror = () => fail("the engine connection failed");
      this.ws.onclose = () => fail("the engine connection closed");
      this.ws.onmessage = (e) => {
        const m = parse(e.data);
        if (!m) return;
        if (m.type === "ready") {
          clearTimeout(timer);
          resolve();
          this.ws.onerror = () => this.shutdown(new EngineUnavailable("the engine connection failed"));
          this.ws.onclose = () => this.shutdown(new EngineUnavailable("the engine connection closed"));
          return;
        }
        if (m.type === "error" && m.fatal) return fail(String(m.code ?? "engine error"));
        this.message(m);
      };
    });
    // Rejections are delivered to callers; this one must not go unhandled.
    this.readyWait.catch(() => {});
  }

  private message(m: Msg) {
    switch (m.type) {
      case "final": {
        // One final per phrase sent, in order. An empty one (the engine's
        // last, still-open utterance at the end) answers nothing.
        if (!String(m.text ?? "").trim()) return;
        const p = this.queue.find((x) => x.utterance === undefined);
        if (p) p.utterance = Number(m.utterance);
        return;
      }
      case "translated":
        return this.settle(Number(m.utterance), (p) => p.resolve({ text: String(m.text ?? ""), check: checks(m.check) }));
      case "untranslated":
        return this.settle(Number(m.utterance), (p) => p.reject(new EngineUntranslated(String(m.reason ?? "unavailable"))));
      case "error": {
        // A refused phrase (rate limit, too long, backlog): the oldest one
        // still waiting for its final.
        const i = this.queue.findIndex((x) => x.utterance === undefined);
        if (i < 0) return;
        const [p] = this.queue.splice(i, 1);
        if (!p.abandoned) p.reject(new EngineUntranslated(String(m.code ?? "error"), m.code === "bridge.rate_limited"));
        return;
      }
      case "warning":
        if (m.kind === "text_backlog") {
          const i = this.queue.findIndex((x) => x.utterance === undefined);
          if (i >= 0) {
            const [p] = this.queue.splice(i, 1);
            if (!p.abandoned) p.reject(new EngineUntranslated("backlog"));
          }
        }
        return;
      default:
        return;
    }
  }

  private settle(utterance: number, f: (p: Pending) => void) {
    const i = this.queue.findIndex((x) => x.utterance === utterance);
    if (i < 0) return;
    const [p] = this.queue.splice(i, 1);
    if (!p.abandoned) f(p);
  }

  async translate(text: string, signal?: AbortSignal): Promise<EngineTranslation> {
    this.lastUsed = Date.now();
    await this.readyWait;
    if (this.closed) throw new EngineUnavailable("the engine connection closed");
    if (this.queue.length >= MAX_PENDING) throw new EngineUntranslated("backlog");
    if (signal?.aborted) throw abortError();
    return new Promise<EngineTranslation>((resolve, reject) => {
      const p: Pending = { resolve, reject, abandoned: false };
      this.queue.push(p);
      signal?.addEventListener(
        "abort",
        () => {
          if (p.abandoned) return;
          p.abandoned = true;
          reject(abortError());
        },
        { once: true }
      );
      try {
        this.ws.send(JSON.stringify({ type: "text", text, final: true }));
      } catch {
        this.shutdown(new EngineUnavailable("the engine connection failed"));
      }
    });
  }

  shutdown(err: Error) {
    if (this.closed) return;
    this.closed = true;
    const waiting = this.queue;
    this.queue = [];
    for (const p of waiting) if (!p.abandoned) p.reject(err);
    this.ws.onopen = this.ws.onmessage = this.ws.onerror = this.ws.onclose = null;
    try {
      this.ws.close();
    } catch {
      /* already closed */
    }
    if (err instanceof EngineUnavailable) this.onFail();
  }
}

// ----------------------------------------------------------------- speech

/** Plays the engine's audio frames (`u64` position + PCM16, 24 kHz mono). */
export interface FramePlayer {
  push(frame: ArrayBuffer, sampleRate: number): void;
  /** Seconds until everything pushed has been heard. */
  remaining(): number;
  stop(): void;
}

/** `unsupported`: the engine's voice does not speak this language. */
export type EngineSpeakResult = "ok" | "unavailable" | "failed" | "cancelled" | "unsupported";

/** Coarse voice hints for the own voice (from the speaker's opt-in descriptor). */
export interface SpeakShape {
  /** The speaker's median pitch, Hz. */
  targetF0Hz: number;
  /** Tempo factor. */
  rate: number;
}

const OWN_VOICE = "talktual.own";

/** The shape as the bridge takes it, in its ranges; nothing if not finite. */
function shapeMessage(shape: SpeakShape): { targetF0Hz: number; rate: number } | null {
  if (!Number.isFinite(shape.targetF0Hz) || !Number.isFinite(shape.rate)) return null;
  return {
    targetF0Hz: Math.min(500, Math.max(50, shape.targetF0Hz)),
    rate: Math.min(2, Math.max(0.5, shape.rate)),
  };
}

interface SpeakJob {
  delivery?: string;
  started: boolean;
  player: FramePlayer;
  done: (r: EngineSpeakResult) => void;
}

class SpeechSession {
  private ws: EngineSocket;
  private readyWait: Promise<void>;
  private rate = 24_000;
  /** The engine's synthesizer for this output. */
  private synthesizer = "";
  private job: SpeakJob | null = null;
  /** The say request waiting for its receipt. */
  private awaitingReceipt = false;
  closed = false;

  constructor(open: (url: string) => EngineSocket, private onFail: () => void) {
    this.ws = open(ENGINE_URL);
    this.ws.binaryType = "arraybuffer";
    this.readyWait = new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => fail("the engine did not answer"), ENGINE_CONNECT_MS);
      const fail = (why: string) => {
        clearTimeout(timer);
        reject(new EngineUnavailable(why));
        this.shutdown(true);
      };
      this.ws.onopen = () =>
        this.ws.send(JSON.stringify({ type: "speech-open", audio: 1, config: { synthesizer: "talktual.default", allow_remote: true } }));
      this.ws.onerror = () => fail("the engine connection failed");
      this.ws.onclose = () => fail("the engine connection closed");
      this.ws.onmessage = (e) => {
        if (e.data instanceof ArrayBuffer) return this.frame(e.data);
        const m = parse(e.data);
        if (!m) return;
        if (m.type === "speech-ready") {
          clearTimeout(timer);
          this.rate = Number(m.sampleRate) || 24_000;
          this.synthesizer = String((m.status as Msg | undefined)?.synthesizer ?? "");
          this.ws.onerror = () => this.shutdown(true);
          this.ws.onclose = () => this.shutdown(true);
          return resolve();
        }
        if (m.type === "error" && !this.job) return fail(String(m.code ?? "engine error"));
        this.message(m);
      };
    });
    this.readyWait.catch(() => {});
  }

  private frame(data: ArrayBuffer) {
    // Only the current delivery's audio, once it has started playing.
    if (this.job?.started) this.job.player.push(data, this.rate);
  }

  private message(m: Msg) {
    const job = this.job;
    if (!job) return;
    if (m.type === "speech" && m.op === "say" && this.awaitingReceipt) {
      this.awaitingReceipt = false;
      job.delivery = String((m.result as Msg | undefined)?.delivery ?? "");
      return;
    }
    if (m.type === "error" && this.awaitingReceipt) {
      this.awaitingReceipt = false;
      return this.finish(m.code === "bridge.voice_language" ? "unsupported" : "failed");
    }
    if (m.type !== "ce-event" || m.topic !== "delivery") return;
    const d = (m.data ?? {}) as Msg;
    if (!job.delivery || d.delivery !== job.delivery) return;
    if (m.kind === "playback_started") job.started = true;
    if (m.kind === "ended") {
      if (d.outcome !== "completed") return this.finish("failed");
      // The engine has sent everything; wait for it to be heard here.
      const wait = Math.max(0, job.player.remaining());
      setTimeout(() => {
        if (this.job === job) this.finish("ok");
      }, wait * 1000);
    }
  }

  private finish(r: EngineSpeakResult) {
    const job = this.job;
    if (!job) return;
    this.job = null;
    job.done(r);
  }

  async speak(text: string, lang: string, player: FramePlayer, signal: AbortSignal, shape?: SpeakShape): Promise<EngineSpeakResult> {
    await this.readyWait;
    if (this.closed) return "unavailable";
    if (signal.aborted) return "cancelled";
    // Only the own voice takes the hints; the caller's direct path carries
    // them to the server's voice.
    if (shape && this.synthesizer !== OWN_VOICE) return "unavailable";
    const shaped = shape ? shapeMessage(shape) : null;
    return new Promise<EngineSpeakResult>((resolve) => {
      const job: SpeakJob = { started: false, player, done: resolve };
      this.job = job;
      this.awaitingReceipt = true;
      signal.addEventListener(
        "abort",
        () => {
          if (this.job !== job) return;
          player.stop();
          try {
            this.ws.send(JSON.stringify({ type: "speech-control", control: { control: "cancel_all" } }));
          } catch {
            /* the connection is gone; nothing is playing */
          }
          this.awaitingReceipt = false;
          this.finish("cancelled");
        },
        { once: true }
      );
      try {
        this.ws.send(JSON.stringify(shaped ? { type: "speech-say", text, lang, shape: shaped } : { type: "speech-say", text, lang }));
      } catch {
        this.shutdown(true);
      }
    });
  }

  shutdown(failed: boolean) {
    if (this.closed) return;
    this.closed = true;
    this.job?.player.stop();
    const hadJob = this.job !== null;
    this.finish(hadJob ? "failed" : "unavailable");
    this.ws.onopen = this.ws.onmessage = this.ws.onerror = this.ws.onclose = null;
    try {
      this.ws.close();
    } catch {
      /* already closed */
    }
    if (failed) this.onFail();
  }
}

// ------------------------------------------------------------------ link

export interface EngineLinkDeps {
  openSocket?: (url: string) => EngineSocket;
  /** Does the server have the engine? Default: the capabilities the page fetched. */
  available?: () => boolean;
  now?: () => number;
}

function parse(data: unknown): Msg | null {
  if (typeof data !== "string") return null;
  try {
    const v = JSON.parse(data);
    return v && typeof v === "object" ? (v as Msg) : null;
  } catch {
    return null;
  }
}

function abortError(): Error {
  const e = new Error("aborted");
  e.name = "AbortError";
  return e;
}

const primary = (tag: string) => tag.split("-")[0].toLowerCase();

export class EngineLink {
  private pairs = new Map<string, PairSession>();
  private speech: SpeechSession | null = null;
  private retryAt = 0;
  private state: EngineState = "off";
  private listeners = new Set<(s: EngineState) => void>();
  private open: (url: string) => EngineSocket;
  private available: () => boolean;
  private now: () => number;

  constructor(deps: EngineLinkDeps = {}) {
    this.open = deps.openSocket ?? ((url) => new WebSocket(url) as unknown as EngineSocket);
    this.available =
      deps.available ??
      (() => ENGINE_FLAG && typeof WebSocket !== "undefined" && knownCapabilities()?.engine === true);
    this.now = deps.now ?? Date.now;
  }

  get current(): EngineState {
    return this.state;
  }

  onState(fn: (s: EngineState) => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  private set(s: EngineState) {
    if (s === this.state) return;
    this.state = s;
    for (const l of this.listeners) l(s);
  }

  private failed = () => {
    this.retryAt = this.now() + ENGINE_RETRY_MS;
    this.set("unavailable");
  };

  /** Can the engine be used now? (Synchronous; no connection is made.) */
  usable(): boolean {
    if (!this.available()) {
      this.set("off");
      return false;
    }
    if (this.now() < this.retryAt) return false;
    return true;
  }

  /**
   * Translate a complete phrase through the engine. Rejects with
   * `EngineUnavailable` (take the direct path), `EngineUntranslated` (the
   * engine's answer: no translation), or an AbortError.
   */
  async translate(text: string, from: string, to: string, signal?: AbortSignal): Promise<string> {
    return (await this.translateChecked(text, from, to, signal)).text;
  }

  /** As `translate`, with what the engine's verifier asks the reader to check. */
  async translateChecked(text: string, from: string, to: string, signal?: AbortSignal): Promise<EngineTranslation> {
    if (!this.usable()) throw new EngineUnavailable("the engine is not available");
    const key = `${primary(from)}>${primary(to)}`;
    let pair = this.pairs.get(key);
    if (!pair || pair.closed) {
      if (this.pairs.size >= MAX_PAIRS) {
        const oldest = [...this.pairs.entries()].sort((a, b) => a[1].lastUsed - b[1].lastUsed)[0];
        oldest[1].shutdown(new EngineUnavailable("closed (language pairs)"));
        this.pairs.delete(oldest[0]);
      }
      if (this.state !== "connected") this.set("connecting");
      pair = new PairSession(this.open, from, primary(to), this.failed);
      this.pairs.set(key, pair);
    }
    const out = await pair.translate(text, signal);
    this.set("connected");
    return out;
  }

  /** Speak through the engine's speech output (`shape`: the speaker's coarse voice hints). */
  async speak(text: string, lang: string, player: FramePlayer, signal: AbortSignal, shape?: SpeakShape): Promise<EngineSpeakResult> {
    if (!this.usable()) return "unavailable";
    if (!this.speech || this.speech.closed) {
      if (this.state !== "connected") this.set("connecting");
      this.speech = new SpeechSession(this.open, this.failed);
    }
    try {
      const r = await this.speech.speak(text, lang, player, signal, shape);
      if (r === "ok") this.set("connected");
      return r;
    } catch {
      return "unavailable";
    }
  }

  /** Close every engine session (privacy reset, tests). */
  close() {
    for (const p of this.pairs.values()) p.shutdown(new Error("closed"));
    this.pairs.clear();
    this.speech?.shutdown(false);
    this.speech = null;
  }
}

let shared: EngineLink | null = null;

/** The app's engine link. */
export function engineLink(): EngineLink {
  if (!shared) shared = new EngineLink();
  return shared;
}

/** Test hook. */
export function setEngineLinkForTests(link: EngineLink | null) {
  shared?.close();
  shared = link;
}
