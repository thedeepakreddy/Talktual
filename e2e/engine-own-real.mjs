// LOCAL test with Talktual's REAL own models (not run in CI: it needs the
// models, about 1.5 GB): two Chromium pages, the production build, the real
// Talktual server and the real bridge binary (talktual-bridge) with the
// real recognizer model and the real own models, no --services. Providers
// are stubbed in the server, so a wrong route shows up as a provider call.
//
// What it proves, on this machine: an English phrase reaches the Hungarian
// page translated by the own OPUS-MT model and spoken by the own voice, and
// back; no provider or direct /api/translate or /api/tts call. The
// browser's recognizer is simulated (the phrase text is injected), so this
// is not a test of recognition, a device or real time.
//
// Prerequisites:
//   communication-engine/adapters/ce-asr-sherpa/scripts/fetch-model.sh ~/ce-models
//   communication-engine/adapters/ce-own-models/scripts/fetch-own-models.sh ~/own-models
//   cargo build --release --bin talktual-bridge   (in adapters/talktual-bridge)
//   talktual-bridge --own-models ~/own-models --prepare-own-models
// Usage: CE_SHERPA_MODEL_DIR=… CE_OWN_MODELS_DIR=… node e2e/engine-own-real.mjs

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { loadChromium, startStack, pairPeers, talk, startScriptedBridge, root } from './harness.mjs';

const ownDir = process.env.CE_OWN_MODELS_DIR || path.join(os.homedir(), 'own-models');
const bin = process.env.TALKTUAL_BRIDGE_BIN || path.join(root, 'communication-engine/adapters/talktual-bridge/target/release/talktual-bridge');
for (const [what, p] of [['bridge binary', bin], ['own models catalogue', path.join(ownDir, 'own-models.json')], ['CE_SHERPA_MODEL_DIR', process.env.CE_SHERPA_MODEL_DIR || '']]) {
  if (!p || !fs.existsSync(p)) {
    console.log(`missing ${what}: ${p || '(unset)'} — see the prerequisites at the top of this file`);
    process.exit(1);
  }
}

const results = [];
async function step(name, fn) {
  const t0 = Date.now();
  try {
    const note = await fn();
    results.push({ name, ok: true });
    console.log(`  ✔ ${name} (${Date.now() - t0}ms)${note ? ` — ${note}` : ''}`);
  } catch (err) {
    results.push({ name, ok: false });
    console.log(`  ✖ ${name}\n      ${String(err?.message || err).split('\n').join('\n      ')}`);
    throw err;
  }
}

const apiPort = Number(process.env.E2E_API_PORT || 8899);
const webPort = Number(process.env.E2E_WEB_PORT || 4199);
const bridgePort = Number(process.env.E2E_BRIDGE_PORT || 8099);
const web = `http://127.0.0.1:${webPort}`;

const bridge = await startScriptedBridge({ port: bridgePort, origin: web, bin, args: ['--own-models', ownDir, '--own-preload', 'en,hu', '--trust-proxy'] });
const stack = await startStack({
  apiPort,
  webPort,
  serverOverrides: { engineBridge: `127.0.0.1:${bridgePort}`, elevenLabsApiKey: 'e2e-fake-key' },
  fetchOpts: { ttsPcmMs: 400, dict: {} },
});
const chromium = await loadChromium();
const browser = await chromium.launch({
  args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required'],
});
let exitCode = 0;
let host, guest;
const direct = { host: [], guest: [] };
const watch = (page, who) =>
  page.on('request', (r) => {
    const u = new URL(r.url());
    if (u.pathname === '/api/translate' || u.pathname === '/api/tts') direct[who].push(u.pathname);
  });
const providerCalls = () => stack.providerCalls.filter((c) => c.kind === 'translate' || c.kind === 'tts');
const frames = (page) => page.evaluate(() => window.__binaryFrames || 0);

try {
  console.log(`Chromium ${browser.version()} — ${bridge.banner}`);

  await step('an English and a Hungarian page join a call', async () => {
    ({ host, guest } = await pairPeers(browser, stack.web, { locales: { host: 'en-US', guest: 'hu-HU', guestName: 'Magyar' } }));
    watch(host.page, 'host');
    watch(guest.page, 'guest');
    for (const p of [host.page, guest.page]) await p.getByRole('button', { name: /allow microphone/i }).click();
  });

  await step('EN → HU: the own model translates it', async () => {
    const t0 = Date.now();
    await talk(host.page, 'Where is the nearest pharmacy?');
    await guest.page.getByText(/gyógyszertár/i).first().waitFor({ timeout: 30000 });
    const shown = await guest.page.getByText(/gyógyszertár/i).first().textContent();
    assert.deepEqual(providerCalls(), [], 'no provider call');
    assert.deepEqual(direct.host, [], 'the host page did not call /api/translate');
    return `"${shown.trim()}" after ${Date.now() - t0} ms`;
  });

  await step('the Hungarian page hears it in the own Hungarian voice', async () => {
    await guest.page.waitForFunction(() => (window.__binaryFrames || 0) > 0, null, { timeout: 30000 });
    assert.deepEqual(providerCalls(), []);
    assert.deepEqual(direct.guest, [], 'the guest page did not call the server directly');
    return `${await frames(guest.page)} audio frames so far`;
  });

  await step('HU → EN: translated back and spoken in the own English voice', async () => {
    const t0 = Date.now();
    await talk(guest.page, 'Egy kávét kérek tejjel.');
    await host.page.getByText(/coffee/i).first().waitFor({ timeout: 30000 });
    const shown = await host.page.getByText(/coffee/i).first().textContent();
    await host.page.waitForFunction(() => (window.__binaryFrames || 0) > 0, null, { timeout: 30000 });
    assert.deepEqual(providerCalls(), []);
    assert.deepEqual(direct.host, []);
    const spoken = await host.page.evaluate(() => window.__spoken.map((s) => s.text));
    assert.ok(!spoken.some((t) => /coffee/i.test(t)), `the device voice was not used (spoken: ${JSON.stringify(spoken)})`);
    return `"${shown.trim()}" after ${Date.now() - t0} ms`;
  });
} catch (err) {
  exitCode = 1;
  for (const who of [host, guest]) if (who?.errors?.length) console.log('page errors:', who.errors);
} finally {
  await browser.close().catch(() => {});
  await stack.stop().catch(() => {});
  bridge.stop();
}

const passed = results.filter((r) => r.ok).length;
console.log(`\n${passed}/${results.length} real own-model steps passed`);
process.exit(exitCode || (passed === results.length ? 0 : 1));
