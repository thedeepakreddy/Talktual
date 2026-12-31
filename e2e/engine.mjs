// End to end with the Communication Engine on the server: two Chromium
// pages, the production build, the real Talktual server (ENGINE_BRIDGE) and
// the real bridge (CE's scripted recognizer, which this flow does not use:
// the browser's recognizer feeds the engine text). Providers are stubbed in
// the server: translation (MyMemory wire format) and the voice (a constant
// 24 kHz PCM level). No live provider calls.
//
// What it proves: the pages' translation and voice go page → /engine →
// bridge → engine → server providers, never page → /api/translate or
// /api/tts; and when the engine goes away, Talktual keeps working directly
// and says so.
//
// Prerequisites: cargo build --example scripted_bridge in
// communication-engine/adapters/talktual-bridge.
// Usage: node e2e/engine.mjs

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { loadChromium, startStack, pairPeers, talk, startScriptedBridge, initScript, SCRIPTED_BRIDGE } from './harness.mjs';

if (!fs.existsSync(SCRIPTED_BRIDGE)) {
  console.log(`scripted bridge missing: ${SCRIPTED_BRIDGE} (cargo build --example scripted_bridge there first)`);
  process.exit(1);
}

const results = [];
async function step(name, fn) {
  const t0 = Date.now();
  try {
    await fn();
    results.push({ name, ok: true });
    console.log(`  ✔ ${name} (${Date.now() - t0}ms)`);
  } catch (err) {
    results.push({ name, ok: false });
    console.log(`  ✖ ${name}\n      ${String(err?.message || err).split('\n').join('\n      ')}`);
    throw err;
  }
}

const apiPort = Number(process.env.E2E_API_PORT || 8897);
const webPort = Number(process.env.E2E_WEB_PORT || 4197);
const bridgePort = Number(process.env.E2E_BRIDGE_PORT || 8097);
const web = `http://127.0.0.1:${webPort}`;

const bridge = await startScriptedBridge({
  port: bridgePort,
  origin: web,
  args: ['--services', `http://127.0.0.1:${apiPort}`, '--trust-proxy'],
});
let bridgeUp = true;
const stack = await startStack({
  apiPort,
  webPort,
  serverOverrides: { engineBridge: `127.0.0.1:${bridgePort}`, elevenLabsApiKey: 'e2e-fake-key' },
  fetchOpts: { ttsPcmMs: 400, dict: { 'en|es': { 'hello there': 'hola ahí', 'how are you': 'cómo estás' }, 'es|en': { gracias: 'thanks' }, 'hu|en': { 'Egy kávét kérek tejjel': 'A coffee with milk, please' } } },
});
const chromium = await loadChromium();
const browser = await chromium.launch({
  args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required'],
});
let exitCode = 0;
let host, guest;
/** What each page asked the server directly. */
const direct = { host: [], guest: [] };
const watch = (page, who) =>
  page.on('request', (r) => {
    const u = new URL(r.url());
    if (u.pathname === '/api/translate' || u.pathname === '/api/tts') direct[who].push(u.pathname);
  });

