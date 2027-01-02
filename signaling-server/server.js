// Talktual signaling server + API proxy.
//
// One process serves the WebSocket signaling endpoint and the HTTP proxy for
// translation, TTS and STT, so provider keys never reach the browser.
//
// The module exports a factory (createServer) so tests can build an isolated
// instance with a stubbed `fetch` and explicit config. Running the file
// directly (`node server.js`) loads .env and listens, exactly as before.

const express = require("express");
const fs = require("fs");
const cors = require("cors");
const http = require("http");
const net = require("net");
const proxyAddr = require("proxy-addr");
const { Readable } = require("stream");
const { WebSocketServer } = require("ws");
const multer = require("multer");

// ==========================================
// CONFIG
// ==========================================

function toInt(value, fallback) {
  const n = Number(value);
  return Number.isFinite(n) && value !== undefined && value !== "" ? n : fallback;
}

const VOICE_ID_RE = /^[A-Za-z0-9]{8,64}$/;
const REGISTERS = ["low", "mid", "high"];

/** Returns a catalog object, null when unset, or throws on malformed input (caught by validateEnv). */
function parseVoiceCatalog(raw) {
  if (raw === undefined || raw === "") return null;
  const obj = JSON.parse(raw);
  if (!obj || typeof obj !== "object" || Array.isArray(obj)) throw new Error("not an object");
  const out = {};
  for (const [k, v] of Object.entries(obj)) {
    if (!REGISTERS.includes(k) || typeof v !== "string" || !VOICE_ID_RE.test(v)) throw new Error("bad entry");
    out[k] = v;
  }
  return out;
}

/** Always part of the engine on this server (recognition, native runtime). */
const ENGINE_CREDITS = Object.freeze([
  { kind: "recognition", name: "Streaming Zipformer, English (sherpa-onnx-streaming-zipformer-en-2023-06-26)", licence: "Apache-2.0", credit: "k2-fsa / Next-gen Kaldi" },
  { kind: "library", name: "sherpa-onnx", licence: "Apache-2.0", credit: "k2-fsa / Next-gen Kaldi" },
  { kind: "library", name: "ONNX Runtime", licence: "MIT", credit: "Microsoft" },
]);
/** With the own models: their runtime and the pronunciation program (D-27). */
const OWN_MODEL_LIBRARIES = Object.freeze([
  { kind: "library", name: "candle", licence: "MIT OR Apache-2.0", credit: "Hugging Face" },
  { kind: "program", name: "eSpeak NG (pronunciation, run as a separate program)", licence: "GPL-3.0-or-later", credit: "eSpeak NG contributors" },
]);
const CATALOG_MAX_BYTES = 1024 * 1024;
const CATALOG_MAX_ENTRIES = 512;
const creditText = (v) => typeof v === "string" && v.trim().length > 0 && v.length <= 400 && !/[\u0000-\u001f]/.test(v);

/**
 * The own models' credits from their catalogue (own-models.json), or null
 * if it cannot be read or any entry lacks a licence or credit.
 */
function readCatalogCredits(file, log = () => {}) {
  try {
    const st = fs.statSync(file);
    if (!st.isFile() || st.size > CATALOG_MAX_BYTES) throw new Error("not a file or too large");
    const c = JSON.parse(fs.readFileSync(file, "utf8"));
    if (c === null || typeof c !== "object" || c.version !== 1) throw new Error("unknown catalogue version");
    const translation = Array.isArray(c.translation) ? c.translation : [];
    const voices = Array.isArray(c.voices) ? c.voices : [];
    if (translation.length + voices.length > CATALOG_MAX_ENTRIES) throw new Error("too many entries");
    const items = [];
    const seen = new Set();
    for (const t of translation) {
      if (!t || !creditText(t.licence) || !creditText(t.credit) || !creditText(t.from) || !creditText(t.to)) throw new Error("translation entry without licence or credit");
      const key = `${t.credit}\u0000${t.licence}`;
      if (seen.has(key)) continue; // a group model serves several directions
      seen.add(key);
      items.push({ kind: "translation", name: `${t.from} → ${t.to}`, licence: t.licence, credit: t.credit });
    }
    for (const v of voices) {
      if (!v || !creditText(v.licence) || !creditText(v.credit) || !creditText(v.id) || !creditText(v.lang)) throw new Error("voice entry without licence or credit");
      items.push({ kind: "voice", name: `${v.id} (${v.lang})`, licence: v.licence, credit: v.credit });
    }
    return Object.freeze(items);
  } catch (err) {
    log(`credits: own models catalogue unreadable (${err.message})`);
    return null;
  }
}

