// End-to-end, cross-phase: every Engine Lab phase in ONE browser session,
// all running together (Phase 15 regression evidence).
//
// Real pieces: Chromium with its fake microphone, the production build of
// Talktual, the real Talktual ↔ CE bridge and engine, its Engine Lab
// protocol and its /api/v1 gateway. Scripted pieces, labelled as such in the
// page too: the recognizer (CE's scripted one: every recognition "hears"
// "hello world again"), the translator (the Lab's echo) and the speech output
// (test tones). Phase 8 has no engine call (D5) and is not exercised. The
// real model is exercised by e2e/ce-bridge.mjs.
//
// One hands-free test with Phases 3, 5, 6, 7, 10, 11, 12 and 13 switched on,
// the speaker named "Alice", followed live through the API (Phase 14); then
// the timeline and REWIND of the kept memory, the test loudspeaker (Phase 9),
// erasure, and the end of the API stream when the Lab disconnects.
//
// Prerequisites: cargo build --example scripted_bridge in
// communication-engine/adapters/talktual-bridge (no model needed).
// Usage: node e2e/ce-lab.mjs

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { loadChromium, root, startWeb, startScriptedBridge, SCRIPTED_BRIDGE } from './harness.mjs';

const WEB_PORT = 4233;
const BRIDGE_PORT = 8193;
const SHOTS = path.join(root, 'e2e/.ce-lab');
const HEARD = 'hello world again';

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
    console.log(`  FAIL  ${name}\n        ${e.message.split('\n')[0]}`);
    results.push({ name, ok: false });
    throw e;
  }
}

