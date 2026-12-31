// End-to-end: the Engine Lab and CE's public API (Phase 14), in a browser.
//
// Real pieces: Chromium with its fake microphone, the production build of
// Talktual, the real Talktual ↔ CE bridge and engine, the /api/v1 gateway,
// and the TypeScript client in src/sdk (used by the Lab's Phase 14 panel).
// The recognizer is CE's SCRIPTED one (example scripted_bridge): every
// recognition "hears" "hello world again". That is test output, not
// recognition; the real model is exercised by e2e/ce-bridge.mjs.
//
// Checks: the Lab connects and recognizes; the API panel connects as the
// local principal (keys unavailable, no quotas); the Lab's recognition shows
// up in the API as a read-only host session and its stream carries the final
// transcript and ends when the Lab stops; a keyed create replays without
// running twice; usage reconciles; no sideways overflow at 390 px.
//
// Prerequisites: cargo build --example scripted_bridge in
// communication-engine/adapters/talktual-bridge (no model needed).
// Usage: node e2e/ce-api.mjs

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { loadChromium, root, startWeb, startScriptedBridge, SCRIPTED_BRIDGE } from './harness.mjs';

const WEB_PORT = 4232;
const BRIDGE_PORT = 8192;
const SHOTS = path.join(root, 'e2e/.ce-api');

if (!fs.existsSync(SCRIPTED_BRIDGE)) {
  console.log(`scripted bridge missing: ${SCRIPTED_BRIDGE} (cargo build --example scripted_bridge there first)`);
  process.exit(2);
}

const results = [];
async function step(name, fn) {
  try {
    await fn();
    console.log(`  ok    ${name}`);
    results.push({ name, ok: true });
  } catch (e) {
    console.log(`  FAIL  ${name}\n        ${e.message}`);
    results.push({ name, ok: false });
    throw e;
  }
}

const bridge = await startScriptedBridge({ port: BRIDGE_PORT, origin: `http://127.0.0.1:${WEB_PORT}` });

const chromium = await loadChromium();
const browser = await chromium.launch({ args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream'] });
const stack = await startWeb({ webPort: WEB_PORT, outDir: path.join(root, 'e2e/.dist-ce-api') });
let exitCode = 0;
try {
  console.log(`Chromium ${browser.version()} — Engine Lab and the public API (scripted recognizer)`);
  console.log(`  ${bridge.banner}`);
  const errors = [];
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  page.on('pageerror', (e) => errors.push(e.message));
  const panel = page.locator('section', { has: page.getByText('Phase 14 · Public API & SDK') }).last();

  await step('the Lab connects to the bridge; the API panel connects as the local principal', async () => {
    await page.goto(`${stack.web}/#/engine`);
    await page.getByRole('heading', { name: 'Engine Lab' }).waitFor();
    await page.getByLabel('Bridge address').fill(bridge.url);
    await page.getByRole('button', { name: 'Connect', exact: true }).click();
    await page.getByText(/Connected · 1 recognizer/).waitFor({ timeout: 15000 });
    await panel.getByRole('button', { name: 'Connect to the API' }).click();
    await panel.getByText('v1 (1.0)').waitFor({ timeout: 10000 });
    const text = await panel.innerText();
    assert.match(text, /Operations\s*19/);
    assert.match(text, /Local principal\s*yes/);
    assert.match(text, /API keys\s*unavailable/);
    assert.match(text, /Quotas\s*none configured/);
  });

  await step("the Lab's recognition is a read-only API session whose stream carries the final and ends", async () => {
    await page.getByText(/Hands-free/i).first().click();
    await page.getByRole('button', { name: 'Start listening' }).click();
    await page.waitForTimeout(800);
    await panel.getByRole('button', { name: 'Refresh' }).click();
    await panel.getByText(/Lab recognition, read-only · active/).waitFor({ timeout: 10000 });
    await panel.getByRole('button', { name: /^Follow / }).first().click();
    await page.waitForTimeout(2500);
    await page.getByRole('button', { name: 'Stop listening' }).click();
    await panel.getByText('Heard: “hello world again”').waitFor({ timeout: 20000 });
    await panel.getByText('ended · session closed').waitFor({ timeout: 20000 });
    const items = await panel.getByRole('list', { name: 'Stream items' }).locator('li').allInnerTexts();
    assert.ok(items.some((t) => /speech · transcript · final: “hello world again”/.test(t)), 'final transcript in the stream');
    assert.match(items.at(-1), /end · session closed/);
    const seqs = items.map((t) => Number(/^#(\d+)/.exec(t)?.[1]));
    assert.ok(seqs.every((s, i) => i === 0 || s === seqs[i - 1] + 1), 'gap-free sequence');
    await page.getByRole('list', { name: 'Final utterances' }).waitFor({ timeout: 10000 });
    assert.match(await page.getByRole('list', { name: 'Final utterances' }).innerText(), /hello world again/i);
    console.log(`      stream: ${items.length} shown, last ${items.at(-1)}`);
  });

  await step('a keyed create replays without running twice; usage reconciles', async () => {
    await panel.getByRole('button', { name: 'Create a session' }).click();
    await panel.getByText(/ran once/).waitFor();
    await panel.getByRole('button', { name: 'Send again with the same key' }).click();
    await panel.getByText(/replayed: the server returned the stored result/).waitFor();
    await panel.getByRole('button', { name: 'Close it' }).click();
    await panel.getByText(/· closed · key/).waitFor();
    await panel.getByRole('button', { name: 'Refresh' }).click();
    await page.waitForTimeout(500);
    const text = await panel.innerText();
    assert.match(text, /Usage reconciles\s*yes/);
    assert.match(text, /Requests \/ sessions \/ items\s*\d+ \/ 1 \/ \d+/, 'one API session metered (the Lab session is not usage)');
  });

  await step('no sideways overflow at 390 px; no page errors', async () => {
    fs.mkdirSync(SHOTS, { recursive: true });
    await panel.screenshot({ path: path.join(SHOTS, 'panel-1280.png') });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(300);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    assert.ok(overflow <= 0, `overflow ${overflow}px`);
    await panel.screenshot({ path: path.join(SHOTS, 'panel-390.png') });
    assert.deepEqual(errors, []);
  });
} catch {
  exitCode = 1;
} finally {
  await browser.close();
  stack.stop();
  bridge.stop();
}
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(exitCode);