function loadConfig(env = process.env) {
  const elevenKey = env.ELEVENLABS_API_KEY || env.VITE_ELEVENLABS_API_KEY;
  return {
    port: env.PORT || 8080,
    // Rooms are shared by QR code, which takes a moment in the real world.
    sessionTimeoutMs: toInt(env.SESSION_TIMEOUT_MS, 10 * 60 * 1000),
    /** VoiceMirror (Phase 3 prototype): accept coarse voice hints on /api/tts. Off by default. */
    voiceMirrorEnabled: env.VOICEMIRROR_ENABLED === "1",
    /** Optional server-owned stock-voice catalog by register: {"low":"id","mid":"id","high":"id"}. */
    voiceCatalog: parseVoiceCatalog(env.VOICEMIRROR_VOICE_CATALOG),
    /** How long a dropped participant's seat is held for them to reconnect. 0 disables resume. */
    resumeGraceMs: toInt(env.RESUME_GRACE_MS, 20_000),
    elevenLabsApiKey: elevenKey,
    elevenLabsKeyFromViteVar: !env.ELEVENLABS_API_KEY && Boolean(env.VITE_ELEVENLABS_API_KEY),
    voiceId: env.ELEVENLABS_VOICE_ID || "21m00Tcm4TlvDq8ikWAM", // Rachel
    // flash_v2_5 is the low-latency multilingual model (~75ms to first byte).
    // multilingual_v2 sounds marginally better but costs roughly a second, which
    // is the difference between a conversation and a walkie-talkie with lag.
    ttsModel: env.ELEVENLABS_TTS_MODEL || "eleven_flash_v2_5",
    sttModel: env.ELEVENLABS_STT_MODEL || "scribe_v1",
    pcmSampleRate: toInt(env.TTS_SAMPLE_RATE, 24000),
    geminiApiKey: env.GEMINI_API_KEY,
    geminiModel: env.GEMINI_MODEL || "gemini-2.5-flash-lite",
    deeplApiKey: env.DEEPL_API_KEY,
    myMemoryEmail: env.MYMEMORY_EMAIL,

    // --- Hardening (Phase 1) ---
    /** Longest text accepted by /api/translate and /api/tts, in characters. */
    maxTextChars: toInt(env.MAX_TEXT_CHARS, 2000),
    /** Largest STT upload, in bytes. A 60s opus push is well under 1 MB. */
    maxUploadBytes: toInt(env.MAX_UPLOAD_BYTES, 10 * 1024 * 1024),
    /** Largest WebSocket frame. SDP offers are a few KB; captions are tiny. */
    maxWsPayloadBytes: toInt(env.MAX_WS_PAYLOAD_BYTES, 64 * 1024),
    /** Upstream provider budgets. Without these a stalled provider hangs the turn. */
    translateTimeoutMs: toInt(env.TRANSLATE_TIMEOUT_MS, 8000),
    /**
     * Phase 8.5 privacy: the translation cache holds source text in memory.
     * Entries expire after this long (default 2 min: absorbs retries and
     * duplicates, nothing more); TRANSLATION_CACHE_MAX=0 disables it.
     */
    translationCacheTtlMs: toInt(env.TRANSLATION_CACHE_TTL_MS, 2 * 60 * 1000),
    translationCacheMax: toInt(env.TRANSLATION_CACHE_MAX, 2000),
    ttsTimeoutMs: toInt(env.TTS_TIMEOUT_MS, 10000),
    sttTimeoutMs: toInt(env.STT_TIMEOUT_MS, 30000),
    /** Comma-separated browser origins allowed to use the API and signaling. Unset = any. */
    allowedOrigins: (env.ALLOWED_ORIGINS || "")
      .split(",")
      .map((s) => s.trim().replace(/\/$/, ""))
      .filter(Boolean),
    /** Per-IP request budget for /api/* per minute. 0 disables the limiter. */
    rateLimitPerMinute: toInt(env.RATE_LIMIT_PER_MINUTE, 0),
    /**
     * Where the Communication Engine bridge listens on this machine
     * (ENGINE_BRIDGE=127.0.0.1:8091). When set, browsers reach it through
     * this server at /engine, and its own requests to /api/* (from loopback)
     * are not rate limited again: it applies the same budget to its clients.
     */
    engineBridge: parseEngineBridge(env.ENGINE_BRIDGE),
    // The own models' catalogue (start.sh sets it when the bridge runs them):
    // its licences and credits are shown on the app's credits page.
    ownModelsCatalog: env.OWN_MODELS_CATALOG || undefined,
    /** Express "trust proxy" setting; set to 1 behind Render/Heroku-style proxies. */
    trustProxy: env.TRUST_PROXY === undefined || env.TRUST_PROXY === "" || env.TRUST_PROXY === "false" ? false : env.TRUST_PROXY === "true" ? true : toInt(env.TRUST_PROXY, env.TRUST_PROXY),
    heartbeatMs: toInt(env.HEARTBEAT_MS, 30000),
    cleanupMs: toInt(env.CLEANUP_MS, 30000),
  };
}

// ==========================================
// CONFIG VALIDATION (Phase 2 / Phase 1 condition: production settings)
// ==========================================
//
// Validates the *raw* environment so typos aren't silently replaced by
// defaults (e.g. RATE_LIMIT_PER_MINUTE="six hundred" would otherwise mean
// "off"). Never prints secret values — only names and presence.
//   errors   → the server refuses to start
//   warnings → printed at boot; with { production: true } the production
//              requirements become errors (used by `npm run check-config -- --production`)

const SECRET_KEYS = ["ELEVENLABS_API_KEY", "VITE_ELEVENLABS_API_KEY", "GEMINI_API_KEY", "DEEPL_API_KEY"];
const TRUST_PROXY_WORDS = new Set(["true", "false", "loopback", "linklocal", "uniquelocal"]);

