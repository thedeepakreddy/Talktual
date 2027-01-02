// Translation goes through our own proxy so the provider (and its key) is a
// server-side decision. The proxy picks the fastest configured provider and
// falls back to MyMemory, which needs no key at all.

import { API_BASE } from "./config";
import type { TranslationRequest, TranslationResult, TranslationErrorCode } from "../engine/ports";
import { EngineUnavailable, EngineUntranslated, engineLink } from "./engineLink";

export type TranslatorId = "gemini" | "deepl" | "mymemory";

export interface Capabilities {
  tts: boolean;
  stt: boolean;
  translator: TranslatorId;
  /** True when the translator is cheap/fast enough to run on interim text. */
  liveCaptions: boolean;
  /** The Communication Engine is reachable at /engine on the server. */
  engine?: boolean;
}

/**
 * Raised when no translation could be produced. Callers decide how to keep the
 * call going (e.g. send the original text, clearly marked) — the failure must
 * never be passed off as a successful translation.
 */
export class TranslationError extends Error {
  constructor(
    message: string,
    readonly reason: "http" | "timeout" | "network" | "malformed",
    readonly status?: number
  ) {
    super(message);
    this.name = "TranslationError";
  }
}

/** A translation, and whether the engine's verifier found a number of the source missing from it. */
export interface CheckedTranslation {
  text: string;
  checkNumbers?: boolean;
}

/** Client-side budget; slightly above the server's provider timeout. */
export const TRANSLATE_TIMEOUT_MS = 10_000;

const cache = new Map<string, CheckedTranslation>();
const inFlight = new Map<string, Promise<CheckedTranslation>>();
const MAX_CACHE = 500;

/** Phase 6: drop cached translations (session end, mode change, privacy reset). */
export function clearTranslationCache(): void {
  cache.clear();
  inFlight.clear();
  // Engine sessions hold the phrases in flight: end them too.
  engineLink().close();
}

function key(text: string, from: string, to: string) {
  return `${from}>${to}:${text}`;
}

function remember(k: string, value: CheckedTranslation) {
  if (cache.size >= MAX_CACHE) {
    // Cheap FIFO eviction — order of insertion is Map's iteration order.
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(k, value);
}

/**
 * Translates one piece of text. Resolves with the translation, or rejects with
 * a TranslationError (or the caller's AbortError). Only real translations are
 * cached, so a transient provider outage can't poison later turns.
 */
export async function translateText(
  text: string,
  fromLang: string,
  toLang: string,
  signal?: AbortSignal
): Promise<string> {
  return (await translateChecked(text, fromLang, toLang, signal)).text;
}

/** As `translateText`, with the engine verifier's number check. */
export async function translateChecked(
  text: string,
  fromLang: string,
  toLang: string,
  signal?: AbortSignal
): Promise<CheckedTranslation> {
  const trimmed = text.trim();
  if (!trimmed) return { text: "" };

  const from = fromLang.split("-")[0];
  const to = toLang.split("-")[0];
  if (from === to) return { text: trimmed };

  const k = key(trimmed, from, to);
  const cached = cache.get(k);
  if (cached !== undefined) return cached;

  // Callers with their own abort signal (live captions) don't share requests:
  // aborting one must not reject another caller's promise.
  const pending = signal ? undefined : inFlight.get(k);
  if (pending) return pending;

  const request = (async () => {
    // Manual combine: AbortSignal.any/timeout are too new for older iOS Safari.
    const controller = new AbortController();
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, TRANSLATE_TIMEOUT_MS);
    const onAbort = () => controller.abort();
    if (signal) {
      if (signal.aborted) controller.abort();
      else signal.addEventListener("abort", onAbort, { once: true });
    }
    try {
      return await fetchTranslation(k, trimmed, from, to, controller.signal, () => timedOut, signal);
    } finally {
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
    }
  })();

  if (!signal) {
    inFlight.set(k, request);
    request.then(
      () => inFlight.delete(k),
      () => inFlight.delete(k)
    );
  }
  return request;
}