const bridge = await startScriptedBridge({ port: BRIDGE_PORT, origin: `http://127.0.0.1:${WEB_PORT}` });
const chromium = await loadChromium();
const browser = await chromium.launch({ args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream'] });
const stack = await startWeb({ webPort: WEB_PORT, outDir: path.join(root, 'e2e/.dist-ce-lab') });
let exitCode = 0;
try {
  console.log(`Chromium ${browser.version()} — the Engine Lab, Phases 1–14 together (scripted recognizer)`);
  console.log(`  ${bridge.banner}`);
  const errors = [];
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  page.on('pageerror', (e) => errors.push(e.message));
  const panel = (title) => page.locator('section', { has: page.getByRole('heading', { name: title }) }).last();
  const turnOn = async (name) => {
    const sw = page.getByRole('switch', { name });
    if ((await sw.getAttribute('aria-checked')) !== 'true') await sw.click();
    assert.equal(await sw.getAttribute('aria-checked'), 'true', `${name} is on`);
  };
  const api = panel(/^Phase 14 ·/);
  const memory = panel(/^Phase 11 ·/);

  await step('connect the Lab and the API; switch every phase on', async () => {
    await page.goto(`${stack.web}/#/engine`);
    await page.getByRole('heading', { name: 'Engine Lab' }).waitFor();
    await page.getByLabel('Bridge address').fill(bridge.url);
    await page.getByRole('button', { name: 'Connect', exact: true }).click();
    await page.getByText(/Connected · 1 recognizer/).waitFor({ timeout: 15000 });
    await page.getByText('Hands-free').first().click();
    for (const name of [
      'Run audio intelligence (Phase 3)',
      'Interpret meaning (Phase 5)',
      'Translate the transcript (Phase 6)',
      'Run the stages as one pipeline (Phase 7)',
      'Assemble the conversation (Phase 10)',
      'Keep this session’s memory (Phase 11)',
      'Choose the recognizer by policy (Phase 12)',
      'Run modalities (Phase 13)',
    ]) {
      await turnOn(name);
    }
    await page.getByText('Scripted echo').click();
    await page.getByLabel('Who is speaking').fill('Alice');
    await api.getByRole('button', { name: 'Connect to the API' }).click();
    await api.getByText('v1 (1.0)').waitFor({ timeout: 10000 });
  });

  await step('one hands-free test, followed live through the API', async () => {
    await page.getByRole('button', { name: 'Start listening' }).click();
    await page.waitForTimeout(700);
    await api.getByRole('button', { name: 'Refresh' }).click();
    await api.getByText(/Lab recognition, read-only · active/).waitFor({ timeout: 10000 });
    await api.getByRole('button', { name: /^Follow / }).first().click();
    await page.waitForTimeout(2500);
    await page.getByRole('button', { name: 'Stop listening' }).click();
    await page.getByRole('list', { name: 'Final utterances' }).waitFor({ timeout: 20000 });
    await api.getByText(`Heard: “${HEARD}”`).waitFor({ timeout: 20000 });
  });

  await step('Phases 1–4: runtime, capture, audio intelligence, recognition', async () => {
    const text = await page.locator('main').innerText();
    assert.match(text, /healthy|running/, 'Phase 1 health');
    assert.match(text, /\d+ Hz · 1 ch · i16/, 'Phase 2 negotiated format');
    assert.match(await panel(/^Phase 3 ·/).innerText(), /\d/, 'Phase 3 shows analysis');
    assert.match(await page.getByRole('list', { name: 'Final utterances' }).innerText(), new RegExp(HEARD, 'i'), 'Phase 4 final');
    assert.match(await panel(/^Phase 4 ·/).innerText(), /ce\.asr\.scripted/, 'Phase 4 names the scripted recognizer');
  });

  await step('Phase 5 meaning and Phase 6 translation (scripted echo), linked to the transcript revision', async () => {
    const sem = await page.getByRole('list', { name: 'Semantic observations' }).innerText();
    assert.match(sem, /act:/);
    assert.match(sem, /final/);
    const tr = await page.getByRole('list', { name: 'Test translations' }).innerText();
    assert.match(tr, /\[es\] HELLO WORLD AGAIN/);
    assert.match(tr, /rev \d+ · final · talktual\.scripted-echo/);
  });

  await step('Phase 7 pipeline: the stages ran as one and ended together', async () => {
    const stages = await page.getByRole('table', { name: 'Pipeline stages' }).innerText();
    for (const s of ['analysis', 'recognition', 'semantics', 'translation']) assert.match(stages, new RegExp(s), `${s} stage`);
    assert.match(await panel(/^Phase 7 ·/).innerText(), /Epoch 1 ended/);
  });

  await step('Phase 10 conversation: the turn is Alice’s, by the user’s assertion', async () => {
    assert.match(await page.getByRole('list', { name: 'Turns' }).innerText(), /Alice/);
    assert.match(await page.getByRole('list', { name: 'Speaker segments' }).innerText(), /Alice by user assertion/);
  });

  await step('Phase 12 routing and Phase 13 captions', async () => {
    assert.match(await page.getByRole('list', { name: 'Route outcomes' }).innerText(), /success · 1 attempt\(s\) · ce\.asr\.scripted/);
    assert.match(await page.getByRole('list', { name: 'Captions' }).innerText(), new RegExp(`${HEARD}.*final`, 'i'));
    assert.match(await page.getByRole('table', { name: 'Modalities' }).innerText(), /Captions\s+active/);
  });

  await step('Phase 11 memory: kept with consent, timeline, REWIND replays the transcript', async () => {
    await memory.getByText('stopped, kept').waitFor({ timeout: 10000 });
    assert.match(await memory.innerText(), /Consent granted\s*yes, at start/);
    await memory.getByRole('button', { name: 'Load timeline' }).click();
    const timeline = memory.getByRole('list', { name: 'Timeline' });
    await timeline.waitFor({ timeout: 10000 });
    const t = await timeline.innerText();
    assert.match(t, /speech\.transcript/);
    assert.match(t, /conversation\.turn/);
    await memory.getByRole('button', { name: 'Open cursor' }).click();
    await memory.getByRole('status').filter({ hasText: /^Cursor \d+/ }).waitFor({ timeout: 10000 });
    await memory.getByText('5 s', { exact: true }).click();
    const replay = memory.getByRole('list', { name: 'Rewound transcript' });
    for (let i = 0; i < 6 && !(await replay.count()); i++) {
      await memory.getByRole('button', { name: 'Step', exact: true }).click();
      await page.waitForTimeout(400);
    }
    assert.match(await replay.innerText(), new RegExp(`Alice: ${HEARD}`, 'i'), 'replay with the speaker');
  });

  await step('Phase 9 speech output: the test loudspeaker plays to the end', async () => {
    const out = panel(/^Phase 9 ·/);
    await out.getByRole('button', { name: 'Open test loudspeaker' }).click();
    await out.getByText(/ce\.delivery\.scripted \(tones\)/).waitFor({ timeout: 10000 });
    await out.getByLabel('Text to play').fill('testing one two');
    await out.getByRole('button', { name: 'Speak', exact: true }).click();
    await out.getByText(/Played to the end\s*1/).waitFor({ timeout: 15000 });
    await out.getByRole('button', { name: 'Close test loudspeaker' }).click();
  });

  await step('erasing memory verifies empty; disconnecting the Lab ends the API stream', async () => {
    await memory.getByRole('button', { name: 'Erase memory' }).click();
    await memory.getByText(/verified empty/).waitFor({ timeout: 10000 });
    await page.getByRole('button', { name: 'Disconnect', exact: true }).click();
    await api.getByText('ended · session closed').waitFor({ timeout: 15000 });
    const items = await api.getByRole('list', { name: 'Stream items' }).locator('li').allInnerTexts();
    const seqs = items.map((t) => Number(/^#(\d+)/.exec(t)?.[1]));
    assert.ok(seqs.every((s, i) => i === 0 || s === seqs[i - 1] + 1), 'gap-free sequence');
    assert.match(items.at(-1), /end · session closed/);
    await api.getByRole('button', { name: 'Refresh' }).click();
    await page.waitForTimeout(500);
    assert.match(await api.innerText(), /Usage reconciles\s*yes/);
  });

  await step('no sideways overflow at 390 px; no page errors', async () => {
    fs.mkdirSync(SHOTS, { recursive: true });
    await page.screenshot({ path: path.join(SHOTS, 'lab-1280.png'), fullPage: true });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(300);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    assert.ok(overflow <= 0, `overflow ${overflow}px`);
    await page.screenshot({ path: path.join(SHOTS, 'lab-390.png'), fullPage: true });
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