function validateEnv(env = process.env, { production = false } = {}) {
  const errors = [];
  const warnings = [];
  const prodIssue = (msg) => (production ? errors : warnings).push(msg);

  const intVar = (name, { min = 0 } = {}) => {
    const raw = env[name];
    if (raw === undefined || raw === "") return;
    if (!/^\d+$/.test(String(raw).trim()) || Number(raw) < min) {
      errors.push(`${name} must be a whole number >= ${min} (got a non-numeric or out-of-range value)`);
    }
  };

  if (env.PORT !== undefined && env.PORT !== "" && !/^\d+$/.test(env.PORT)) errors.push("PORT must be a number");
  intVar("RATE_LIMIT_PER_MINUTE");
  intVar("MAX_TEXT_CHARS", { min: 1 });
  intVar("MAX_UPLOAD_BYTES", { min: 1 });
  intVar("MAX_WS_PAYLOAD_BYTES", { min: 1024 });
  intVar("TRANSLATE_TIMEOUT_MS", { min: 100 });
  intVar("TTS_TIMEOUT_MS", { min: 100 });
  intVar("STT_TIMEOUT_MS", { min: 100 });
  intVar("SESSION_TIMEOUT_MS", { min: 1000 });
  intVar("RESUME_GRACE_MS");
  intVar("TTS_SAMPLE_RATE", { min: 8000 });

  // ALLOWED_ORIGINS: each entry must be exactly an origin (scheme://host[:port]).
  const origins = (env.ALLOWED_ORIGINS || "").split(",").map((x) => x.trim()).filter(Boolean);
  for (const o of origins) {
    let ok = false;
    try {
      const u = new URL(o);
      ok = (u.protocol === "https:" || u.protocol === "http:") && u.origin === o.replace(/\/$/, "");
    } catch {
      ok = false;
    }
    if (!ok) errors.push(`ALLOWED_ORIGINS entry "${o}" is not an origin (expected e.g. https://app.example.com — no path, no wildcard)`);
    else if (o.startsWith("http://") && !/^http:\/\/(localhost|127\.0\.0\.1)(:\d+)?\/?$/.test(o)) {
      warnings.push(`ALLOWED_ORIGINS entry "${o}" uses http:// — browsers need https for the microphone outside localhost`);
    }
  }

  if (parseEngineBridge(env.ENGINE_BRIDGE) === null) {
    errors.push("ENGINE_BRIDGE must be a loopback address with a port, e.g. 127.0.0.1:8091");
  }

  const tp = env.TRUST_PROXY;
  if (tp !== undefined && tp !== "") {
    const valid =
      TRUST_PROXY_WORDS.has(tp) ||
      /^\d+$/.test(tp) ||
      tp.split(",").every((part) => /^[0-9a-fA-F:.]+(\/\d{1,3})?$/.test(part.trim()));
    if (!valid) errors.push('TRUST_PROXY must be true/false, a hop count (e.g. 1), "loopback", or IP/CIDR list');
  }

  // Production requirements (values are deployment decisions — never guessed here).
  if (origins.length === 0) prodIssue("ALLOWED_ORIGINS is not set: any website can use this API proxy and its provider quota");
  if (!env.RATE_LIMIT_PER_MINUTE || Number(env.RATE_LIMIT_PER_MINUTE) === 0) {
    prodIssue("RATE_LIMIT_PER_MINUTE is not set: /api/* is not rate limited");
  }
  if (env.RATE_LIMIT_PER_MINUTE && Number(env.RATE_LIMIT_PER_MINUTE) > 0 && !tp) {
    warnings.push("RATE_LIMIT_PER_MINUTE is set but TRUST_PROXY is not: behind a reverse proxy every client shares one bucket");
  }
  if (!env.ELEVENLABS_API_KEY && env.VITE_ELEVENLABS_API_KEY) {
    warnings.push("ElevenLabs key is supplied as VITE_ELEVENLABS_API_KEY; rename it to ELEVENLABS_API_KEY (VITE_* names are for browser bundles)");
  }
  if (env.RESUME_GRACE_MS === "0") warnings.push("RESUME_GRACE_MS=0 disables reconnect: any network blip ends the call");
  if (env.VOICEMIRROR_ENABLED !== undefined && !["0", "1", ""].includes(env.VOICEMIRROR_ENABLED)) {
    errors.push('VOICEMIRROR_ENABLED must be "1" or "0"');
  }
  try {
    parseVoiceCatalog(env.VOICEMIRROR_VOICE_CATALOG);
  } catch {
    errors.push('VOICEMIRROR_VOICE_CATALOG must be JSON like {"low":"<voiceId>","mid":"<voiceId>","high":"<voiceId>"}');
  }
  if (env.VOICEMIRROR_VOICE_CATALOG && env.VOICEMIRROR_ENABLED !== "1") {
    warnings.push("VOICEMIRROR_VOICE_CATALOG is set but VOICEMIRROR_ENABLED is not 1: the catalog is unused");
  }

  const secrets = Object.fromEntries(SECRET_KEYS.map((k) => [k, Boolean(env[k])]));
  return { errors, warnings, secretsPresent: secrets };
}

const LANGUAGE_NAMES = {
  en: "English",
  es: "Spanish",
  de: "German",
  fa: "Persian (Farsi)",
  hu: "Hungarian",
  fr: "French",
  it: "Italian",
  pt: "Portuguese",
  hi: "Hindi",
  te: "Telugu",
  ta: "Tamil",
  ja: "Japanese",
  ko: "Korean",
  zh: "Chinese",
  ar: "Arabic",
  ru: "Russian",
  nl: "Dutch",
  pl: "Polish",
  tr: "Turkish",
  uk: "Ukrainian",
  he: "Hebrew",
  id: "Indonesian",
  vi: "Vietnamese",
  th: "Thai",
  sv: "Swedish",
  da: "Danish",
  no: "Norwegian",
  fi: "Finnish",
  cs: "Czech",
  el: "Greek",
  ro: "Romanian",
};

const iso2 = (lang) => String(lang || "").split("-")[0].toLowerCase();
/** Browsers reach the engine bridge here (WebSocket). */
const ENGINE_PATH = "/engine";

/** ENGINE_BRIDGE: a loopback host:port, or "" (off). Anything else is refused at startup (config check). */
function parseEngineBridge(v) {
  if (!v) return "";
  const m = /^(127\.0\.0\.1|localhost|\[::1\]):(\d{1,5})$/.exec(String(v).trim());
  return m && Number(m[2]) > 0 && Number(m[2]) < 65536 ? `${m[1]}:${m[2]}` : null;
}

/** A request from the engine bridge on this machine: loopback socket, not forwarded by a proxy. */
const LOOPBACK = new Set(["127.0.0.1", "::1", "::ffff:127.0.0.1"]);
const isEngineBridge = (req) => LOOPBACK.has(req.socket?.remoteAddress) && !req.headers["x-forwarded-for"];
const isSupportedLanguage = (lang) => typeof lang === "string" && Object.hasOwn(LANGUAGE_NAMES, iso2(lang));
const languageName = (lang) => LANGUAGE_NAMES[iso2(lang)] || iso2(lang);

/** Session ids are room codes: 4-12 uppercase alphanumerics, optionally with the lobby suffix. */
const SESSION_ID_RE = /^[A-Z0-9]{4,12}(_signal)?$/;
/** Only these signaling types are forwarded to the other peer. */
const RELAY_TYPES = new Set(["offer", "answer", "ice", "app"]);

function defaultLog(...args) {
  console.log(new Date().toISOString(), ...args);
}

// ==========================================
// FACTORY
// ==========================================