async function fetchTranslation(
  k: string,
  trimmed: string,
  from: string,
  to: string,
  combined: AbortSignal,
  timedOut: () => boolean,
  callerSignal?: AbortSignal
): Promise<CheckedTranslation> {
  // The engine on the server, when it is there: it orders the phrases,
  // translates them with the same providers and reports what it could not.
  if (engineLink().usable()) {
    try {
      const t = await engineLink().translateChecked(trimmed, from, to, combined);
      const out: CheckedTranslation = t.check.includes("number_mismatch") ? { text: t.text, checkNumbers: true } : { text: t.text };
      remember(k, out);
      return out;
    } catch (err) {
      if ((err as Error)?.name === "AbortError") {
        if (callerSignal?.aborted && !timedOut()) throw err;
        throw new TranslationError("Translation timed out", "timeout");
      }
      if (err instanceof EngineUntranslated) {
        throw err.rateLimited
          ? new TranslationError("Too many requests", "http", 429)
          : new TranslationError(`Translation unavailable (${err.reason})`, "http", 502);
      }
      if (!(err instanceof EngineUnavailable)) throw err;
      // Not reachable: the direct path below (Settings shows the engine state).
    }
  }
  let res: Response;
  try {
    res = await fetch(`${API_BASE}/api/translate`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ text: trimmed, from, to }),
      signal: combined,
    });
  } catch (err) {
    if (callerSignal?.aborted && !timedOut()) throw err; // superseded by the caller — not a failure
    if (timedOut()) throw new TranslationError("Translation timed out", "timeout");
    throw new TranslationError(`Translation network error: ${String(err)}`, "network");
  }
  if (!res.ok) throw new TranslationError(`Translation failed (${res.status})`, "http", res.status);
  let data: { text?: unknown; error?: unknown };
  try {
    data = await res.json();
  } catch {
    throw new TranslationError("Translation response was not JSON", "malformed");
  }
  if (data.error || typeof data.text !== "string" || !data.text.trim()) {
    throw new TranslationError("Translation response had no text", "malformed");
  }
  const out = { text: data.text };
  remember(k, out);
  return out;
}

let capsPromise: Promise<Capabilities> | null = null;
let knownCaps: Capabilities | null = null;

/** The server's capabilities, if they have been fetched (no request is made). */
export function knownCapabilities(): Capabilities | null {
  return knownCaps;
}

export function getCapabilities(): Promise<Capabilities> {
  if (!capsPromise) {
    capsPromise = fetch(`${API_BASE}/api/capabilities`)
      .then((r) => (r.ok ? r.json() : Promise.reject(new Error(String(r.status)))))
      .then((c: Capabilities) => {
        knownCaps = c;
        return c;
      })
      .catch((): Capabilities => ({
        tts: false,
        stt: false,
        translator: "mymemory",
        liveCaptions: false,
      }));
  }
  return capsPromise;
}

/** Warms DNS/TLS to the proxy so the first real request isn't paying for it. */
export function prewarm() {
  fetch(`${API_BASE}/api/capabilities`).catch(() => {});
}

// --- TranslationServiceAdapter ------------------------------------------------

/** One retry, for transient network failures only: a turn can't wait. */
export const TRANSLATE_MAX_ATTEMPTS = 2;
export const TRANSLATE_RETRY_DELAY_MS = 300;

function errorCode(err: unknown): TranslationErrorCode {
  if (err instanceof TranslationError) {
    if (err.reason === "http") return err.status === 429 ? "rate-limited" : "http";
    return err.reason;
  }
  if ((err as Error)?.name === "AbortError") return "cancelled";
  return "network";
}

// Only fast failures are retried. A timeout has already spent the full budget
// and outgoing turns are serialized, so retrying it would hold the whole
// conversation for a second budget.
const retryable = (code: TranslationErrorCode) => code === "network";

const sleep = (ms: number, signal?: AbortSignal) =>
  new Promise<void>((resolve) => {
    const t = setTimeout(resolve, ms);
    signal?.addEventListener("abort", () => {
      clearTimeout(t);
      resolve();
    }, { once: true });
  });

/**
 * Normalized translation for one segment. Never rejects. A failure returns the
 * ORIGINAL text with status "failed" — callers must not present it as a
 * translation (Phase 1 DEF-C02).
 */
export async function translateSegment(req: TranslationRequest): Promise<TranslationResult> {
  const started = Date.now();
  const base = { segmentId: req.segmentId };
  if (req.from.split("-")[0] === req.to.split("-")[0]) {
    return { ...base, status: "passthrough", text: req.text.trim(), attempts: 0, latencyMs: 0 };
  }
  let attempts = 0;
  for (;;) {
    attempts++;
    try {
      const t = await translateChecked(req.text, req.from, req.to, req.signal);
      return { ...base, status: "translated", text: t.text, attempts, latencyMs: Date.now() - started, ...(t.checkNumbers ? { checkNumbers: true } : {}) };
    } catch (err) {
      const code = errorCode(err);
      if (code === "cancelled" || req.signal?.aborted) {
        return { ...base, status: "cancelled", text: req.text, error: { code: "cancelled", message: "cancelled" }, attempts, latencyMs: Date.now() - started };
      }
      if (retryable(code) && attempts < TRANSLATE_MAX_ATTEMPTS) {
        await sleep(TRANSLATE_RETRY_DELAY_MS, req.signal);
        continue; // an abort during the wait surfaces as "cancelled" on the next attempt
      }
      return {
        ...base,
        status: "failed",
        text: req.text,
        error: { code, message: (err as Error)?.message ?? String(err) },
        attempts,
        latencyMs: Date.now() - started,
      };
    }
  }
}
