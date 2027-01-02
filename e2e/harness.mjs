// Shared E2E harness: builds the frontend against an in-process server whose
// provider calls are stubbed, serves it with `vite preview`, and opens Chromium
// contexts with scripted speech recognition and recorded speech synthesis.
// No live provider calls are made.

import { spawn, spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const require = createRequire(import.meta.url);
export const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

export async function loadChromium() {
  try {
    return require('playwright').chromium;
  } catch {
    return (await import('playwright')).chromium;
  }
}

/** Fake translation (MyMemory wire format) and Scribe STT. */
export function makeFakeFetch({ dict = {}, providerCalls = [], sttText = 'hello there', ttsPcmMs = 0 } = {}) {
  return async (url, init) => {
    const u = new URL(String(url));
    if (u.hostname === 'api.elevenlabs.io' && u.pathname === '/v1/speech-to-text') {
      providerCalls.push({ kind: 'stt' });
      return new Response(JSON.stringify({ text: sttText, language_code: 'en' }), { status: 200 });
    }
    if (u.hostname === 'api.elevenlabs.io') {
      providerCalls.push({ kind: 'tts', format: u.searchParams.get('output_format') });
      // A quiet constant level stands in for the voice (24 kHz PCM16).
      if (ttsPcmMs > 0 && u.searchParams.get('output_format') === 'pcm_24000') {
        const pcm = new Int16Array(24 * ttsPcmMs).fill(800);
        return new Response(new Uint8Array(pcm.buffer), { status: 200 });
      }
      return new Response('tts disabled in e2e', { status: 500 });
    }
    const q = u.searchParams.get('q');
    const pair = u.searchParams.get('langpair');
    providerCalls.push({ kind: 'translate', pair, q });
    if (q === 'fail me') return new Response(JSON.stringify({ responseStatus: 500, responseDetails: 'boom' }), { status: 200 });
    const t = dict[pair]?.[q];
    return new Response(
      JSON.stringify({ responseStatus: 200, responseData: { translatedText: t ?? `[${pair}] ${q}` } }),
      { status: 200 }
    );
  };
}

/**
 * Browser fakes. `opts.noWebSpeech` removes the Web Speech API to exercise the
 * server-STT path. Speech synthesis records `{text, lang, t}` (t = Date.now()).
 */
export function initScript(opts = {}) {
  // Track this page's WebSockets so a test can cut *this* peer's connection.
  const NativeWS = window.WebSocket;
  window.__sockets = [];
  window.WebSocket = class extends NativeWS {
    constructor(...args) {
      super(...args);
      window.__sockets.push(this);
      // Audio frames a page received from the engine (binary messages).
      this.addEventListener('message', (e) => {
        if (typeof e.data !== 'string') window.__binaryFrames = (window.__binaryFrames || 0) + 1;
      });
    }
  };
  window.__dropSockets = () => window.__sockets.forEach((s) => s.readyState <= 1 && s.close(4000, 'test drop'));
  window.__sr = [];
  window.__srLog = [];
  if (opts.noWebSpeech) {
    delete window.webkitSpeechRecognition;
    delete window.SpeechRecognition;
  } else {
    class FakeSR {
      constructor() {
        window.__sr.push(this);
        this.running = false;
      }
      start() {
        if (this.running) throw new DOMException('already started', 'InvalidStateError');
        this.running = true;
        window.__srLog.push({ ev: 'start', t: Date.now() });
      }
      stop() {
        if (!this.running) return;
        this.running = false;
        window.__srLog.push({ ev: 'stop', t: Date.now() });
        setTimeout(() => this.onend && this.onend(), 0);
      }
      abort() {
        if (!this.running) return;
        this.running = false;
        window.__srLog.push({ ev: 'abort', t: Date.now() });
        setTimeout(() => this.onend && this.onend(), 0);
      }
    }
    window.webkitSpeechRecognition = FakeSR;
    window.SpeechRecognition = FakeSR;
  }
  window.__srRunning = () => window.__sr.some((r) => r.running);
  window.__say = (text, isFinal = true) => {
    const r = [...window.__sr].reverse().find((x) => x.running) || window.__sr[window.__sr.length - 1];
    if (!r) throw new Error('no recognizer');
    const res = [{ transcript: text, confidence: 1 }];
    res.isFinal = isFinal;
    r.onresult({ resultIndex: 0, results: [res] });
  };
  window.__spoken = [];
  const synth = {
    speak(u) {
      if (u.text && u.text.trim()) window.__spoken.push({ text: u.text, lang: u.lang, t: Date.now(), pitch: u.pitch, rate: u.rate });
      setTimeout(() => u.onend && u.onend(), 30);
    },
    cancel() {},
    getVoices() {
      // opts.simulatedLocalVoices: SIMULATED on-device voices (the test hardware has none).
      return (opts.simulatedLocalVoices || []).map((lang) => ({ name: `Simulated ${lang}`, lang, localService: true, voiceURI: `sim-${lang}`, default: false }));
    },
    onvoiceschanged: null,
  };
  Object.defineProperty(window, 'speechSynthesis', { value: synth, configurable: true });
  if (opts.simulatedLocalVoices) {
    // SIMULATION: synthesis is faked anyway; a fake utterance accepts the fake voices.
    window.SpeechSynthesisUtterance = class {
      constructor(text) {
        this.text = text;
        this.lang = '';
        this.voice = null;
      }
    };
  }
}

export async function startStack({ apiPort, webPort, serverOverrides = {}, fetchOpts = {}, outDir, cwd = root, buildEnv = {} }) {
  const { createServer } = require(path.join(cwd, 'signaling-server/server.js'));
  const providerCalls = [];
  const api = createServer({
    fetch: makeFakeFetch({ ...fetchOpts, providerCalls }),
    elevenLabsApiKey: undefined,
    geminiApiKey: undefined,
    deeplApiKey: undefined,
    allowedOrigins: [],
    log: () => {},
    ...serverOverrides,
  });
  await new Promise((r) => api.server.listen(apiPort, '127.0.0.1', r));

  const dist = outDir || path.join(cwd, 'e2e/.dist');
  const build = spawnSync('npx', ['vite', 'build', '--outDir', dist, '--emptyOutDir', '--logLevel', 'error'], {
    cwd,
    env: { ...process.env, VITE_SIGNALING_URL: `ws://127.0.0.1:${apiPort}`, ...buildEnv },
    stdio: 'inherit',
  });
  if (build.status !== 0) throw new Error('vite build failed');
  const web = `http://127.0.0.1:${webPort}`;
  // Refuse to start if something already serves this port: a leftover preview
  // would silently serve a DIFFERENT build (this happened once — see docs/reliability).
  try {
    await fetch(web);
    throw new Error(`port ${webPort} is already serving — a previous preview is still running`);
  } catch (e) {
    if (String(e?.message).includes('already serving')) throw e;
  }
  // Spawn vite itself (not via npx) so stop() kills the real server process.
  const preview = spawn(
    path.join(cwd, 'node_modules/.bin/vite'),
    ['preview', '--outDir', dist, '--port', String(webPort), '--strictPort', '--host', '127.0.0.1'],
    { cwd, stdio: 'ignore' }
  );
  const end = Date.now() + 20000;
  for (;;) {
    try {
      if ((await fetch(web)).ok) break;
    } catch {
      /* starting */
    }
    if (Date.now() > end) throw new Error('preview did not start');
    await new Promise((r) => setTimeout(r, 200));
  }
  return {
    api,
    web,
    providerCalls,
    async stop() {
      preview.kill();
      await api.close();
    },
  };
}

/** Accepts the speech-processing disclosure if this build shows one. */
export async function acceptConsentIfShown(page) {
  const btn = page.getByRole('button', { name: /^allow microphone/i });
  if (await btn.count()) await btn.first().click();
}

export async function talk(page, text) {
  const ptt = page.getByRole('button', { name: 'Push to talk' });
  await ptt.hover();
  const pressedAt = await page.evaluate(() => Date.now());
  await page.mouse.down();
  await page.waitForFunction(() => window.__srRunning ? window.__srRunning() || window.__sr.length > 0 : true);
  const saidAt = await page.evaluate((t) => {
    const at = Date.now();
    window.__say(t);
    return at;
  }, text);
  const releasedAt = await page.evaluate(() => Date.now());
  await page.mouse.up();
  return { pressedAt, saidAt, releasedAt };
}

/**
 * Host starts a call, guest joins via invite link; returns once both are in the call.
 * `initOpts.locales` ({ host, guest, guestName }) changes the languages (default
 * en-US and es-ES, shown to the host as "Español").
 */
export async function pairPeers(browser, web, initOpts = {}) {
  const mk = async (locale, opts) => {
    const context = await browser.newContext({ locale, permissions: ['microphone'] });
    await context.addInitScript(initScript, opts);
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    return { context, page, errors };
  };
  const locales = { host: 'en-US', guest: 'es-ES', guestName: 'Español', ...initOpts.locales };
  const host = await mk(locales.host, initOpts.host || {});
  const guest = await mk(locales.guest, initOpts.guest || {});
  // A test can set the host up through the app first (e.g. a choice in Settings).
  if (initOpts.prepareHost) await initOpts.prepareHost(host.page, web);
  await host.page.goto(initOpts.debug ? `${web}/?debug=1#/connect` : `${web}/#/connect`);
  await host.page.getByLabel('Your name').fill('Ana');
  await host.page.getByRole('button', { name: /^start a call$/i }).click();
  const code = await readCallCode(host.page);
  // Invite link: the guest lands on Join with the code filled in.
  await guest.page.goto(`${web}/?join=${code}`);
  await guest.page.getByLabel('Your name').fill('Luis');
  await guest.page.getByRole('button', { name: /^join$/i }).click();
  await Promise.all([
    host.page.getByRole('button', { name: 'Push to talk' }).waitFor({ timeout: 15000 }),
    guest.page.getByRole('button', { name: 'Push to talk' }).waitFor({ timeout: 15000 }),
  ]);
  await host.page.getByText(locales.guestName).first().waitFor({ timeout: 5000 });
  return { host, guest, code };
}

/** The 6-character code on the "Invite someone" screen, once the lobby has issued it. */
export async function readCallCode(page) {
  const el = page.locator('[data-call-code]');
  await page.waitForFunction(() => /^[A-Z0-9]{6}$/.test(document.querySelector('[data-call-code]')?.textContent?.trim() ?? ''));
  return (await el.textContent()).trim();
}

/** Opens the single "Call settings" sheet and returns it. */
export async function openSettings(page) {
  await page.getByRole('button', { name: 'Call settings' }).click();
  const sheet = page.getByRole('dialog', { name: 'Call settings' });
  await sheet.waitFor();
  return sheet;
}

export async function closeSettings(page) {
  await page.getByRole('button', { name: 'Close settings' }).click();
  await page.getByRole('dialog').waitFor({ state: 'detached' });
}

/** Text of the conversation (the feed replaces the old transcript sheet). */
export async function feedText(page) {
  return page.getByRole('log', { name: 'Conversation' }).innerText();
}

/** "Direct" or "Relayed", read from Call settings → This call. */
export async function readTransport(page) {
  const sheet = await openSettings(page);
  const row = sheet.getByText(/^(Direct|Relayed)$/).first();
  await row.waitFor();
  const v = await row.textContent();
  await closeSettings(page);
  return v;
}

/** Switches listening mode from Call settings ("Hold to talk" / "Hands-free"). */
export async function setHandsFree(page, on) {
  await openSettings(page);
  await page.getByRole('radio', { name: on ? 'Hands-free' : 'Hold to talk' }).click();
  await closeSettings(page);
}

/** Number of "Voice match" controls in Call settings (0 when VoiceMirror is off). */
export async function voiceMatchControls(page) {
  await openSettings(page);
  const n = await page.getByRole('switch', { name: 'Voice match' }).count();
  await closeSettings(page);
  return n;
}

/** Ends the call from the header, confirming when the call is live. */
export async function endCall(page) {
  await page.getByRole('button', { name: 'End call' }).click();
  const confirm = page.getByRole('dialog', { name: 'End this call?' });
  const asked = await confirm.waitFor({ timeout: 1500 }).then(() => true, () => false);
  if (asked) await confirm.getByRole('button', { name: 'End call' }).click();
  return asked;
}

/**
 * The production build served by `vite preview`, without the signaling
 * server (the Engine Lab talks only to the CE bridge).
 */
export async function startWeb({ webPort, outDir, cwd = root, buildEnv = {} }) {
  const build = spawnSync('npx', ['vite', 'build', '--outDir', outDir, '--emptyOutDir', '--logLevel', 'error'], {
    cwd,
    env: { ...process.env, ...buildEnv },
    stdio: 'inherit',
  });
  if (build.status !== 0) throw new Error('vite build failed');
  const web = `http://127.0.0.1:${webPort}`;
  try {
    await fetch(web);
    throw new Error(`port ${webPort} is already serving — a previous preview is still running`);
  } catch (e) {
    if (String(e?.message).includes('already serving')) throw e;
  }
  const preview = spawn(path.join(cwd, 'node_modules/.bin/vite'), ['preview', '--outDir', outDir, '--port', String(webPort), '--strictPort', '--host', '127.0.0.1'], {
    cwd,
    stdio: 'ignore',
  });
  const end = Date.now() + 20000;
  for (;;) {
    try {
      if ((await fetch(web)).ok) break;
    } catch {
      /* starting */
    }
    if (Date.now() > end) throw new Error('preview did not start');
    await new Promise((r) => setTimeout(r, 200));
  }
  return { web, stop: () => preview.kill() };
}

/** Path of CE's scripted bridge (cargo build --example scripted_bridge). */
export const SCRIPTED_BRIDGE = process.env.CE_SCRIPTED_BRIDGE || path.join(root, 'communication-engine/adapters/talktual-bridge/target/debug/examples/scripted_bridge');

/**
 * Starts the real Talktual ↔ CE bridge with CE's scripted recognizer (every
 * recognition returns "hello world again": test output, not recognition).
 */
export async function startScriptedBridge({ port, origin, bin = SCRIPTED_BRIDGE, args = [] }) {
  const log = [];
  const proc = spawn(bin, ['--listen', `127.0.0.1:${port}`, '--allow-origin', origin, ...args], { stdio: ['ignore', 'pipe', 'pipe'] });
  proc.stdout.on('data', (d) => log.push(String(d)));
  proc.stderr.on('data', (d) => log.push(String(d)));
  const t0 = Date.now();
  while (!log.join('').includes('listening')) {
    if (Date.now() - t0 > 30000 || proc.exitCode !== null) {
      proc.kill('SIGINT');
      throw new Error(`bridge did not start: ${log.join('')}`);
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  return { url: `ws://127.0.0.1:${port}`, banner: log.join('').trim().split('\n')[0], stop: () => proc.kill('SIGINT') };
}