try {
  console.log(`Chromium ${browser.version()} — ${bridge.banner}`);

  await step('both pages join a call; the server offers the engine', async () => {
    ({ host, guest } = await pairPeers(browser, stack.web));
    watch(host.page, 'host');
    watch(guest.page, 'guest');
    for (const p of [host.page, guest.page]) await p.getByRole('button', { name: /allow microphone/i }).click();
    const caps = await (await fetch(`http://127.0.0.1:${apiPort}/api/capabilities`)).json();
    assert.equal(caps.engine, true);
  });

  await step('host speaks EN → the engine translates it → guest sees ES', async () => {
    await talk(host.page, 'hello there');
    await guest.page.getByText('hola ahí').first().waitFor({ timeout: 15000 });
    const engineSockets = await host.page.evaluate(() => window.__sockets.map((s) => s.url).filter((u) => u.endsWith('/engine')));
    assert.ok(engineSockets.length >= 1, 'the host page connected to /engine');
    assert.deepEqual(direct.host, [], 'the host page did not call /api/translate itself');
    assert.ok(stack.providerCalls.some((c) => c.kind === 'translate' && c.q === 'hello there'), 'the provider was called (by the engine, through the server)');
  });

  await step('guest hears it in the server voice through the engine (not the browser voice)', async () => {
    await guest.page.waitForFunction(() => window.__sockets.some((s) => s.url.endsWith('/engine') && s.binaryType === 'arraybuffer'), null, { timeout: 15000 });
    const t0 = Date.now();
    while (!stack.providerCalls.some((c) => c.kind === 'tts')) {
      if (Date.now() - t0 > 15000) throw new Error('no voice request reached the provider');
      await new Promise((r) => setTimeout(r, 100));
    }
    assert.deepEqual(direct.guest.filter((p) => p === '/api/tts'), [], 'the guest page did not call /api/tts itself');
    // Spoken by the engine: the page's own speech synthesis was not used.
    await guest.page.waitForTimeout(1500);
    const spoken = await guest.page.evaluate(() => window.__spoken.map((s) => s.text));
    assert.ok(!spoken.includes('hola ahí'), `browser voice was not used (spoken: ${JSON.stringify(spoken)})`);
  });

  await step('the other direction goes through the engine too', async () => {
    await talk(guest.page, 'gracias');
    await host.page.getByText('thanks').first().waitFor({ timeout: 15000 });
    assert.deepEqual(direct.guest.filter((p) => p === '/api/translate'), []);
  });

  await step('Settings says translation and voice run through the engine', async () => {
    const page = await host.context.newPage();
    await page.goto(`${web}/#/settings`);
    await page.getByTestId('engine-status').waitFor({ timeout: 10000 });
    // A fresh page has not used the engine yet: it says what it will do.
    assert.match(await page.getByTestId('engine-status').textContent(), /Communication Engine on the server/);
    await page.close();
  });

  await step('AIR: a phrase from the room is translated and spoken through the engine', async () => {
    const context = await browser.newContext({ locale: 'en-US', permissions: ['microphone'] });
    await context.addInitScript(initScript, {});
    const page = await context.newPage();
    const asked = [];
    page.on('request', (r) => {
      if (/\/api\/(translate|tts)/.test(r.url())) asked.push(r.url());
    });
    const voicesBefore = stack.providerCalls.filter((c) => c.kind === 'tts').length;
    await page.goto(`${web}/#/air`);
    await page.getByRole('button', { name: /They speak: Magyar/ }).waitFor();
    await page.getByRole('button', { name: 'Start listening' }).click();
    await page.getByRole('dialog', { name: 'Listening to the room' }).getByRole('button', { name: 'Start listening' }).click();
    await page.waitForFunction(() => window.__srRunning());
    await page.evaluate(() => window.__say('Egy kávét kérek tejjel', true));
    await page.waitForFunction(() => document.querySelector('[role="log"]')?.textContent.includes('A coffee with milk, please'), null, { timeout: 15000 });
    const t0 = Date.now();
    while (stack.providerCalls.filter((c) => c.kind === 'tts').length === voicesBefore) {
      if (Date.now() - t0 > 15000) throw new Error('AIR speech did not reach the provider');
      await new Promise((r) => setTimeout(r, 100));
    }
    assert.deepEqual(asked, [], 'the AIR page did not call /api/translate or /api/tts itself');
    assert.ok(await page.evaluate(() => window.__sockets.some((s) => s.url.endsWith('/engine'))));
    await context.close();
  });

  await step('engine stopped → Talktual keeps translating directly, no lost phrase', async () => {
    bridge.stop();
    bridgeUp = false;
    await new Promise((r) => setTimeout(r, 500));
    await talk(host.page, 'how are you');
    await guest.page.getByText('cómo estás').first().waitFor({ timeout: 20000 });
    assert.ok(direct.host.includes('/api/translate'), 'the host page used the direct path');
  });
} catch (err) {
  exitCode = 1;
  for (const who of [host, guest]) if (who?.errors?.length) console.log('page errors:', who.errors);
} finally {
  await browser.close().catch(() => {});
  await stack.stop().catch(() => {});
  if (bridgeUp) bridge.stop();
}

const passed = results.filter((r) => r.ok).length;
console.log(`\n${passed}/${results.length} engine steps passed`);
process.exit(exitCode || (passed === results.length ? 0 : 1));
