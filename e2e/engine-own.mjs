// End to end with Talktual's own models on the engine (lean launch L1):
// two Chromium pages, the production build, the real Talktual server and
// the real bridge with **stub** own models (`--own-stub`: a translator
// that tags English ↔ Spanish text, a tone "voice" for Spanish only) and
// no `--services`. Providers are stubbed in the server too, so a wrong
// route would show up as a provider call.
//
// What it proves: `talktual.default` is the own translator and the own
// voice (no provider call, no direct /api/translate or /api/tts from the
// pages); a language the own voice lacks is spoken with the device's voice
// (decision D-28).
//
// Prerequisites: cargo build --example scripted_bridge in
// communication-engine/adapters/talktual-bridge.
// Usage: node e2e/engine-own.mjs

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { loadChromium, startStack, pairPeers, talk, startScriptedBridge, SCRIPTED_BRIDGE } from './harness.mjs';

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

const apiPort = Number(process.env.E2E_API_PORT || 8898);
const webPort = Number(process.env.E2E_WEB_PORT || 4198);
const bridgePort = Number(process.env.E2E_BRIDGE_PORT || 8098);
const web = `http://127.0.0.1:${webPort}`;

const bridge = await startScriptedBridge({ port: bridgePort, origin: web, args: ['--own-stub', '--trust-proxy'] });
// The catalogue start.sh hands the server with own models (credits page).
const catalogDir = fs.mkdtempSync(path.join(os.tmpdir(), 'own-e2e-'));
const catalog = path.join(catalogDir, 'own-models.json');
fs.writeFileSync(catalog, JSON.stringify({
  version: 1,
  translation: [{ from: 'en', to: 'es', path: 'mt/stub', licence: 'Apache-2.0', credit: 'Stub translation model (e2e)' }],
  voices: [{ id: 'es_ES-stub', lang: 'es', path: 'voices/stub', licence: 'CC-BY-4.0', credit: 'Stub voice (e2e)' }],
}));
const stack = await startStack({
  apiPort,
  webPort,
  serverOverrides: { engineBridge: `127.0.0.1:${bridgePort}`, elevenLabsApiKey: 'e2e-fake-key', ownModelsCatalog: catalog },
  fetchOpts: { ttsPcmMs: 400, dict: { 'en|es': { 'hello there': 'PROVIDER hola' }, 'es|en': { gracias: 'PROVIDER thanks' } } },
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
const providerCalls = (kind) => stack.providerCalls.filter((c) => c.kind === kind);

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

  await step('host speaks EN → the own translator → guest sees ES', async () => {
    await talk(host.page, 'hello there');
    await guest.page.getByText('[en>es hello there]').first().waitFor({ timeout: 15000 });
    assert.deepEqual(providerCalls('translate'), [], 'no provider translation');
    assert.deepEqual(direct.host, [], 'the host page did not call /api/translate itself');
  });

  await step('a translation that changed a number is marked "check the numbers" for both people', async () => {
    await talk(host.page, 'the bus leaves at 7');
    await guest.page.getByText('[en>es the bus leaves at 1]').first().waitFor({ timeout: 15000 });
    for (const p of [guest.page, host.page]) await p.getByText(/Check the numbers/).first().waitFor({ timeout: 15000 });
    // The first line had no number: not marked.
    const lines = await guest.page.getByRole('log', { name: 'Conversation' }).textContent();
    assert.equal((lines.match(/Check the numbers/g) || []).length, 1, lines);
  });

  await step('guest hears it in the own voice through the engine', async () => {
    await guest.page.waitForFunction(() => (window.__binaryFrames || 0) > 0, null, { timeout: 15000 });
    assert.deepEqual(providerCalls('tts'), [], 'no provider voice');
    assert.deepEqual(direct.guest.filter((p) => p === '/api/tts'), [], 'the guest page did not call /api/tts itself');
    const spoken = await guest.page.evaluate(() => window.__spoken.map((s) => s.text));
    assert.ok(!spoken.includes('[en>es hello there]'), `the device voice was not used (spoken: ${JSON.stringify(spoken)})`);
  });

  await step('guest speaks ES → host sees EN, spoken with the device voice (no own English voice)', async () => {
    await talk(guest.page, 'gracias');
    await host.page.getByText('[es>en gracias]').first().waitFor({ timeout: 15000 });
    await host.page.waitForFunction(() => window.__spoken.some((s) => s.text.includes('[es>en gracias]')), null, { timeout: 15000 });
    assert.deepEqual(providerCalls('translate'), []);
    assert.deepEqual(providerCalls('tts'), [], 'no provider voice for the language the own voice lacks');
    assert.deepEqual(direct.host, [], 'the host page did not call the server directly');
  });

  await step('Settings → Credits and licences lists the own models and voices with their licences', async () => {
    const page = await browser.newPage();
    try {
      await page.goto(`${stack.web}/#/settings`);
      await page.getByRole('button', { name: /credits and licences/i }).click();
      const dialog = page.getByRole('dialog', { name: 'Credits and licences' });
      await dialog.getByText('es_ES-stub (es)').waitFor({ timeout: 10000 });
      const voices = dialog.getByRole('region', { name: 'Voices' });
      assert.ok(await voices.getByText('Licence: CC-BY-4.0').isVisible());
      assert.ok(await dialog.getByRole('region', { name: 'Translation' }).getByText('Stub translation model (e2e)').isVisible());
      assert.ok(await dialog.getByRole('region', { name: 'Programs' }).getByText('Licence: GPL-3.0-or-later').isVisible(), 'eSpeak NG credited');
      assert.equal(await dialog.getByTestId('credits-incomplete').count(), 0);
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden', timeout: 5000 });
    } finally {
      await page.close();
    }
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
console.log(`\n${passed}/${results.length} own-model engine steps passed`);
process.exit(exitCode || (passed === results.length ? 0 : 1));