function createServer(overrides = {}) {
  const { fetch: fetchOverride, log: logOverride, ...configOverrides } = overrides;
  const cfg = { ...loadConfig(), ...configOverrides };
  const fetchImpl = fetchOverride || globalThis.fetch;
  const log = logOverride || defaultLog;

  function activeTranslator() {
    if (cfg.geminiApiKey) return "gemini";
    if (cfg.deeplApiKey) return "deepl";
    return "mymemory";
  }

  const originAllowed = (origin) =>
    cfg.allowedOrigins.length === 0 || (typeof origin === "string" && cfg.allowedOrigins.includes(origin));

  const app = express();
  app.disable("x-powered-by");
  app.set("trust proxy", cfg.trustProxy);

  app.use((_req, res, next) => {
    res.set("X-Content-Type-Options", "nosniff");
    res.set("Referrer-Policy", "no-referrer");
    next();
  });

  app.use(
    cors({
      origin: cfg.allowedOrigins.length ? (origin, cb) => cb(null, !origin || originAllowed(origin)) : "*",
      exposedHeaders: ["X-Audio-Format", "X-Sample-Rate", "X-Latency-Ms", "X-Provider"],
    })
  );

  // Browsers always send Origin on cross-origin POSTs; when an allowlist is
  // configured, refuse API use from other sites outright (CORS alone only
  // stops the page from *reading* the response, not the spend).
  app.use("/api", (req, res, next) => {
    const origin = req.get("origin");
    if (origin && !originAllowed(origin)) return res.status(403).json({ error: "origin_not_allowed" });
    next();
  });

  // --- Optional per-IP rate limiter for the paid provider endpoints ---------
  const buckets = new Map();
  if (cfg.rateLimitPerMinute > 0) {
    app.use("/api", (req, res, next) => {
      if (req.method === "OPTIONS" || req.path === "/capabilities") return next();
      if (cfg.engineBridge && isEngineBridge(req)) return next();
      const now = Date.now();
      const key = req.ip || "unknown";
      let b = buckets.get(key);
      if (!b || now >= b.resetAt) {
        b = { count: 0, resetAt: now + 60_000 };
        buckets.set(key, b);
      }
      b.count++;
      if (b.count > cfg.rateLimitPerMinute) {
        res.set("Retry-After", String(Math.ceil((b.resetAt - now) / 1000)));
        return res.status(429).json({ error: "rate_limited" });
      }
      next();
    });
  }

  app.use(express.json({ limit: "64kb" }));

  const upload = multer({ limits: { fileSize: cfg.maxUploadBytes, files: 1, fields: 4 } });

  // ==========================================
  // CAPABILITIES
  // ==========================================

  app.get("/api/capabilities", (_req, res) => {
    const translator = activeTranslator();
    res.json({
      tts: Boolean(cfg.elevenLabsApiKey),
      stt: Boolean(cfg.elevenLabsApiKey),
      translator,
      // MyMemory allows 5k characters a day without an email. Translating
      // interim text would burn through that in one conversation, so live
      // captions are only offered when a real provider is configured.
      liveCaptions: translator !== "mymemory",
      voiceHints: cfg.voiceMirrorEnabled,
      // The Communication Engine is reachable at /engine on this server.
      engine: Boolean(cfg.engineBridge),
    });
  });

  // ==========================================
  // CREDITS
  // ==========================================
  // What the engine runs on this server, with licences and authors
  // (attribution is a licence condition for the CC-BY voices).
  let ownCredits;
  app.get("/api/credits", (_req, res) => {
    const items = [];
    let incomplete = false;
    if (cfg.engineBridge) items.push(...ENGINE_CREDITS);
    if (cfg.ownModelsCatalog) {
      if (ownCredits === undefined) ownCredits = readCatalogCredits(cfg.ownModelsCatalog, log);
      if (ownCredits) items.push(...ownCredits, ...OWN_MODEL_LIBRARIES);
      else incomplete = true; // never a partial list passed off as complete
    }
    res.json({ items, ...(incomplete ? { incomplete: true } : {}) });
  });

  app.get("/health", (_req, res) => res.json({ ok: true }));

  // ==========================================
  // TRANSLATION
  // ==========================================

  // Bounded in size AND time. Insertion order is time order, so expired
  // entries are always at the front.
  const translationCache = new Map();

  function cacheSweep(now) {
    for (const [k, v] of translationCache) {
      if (now - v.at < cfg.translationCacheTtlMs) break;
      translationCache.delete(k);
    }
  }

  function cacheGet(key) {
    if (cfg.translationCacheMax <= 0) return undefined;
    cacheSweep(Date.now());
    return translationCache.get(key);
  }

  function cacheSet(key, text, provider) {
    if (cfg.translationCacheMax <= 0 || cfg.translationCacheTtlMs <= 0) return;
    cacheSweep(Date.now());
    translationCache.delete(key);
    while (translationCache.size >= cfg.translationCacheMax) {
      translationCache.delete(translationCache.keys().next().value);
    }
    translationCache.set(key, { text, provider, at: Date.now() });
  }

  /** Provider errors are logged by kind/status only — upstream bodies could echo the user's text. */
  function errKind(err) {
    if (err?.name === "TimeoutError" || err?.name === "AbortError") return "timeout";
    const m = /^(\w+) (\d{3})/.exec(String(err?.message || ""));
    return m ? `${m[1]} ${m[2]}` : "error";
  }

  const timeoutSignal = (ms) => AbortSignal.timeout(ms);

  async function translateWithGemini(text, from, to) {
    const body = {
      contents: [
        {
          role: "user",
          parts: [
            {
              text:
                `Translate the ${languageName(from)} text below into ${languageName(to)}.\n` +
                `It is one turn of a live spoken conversation, so keep it colloquial and keep the speaker's tone.\n` +
                `Reply with the translation only — no quotes, no notes, no alternatives.\n\n` +
                text,
            },
          ],
        },
      ],
      generationConfig: { temperature: 0, maxOutputTokens: 512 },
    };
    // Thinking adds latency we cannot afford on a per-utterance path.
    if (cfg.geminiModel.includes("2.5")) {
      body.generationConfig.thinkingConfig = { thinkingBudget: 0 };
    }

    const res = await fetchImpl(
      `https://generativelanguage.googleapis.com/v1beta/models/${cfg.geminiModel}:generateContent`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json", "x-goog-api-key": cfg.geminiApiKey },
        body: JSON.stringify(body),
        signal: timeoutSignal(cfg.translateTimeoutMs),
      }
    );

    if (!res.ok) throw new Error(`Gemini ${res.status}: ${(await res.text()).slice(0, 200)}`);
    const data = await res.json();
    const out = data?.candidates?.[0]?.content?.parts?.map((p) => p.text).join("").trim();
    if (!out) throw new Error("Gemini returned no translation");
    return out;
  }

  async function translateWithDeepL(text, from, to) {
    const host = cfg.deeplApiKey.endsWith(":fx") ? "api-free.deepl.com" : "api.deepl.com";
    const res = await fetchImpl(`https://${host}/v2/translate`, {
      method: "POST",
      headers: {
        Authorization: `DeepL-Auth-Key ${cfg.deeplApiKey}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        text: [text],
        source_lang: iso2(from).toUpperCase(),
        target_lang: iso2(to).toUpperCase(),
      }),
      signal: timeoutSignal(cfg.translateTimeoutMs),
    });
    if (!res.ok) throw new Error(`DeepL ${res.status}: ${(await res.text()).slice(0, 200)}`);
    const data = await res.json();
    const out = data?.translations?.[0]?.text;
    if (!out) throw new Error("DeepL returned no translation");
    return out;
  }

  async function translateWithMyMemory(text, from, to) {
    const params = new URLSearchParams({ q: text, langpair: `${iso2(from)}|${iso2(to)}` });
    if (cfg.myMemoryEmail) params.set("de", cfg.myMemoryEmail);

    const res = await fetchImpl(`https://api.mymemory.translated.net/get?${params}`, {
      signal: timeoutSignal(cfg.translateTimeoutMs),
    });
    if (!res.ok) throw new Error(`MyMemory ${res.status}`);
    const data = await res.json();
    if (Number(data?.responseStatus) !== 200) throw new Error(data?.responseDetails || "MyMemory failed");
    const out = data?.responseData?.translatedText;
    if (typeof out !== "string" || !out.trim()) throw new Error("MyMemory returned no translation");
    return out;
  }

  function validateText(text, res) {
    if (typeof text !== "string" || !text.trim()) {
      res.status(400).json({ error: "Missing text" });
      return false;
    }
    if (text.length > cfg.maxTextChars) {
      res.status(413).json({ error: "text_too_long", maxChars: cfg.maxTextChars });
      return false;
    }
    return true;
  }

  app.post("/api/translate", async (req, res) => {
    const { text, from, to } = req.body || {};
    if (!validateText(text, res)) return;
    if (!to) return res.status(400).json({ error: "Missing target language" });
    if (!isSupportedLanguage(to) || !isSupportedLanguage(from)) {
      return res.status(400).json({ error: "unsupported_language" });
    }

    if (iso2(from) === iso2(to)) return res.json({ text, provider: "passthrough" });

    const key = `${iso2(from)}>${iso2(to)}:${text}`;
    const hit = cacheGet(key);
    if (hit) {
      // Not advertised as a cache hit: that would tell any caller that
      // someone else recently translated the same words.
      res.set("X-Provider", hit.provider);
      return res.json({ text: hit.text, provider: hit.provider });
    }

    const started = Date.now();
    const provider = activeTranslator();

    try {
      let translated;
      if (provider === "gemini") translated = await translateWithGemini(text, from, to);
      else if (provider === "deepl") translated = await translateWithDeepL(text, from, to);
      else translated = await translateWithMyMemory(text, from, to);

      cacheSet(key, translated, provider);
      const ms = Date.now() - started;
      res.set("X-Latency-Ms", String(ms));
      res.set("X-Provider", provider);
      log(`translate ${iso2(from)}>${iso2(to)} via ${provider} ${ms}ms`);
      res.json({ text: translated, provider, latencyMs: ms });
    } catch (err) {
      log("translate failed via", provider, "-", errKind(err));
      // Try the keyless provider before giving up, unless that's what just failed.
      if (provider !== "mymemory") {
        try {
          const translated = await translateWithMyMemory(text, from, to);
          cacheSet(key, translated, "mymemory");
          res.set("X-Provider", "mymemory");
          return res.json({ text: translated, provider: "mymemory", degraded: true });
        } catch (fallbackErr) {
          log("mymemory fallback failed:", errKind(fallbackErr));
        }
      }
      // Fail explicitly. The client decides how to keep the call alive (it
      // sends the original text, clearly marked as untranslated); the server
      // must not dress source text up as a successful translation.
      const timedOut = err?.name === "TimeoutError" || err?.name === "AbortError";
      res.status(timedOut ? 504 : 502).json({ error: timedOut ? "translation_timeout" : "translation_failed" });
    }
  });

  // ==========================================
  // TEXT TO SPEECH (streamed)
  // ==========================================

  /** Validates the optional VoiceMirror hint. Returns null when absent/disabled; throws on malformed input. */
  function voiceHint(raw) {
    if (raw === undefined || raw === null || !cfg.voiceMirrorEnabled) return null;
    if (typeof raw !== "object" || Array.isArray(raw)) throw new Error("bad voice hint");
    const { register, speed } = raw;
    if (!REGISTERS.includes(register)) throw new Error("bad register");
    if (typeof speed !== "number" || !Number.isFinite(speed) || speed < 0.8 || speed > 1.2) throw new Error("bad speed");
    if (Object.keys(raw).some((k) => k !== "register" && k !== "speed")) throw new Error("unexpected field");
    return { register, speed: Math.round(speed * 100) / 100 };
  }

  async function requestElevenTts(text, lang, outputFormat, signal, hint = null) {
    const params = new URLSearchParams({
      optimize_streaming_latency: "3",
      output_format: outputFormat,
    });

    const body = {
      text,
      model_id: cfg.ttsModel,
      voice_settings: { stability: 0.4, similarity_boost: 0.75, speed: hint ? hint.speed : 1.0 },
    };
    // flash/turbo v2.5 accept an explicit language, which stops the model from
    // guessing wrong on short utterances.
    if (/flash|turbo/.test(cfg.ttsModel) && isSupportedLanguage(lang)) body.language_code = iso2(lang);

    // The voice id always comes from server config, never from the client.
    const voiceId = (hint && cfg.voiceCatalog && cfg.voiceCatalog[hint.register]) || cfg.voiceId;
    return fetchImpl(`https://api.elevenlabs.io/v1/text-to-speech/${voiceId}/stream?${params}`, {
      method: "POST",
      headers: {
        Accept: "*/*",
        "Content-Type": "application/json",
        "xi-api-key": cfg.elevenLabsApiKey,
      },
      body: JSON.stringify(body),
      signal,
    });
  }

  app.post("/api/tts", async (req, res) => {
    const { text, lang } = req.body || {};
    if (!validateText(text, res)) return;
    let hint;
    try {
      hint = voiceHint(req.body?.voice);
    } catch {
      return res.status(400).json({ error: "invalid_voice_hint" });
    }
    if (!cfg.elevenLabsApiKey) {
      return res.status(503).json({ error: "No ElevenLabs key configured", fallback: "browser" });
    }

    const started = Date.now();
    // Cancels the upstream request if the browser goes away (barge-in) or the
    // provider never answers. The timeout only covers time-to-headers.
    const upstreamAbort = new AbortController();
    const headerTimer = setTimeout(() => upstreamAbort.abort(new Error("TTS upstream timeout")), cfg.ttsTimeoutMs);
    res.on("close", () => upstreamAbort.abort());

    try {
      // Raw PCM lets the browser start playing on the first chunk without having
      // to parse a container. Not every account tier allows every PCM rate, so
      // fall back to MP3 if the format is rejected.
      let upstream = await requestElevenTts(text, lang, `pcm_${cfg.pcmSampleRate}`, upstreamAbort.signal, hint);
      let format = "pcm";

      if (!upstream.ok && upstream.status >= 400 && upstream.status < 500) {
        await upstream.text().catch(() => ""); // drain; the body is not logged (it could echo the text)
        log(`TTS pcm rejected (${upstream.status}), retrying as mp3`);
        upstream = await requestElevenTts(text, lang, "mp3_44100_128", upstreamAbort.signal, hint);
        format = "mp3";
      }
      clearTimeout(headerTimer);

      if (!upstream.ok || !upstream.body) {
        await upstream.text().catch(() => "");
        log("ElevenLabs TTS error:", upstream.status);
        return res.status(502).json({ error: "TTS failed", fallback: "browser" });
      }

      res.set("X-Audio-Format", format);
      res.set("X-Latency-Ms", String(Date.now() - started));
      if (format === "pcm") {
        res.set("Content-Type", "audio/pcm");
        res.set("X-Sample-Rate", String(cfg.pcmSampleRate));
      } else {
        res.set("Content-Type", "audio/mpeg");
      }
      res.set("Cache-Control", "no-store");

      const stream = Readable.fromWeb(upstream.body);
      stream.on("error", (err) => {
        log("TTS stream error:", errKind(err));
        res.destroy(err);
      });
      res.on("close", () => stream.destroy());
      stream.pipe(res);
    } catch (err) {
      clearTimeout(headerTimer);
      log("TTS proxy error:", errKind(err));
      if (!res.headersSent && !res.destroyed) {
        res.status(504).json({ error: "TTS proxy error", fallback: "browser" });
      }
    }
  });

  // ==========================================
  // SPEECH TO TEXT (fallback path for browsers without Web Speech)
  // ==========================================

  app.post("/api/stt", upload.single("file"), async (req, res) => {
    if (!req.file) return res.status(400).json({ error: "Missing audio file" });
    if (!cfg.elevenLabsApiKey) return res.status(503).json({ error: "No ElevenLabs key configured" });

    const started = Date.now();

    try {
      const form = new FormData();
      const mimetype = /^audio\/[\w.+-]+(;.*)?$/.test(req.file.mimetype || "") ? req.file.mimetype : "audio/webm";
      const blob = new Blob([req.file.buffer], { type: mimetype });
      form.append("file", blob, "push.webm");
      form.append("model_id", cfg.sttModel);
      // A language hint measurably improves accuracy on short utterances.
      const hint = req.body?.language_code;
      if (isSupportedLanguage(hint)) form.append("language_code", iso2(hint));

      const upstream = await fetchImpl("https://api.elevenlabs.io/v1/speech-to-text", {
        method: "POST",
        headers: { "xi-api-key": cfg.elevenLabsApiKey },
        body: form,
        signal: timeoutSignal(cfg.sttTimeoutMs),
      });

      if (!upstream.ok) {
        await upstream.text().catch(() => "");
        log("ElevenLabs STT error:", upstream.status);
        return res.status(502).json({ error: "Transcription failed" });
      }

      const data = await upstream.json();
      const ms = Date.now() - started;
      log(`stt ${req.file.size}B ${ms}ms`);
      res.set("X-Latency-Ms", String(ms));
      // Only the transcript is needed; don't forward provider internals.
      res.json({ text: typeof data?.text === "string" ? data.text : "", language_code: data?.language_code });
    } catch (err) {
      log("STT proxy error:", errKind(err));
      res.status(502).json({ error: "STT proxy error" });
    }
  });

  // Consistent JSON errors. Express's default handler renders an HTML page
  // with a stack trace (and absolute file paths) outside production.
  // eslint-disable-next-line no-unused-vars
  app.use((err, _req, res, _next) => {
    if (res.headersSent) return;
    if (err?.type === "entity.parse.failed") return res.status(400).json({ error: "invalid_json" });
    if (err?.type === "entity.too.large") return res.status(413).json({ error: "payload_too_large" });
    if (err?.code === "LIMIT_FILE_SIZE") return res.status(413).json({ error: "file_too_large" });
    if (err instanceof multer.MulterError) return res.status(400).json({ error: "invalid_upload" });
    log("unhandled request error:", err?.message);
    res.status(500).json({ error: "internal_error" });
  });

  // ==========================================
  // WEBSOCKET SIGNALING
  // ==========================================

  const server = http.createServer(app);
  const wss = new WebSocketServer({
    noServer: true,
    maxPayload: cfg.maxWsPayloadBytes,
    verifyClient: (info) => originAllowed(info.origin || info.req.headers.origin),
  });
  server.on("upgrade", (req, socket, head) => {
    const path = (req.url || "/").split("?")[0];
    if (path === ENGINE_PATH) return proxyEngine(req, socket, head);
    wss.handleUpgrade(req, socket, head, (ws) => wss.emit("connection", ws, req));
  });

  /**
   * /engine: a byte-for-byte pass-through to the engine bridge on this
   * machine. The bridge checks the Origin itself (its --allow-origin list);
   * this server adds the client's address for the bridge's rate limit.
   */
  function proxyEngine(req, socket, head) {
    const origin = req.headers.origin;
    // Browsers always send Origin on a WebSocket. With an allowlist, a client
    // without one (a script) is refused: the engine is for this app's pages.
    if (!cfg.engineBridge || !originAllowed(origin)) {
      socket.end("HTTP/1.1 " + (cfg.engineBridge ? "403 Forbidden" : "404 Not Found") + "\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
      return;
    }
    const [host, port] = [cfg.engineBridge.slice(0, cfg.engineBridge.lastIndexOf(":")).replace(/^\[|\]$/g, ""), Number(cfg.engineBridge.slice(cfg.engineBridge.lastIndexOf(":") + 1))];
    const upstream = net.connect({ host, port }, () => {
      const lines = [`GET / HTTP/1.1`];
      for (let i = 0; i < req.rawHeaders.length; i += 2) {
        const k = req.rawHeaders[i];
        if (k.toLowerCase() === "x-forwarded-for") continue;
        lines.push(`${k}: ${req.rawHeaders[i + 1]}`);
      }
      // One address, from this server's view (req.ip honours TRUST_PROXY).
      let client = req.socket.remoteAddress || "";
      try {
        client = proxyAddr(req, app.get("trust proxy fn"));
      } catch {
        /* keep the socket address */
      }
      lines.push(`X-Forwarded-For: ${client}`);
      upstream.write(lines.join("\r\n") + "\r\n\r\n");
      if (head && head.length) upstream.write(head);
      socket.pipe(upstream).pipe(socket);
    });
    const close = () => {
      socket.destroy();
      upstream.destroy();
    };
    upstream.on("error", () => {
      if (!socket.destroyed) socket.end("HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
      upstream.destroy();
    });
    upstream.setTimeout(0);
    socket.on("error", close);
    socket.on("close", () => upstream.destroy());
    upstream.on("close", () => socket.destroy());
  }

  // sessionId -> Session. A session has up to two *seats*. A seat survives an
  // unexpected socket drop for `resumeGraceMs` and can be reclaimed with its
  // resume token; an intentional `leave` frees it at once.
  //   seat = { ws: WebSocket|null, token, role: "offerer"|"answerer", awayTimer }
  const sessions = new Map();

  const crypto = require("crypto");
  const newToken = () => crypto.randomBytes(16).toString("base64url");
  const isLobby = (id) => id.endsWith("_signal");

  function newSession() {
    return {
      seats: [],
      createdAt: Date.now(),
      /** Sockets currently connected (Phase 1 shape, still used by callers/tests). */
      get peers() {
        return this.seats.filter((s) => s.ws).map((s) => s.ws);
      },
    };
  }

  const sendJson = (ws, payload) => {
    if (ws && ws.readyState === 1) ws.send(JSON.stringify(payload));
  };

  const others = (session, seat) => session.seats.filter((s) => s !== seat && s.ws);

  function freeSeat(id, session, seat, notify = true) {
    clearTimeout(seat.awayTimer);
    session.seats = session.seats.filter((s) => s !== seat);
    if (seat.ws) {
      seat.ws.sessionId = null;
      seat.ws.seat = null;
    }
    if (session.seats.length === 0 || session.seats.every((s) => !s.ws)) {
      session.seats.forEach((s) => clearTimeout(s.awayTimer));
      sessions.delete(id);
      log("session emptied and removed");
      return;
    }
    if (notify) others(session, seat).forEach((s) => sendJson(s.ws, { type: "peer-left" }));
  }

  function seatSocket(id, session, seat, ws) {
    seat.ws = ws;
    ws.sessionId = id;
    ws.seat = seat;
  }

  function handleJoin(ws, msg) {
    if (ws.sessionId) {
      sendJson(ws, { type: "error", code: "already_joined", message: "Already in a session" });
      return;
    }
    if (typeof msg.sessionId !== "string" || !SESSION_ID_RE.test(msg.sessionId)) {
      sendJson(ws, { type: "error", code: "invalid_session", message: "Invalid session id" });
      return;
    }
    const id = msg.sessionId;
    let session = sessions.get(id);

    // --- Resume a held seat -------------------------------------------------
    if (msg.resumeToken !== undefined) {
      const seat =
        typeof msg.resumeToken === "string" && session
          ? session.seats.find((s) => s.token === msg.resumeToken)
          : null;
      if (!seat || (seat.ws && seat.ws.readyState === 1)) {
        sendJson(ws, { type: "error", code: "resume_failed", message: "That call is no longer available" });
        return;
      }
      clearTimeout(seat.awayTimer);
      seat.awayTimer = null;
      seatSocket(id, session, seat, ws);
      log("seat resumed");
      sendJson(ws, { type: "role", role: seat.role });
      sendJson(ws, { type: "joined", role: seat.role, resumeToken: seat.token, resumed: true });
      const rest = others(session, seat);
      rest.forEach((s) => sendJson(s.ws, { type: "peer-back" }));
      if (rest.length === 1) {
        [seat, ...rest].forEach((s) => sendJson(s.ws, { type: "ready", resumed: true }));
      }
      return;
    }

    // --- Fresh join ---------------------------------------------------------
    if (!session) {
      session = newSession();
      sessions.set(id, session);
    }
    // Sockets that died without a close event (no timer running) are ghosts.
    session.seats = session.seats.filter((s) => (s.ws && s.ws.readyState === 1) || s.awayTimer);

    if (session.seats.length >= 2) {
      sendJson(ws, { type: "error", code: "session_full", message: "Session full" });
      return;
    }
    const taken = new Set(session.seats.map((s) => s.role));
    const role = taken.has("offerer") ? "answerer" : "offerer";
    const seat = { ws: null, token: newToken(), role, awayTimer: null };
    session.seats.push(seat);
    seatSocket(id, session, seat, ws);
    log("joined session seats:", session.seats.length);

    sendJson(ws, { type: "role", role });
    sendJson(ws, { type: "joined", role, resumeToken: seat.token });

    if (session.seats.length === 2 && session.seats.every((s) => s.ws)) {
      session.seats.forEach((s) => sendJson(s.ws, { type: "ready" }));
    }
  }

  wss.on("connection", (ws) => {
    ws.isAlive = true;
    ws.sessionId = null;
    ws.seat = null;
    ws.on("pong", () => {
      ws.isAlive = true;
    });
    // Without a listener, a protocol error (invalid UTF-8, oversized frame,
    // bad opcode) is an unhandled 'error' event and takes the whole process —
    // and every call on it — down. ws already closes the socket for us.
    ws.on("error", (err) => log("ws client error:", err.code || err.message));

    ws.on("message", (raw, isBinary) => {
      if (isBinary) return;
      let msg;
      try {
        msg = JSON.parse(raw);
      } catch {
        return;
      }
      if (!msg || typeof msg !== "object" || typeof msg.type !== "string") return;

      if (msg.type === "join") return handleJoin(ws, msg);

      const session = ws.sessionId ? sessions.get(ws.sessionId) : null;
      const seat = ws.seat;
      if (!session || !seat || !session.seats.includes(seat) || seat.ws !== ws) return;

      if (msg.type === "leave") {
        // Intentional: free the seat now so the other side learns immediately.
        freeSeat(ws.sessionId, session, seat);
        return;
      }

      if (!RELAY_TYPES.has(msg.type)) return;

      // Relay signaling (and any app messages sent before the data channel opens)
      // to the other peer in the session.
      //
      // Re-serialize rather than forwarding `raw`: ws hands us a Buffer, and
      // sending a Buffer produces a *binary* frame. The browser then surfaces it
      // as a Blob, JSON.parse throws, and every relayed message — offers,
      // answers, ICE candidates — is silently swallowed.
      const text = JSON.stringify(msg);
      others(session, seat).forEach((s) => {
        if (s.ws.readyState === 1) s.ws.send(text);
      });
    });

    ws.on("close", () => {
      const id = ws.sessionId;
      const session = id ? sessions.get(id) : null;
      const seat = ws.seat;
      if (!session || !seat || seat.ws !== ws || !session.seats.includes(seat)) return;
      const remaining = others(session, seat);
      // Lobbies don't resume, and with nobody left there's nobody to resume to.
      if (isLobby(id) || remaining.length === 0 || cfg.resumeGraceMs <= 0) {
        freeSeat(id, session, seat);
        return;
      }
      // Unexpected drop: hold the seat so the same user can come back.
      seat.ws = null;
      ws.sessionId = null;
      ws.seat = null;
      remaining.forEach((s) => sendJson(s.ws, { type: "peer-away" }));
      seat.awayTimer = setTimeout(() => {
        seat.awayTimer = null;
        if (sessions.get(id) === session && session.seats.includes(seat) && !seat.ws) {
          log("held seat expired");
          freeSeat(id, session, seat);
        }
      }, cfg.resumeGraceMs);
      seat.awayTimer.unref?.();
    });
  });

  const heartbeat = setInterval(() => {
    wss.clients.forEach((ws) => {
      if (!ws.isAlive) return ws.terminate();
      ws.isAlive = false;
      ws.ping();
    });
  }, cfg.heartbeatMs);

  const cleanup = setInterval(() => {
    const now = Date.now();
    for (const [id, session] of sessions.entries()) {
      if (session.seats.length < 2 && now - session.createdAt > cfg.sessionTimeoutMs) {
        session.seats.forEach((seat) => {
          clearTimeout(seat.awayTimer);
          sendJson(seat.ws, { type: "expired" });
          if (seat.ws) {
            seat.ws.sessionId = null;
            seat.ws.seat = null;
          }
        });
        sessions.delete(id);
        log("session expired");
      }
    }
    for (const [ip, b] of buckets) if (now >= b.resetAt) buckets.delete(ip);
  }, cfg.cleanupMs);
  heartbeat.unref?.();
  cleanup.unref?.();

  function close() {
    clearInterval(heartbeat);
    clearInterval(cleanup);
    for (const session of sessions.values()) session.seats.forEach((seat) => clearTimeout(seat.awayTimer));
    wss.clients.forEach((ws) => ws.terminate());
    return new Promise((resolve) => {
      wss.close(() => server.close(() => resolve()));
      server.closeAllConnections?.();
    });
  }

  return { app, server, wss, sessions, config: cfg, activeTranslator, close };
}

module.exports = { createServer, loadConfig, validateEnv, readCatalogCredits, LANGUAGE_NAMES, SESSION_ID_RE };

if (require.main === module) {
  require("dotenv").config({ quiet: true });
  // Only malformed values block startup. Missing production settings are
  // warnings here (refusing to start could take a live deployment down);
  // enforce them as a deploy gate with `npm run check-config -- --production`.
  const check = validateEnv(process.env);
  if (check.errors.length) {
    defaultLog("Refusing to start — invalid configuration:");
    check.errors.forEach((e) => defaultLog(`  ERROR: ${e}`));
    process.exit(1);
  }
  const { server, config, activeTranslator } = createServer();
  server.listen(config.port, () => {
    defaultLog(`Talktual signaling + API proxy on :${config.port}`);
    defaultLog(`  translator: ${activeTranslator()}`);
    defaultLog(`  elevenlabs: ${config.elevenLabsApiKey ? `configured (${config.ttsModel})` : "NOT configured"}`);
    check.warnings.forEach((w) => defaultLog(`  WARNING: ${w}`));
  });
}
