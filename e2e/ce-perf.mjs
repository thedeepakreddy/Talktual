// Phase 15 performance method (CE-P15-R004): request and recognition
// overhead through the real bridge and engine, with CE's SCRIPTED recognizer.
// It measures; it does not judge. There are no thresholds: none is approved.
//
//   A. API round trip: `system.health` on /api/v1, one request at a time.
//   B. Lab session bring-up: socket open → `start` → `ready`.
//   C. Lab recognition as a browser sends it: 1 s of 16 kHz PCM in 100 ms
//      frames paced at real time, then `stop` → `final`.
//   D. The start-up window: the same 1 s sent at once right at `ready`, then
//      `stop` → `final` (audio that arrives before capture is consuming is
//      kept and caught up; this shows how long that takes).
// C and D use the scripted recognizer; they say nothing about the real model.
//
// Each block runs RUNS times so the spread between runs is visible.
// Node's built-in WebSocket client (Node ≥ 22); no browser; loopback only.
//
// Prerequisite: cargo build --release --example scripted_bridge in
// communication-engine/adapters/talktual-bridge (CE_BRIDGE_BIN overrides).
// Usage: node e2e/ce-perf.mjs

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { root, startScriptedBridge } from './harness.mjs';

const PORT = 8194;
const RUNS = 3;
const N_API = 2000;
const WARM_API = 200;
const N_LAB = 20;
const BIN = process.env.CE_BRIDGE_BIN || path.join(root, 'communication-engine/adapters/talktual-bridge/target/release/examples/scripted_bridge');

if (!fs.existsSync(BIN)) {
  console.log(`bridge missing: ${BIN} (cargo build --release --example scripted_bridge first)`);
  process.exit(2);
}

const now = () => Number(process.hrtime.bigint()) / 1e6;
function stats(ms) {
  const s = [...ms].sort((a, b) => a - b);
  const q = (p) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
  const mean = s.reduce((a, b) => a + b, 0) / s.length;
  return { n: s.length, mean, p50: q(0.5), p95: q(0.95), p99: q(0.99), max: s.at(-1) };
}
const f = (x) => (x < 1 ? x.toFixed(3) : x.toFixed(2));
const line = (label, st) => `| ${label} | ${st.n} | ${f(st.mean)} | ${f(st.p50)} | ${f(st.p95)} | ${f(st.p99)} | ${f(st.max)} |`;

function open(url) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    const queue = [];
    let waiter = null;
    ws.onmessage = (e) => {
      if (typeof e.data !== 'string') return;
      const v = JSON.parse(e.data);
      if (waiter && waiter.match(v)) {
        const w = waiter;
        waiter = null;
        w.resolve(v);
      } else queue.push(v);
    };
    ws.onopen = () =>
      resolve({
        ws,
        send: (v) => ws.send(typeof v === 'string' ? v : JSON.stringify(v)),
        until: (match, timeoutMs = 10000) => {
          const i = queue.findIndex(match);
          if (i >= 0) return Promise.resolve(queue.splice(i, 1)[0]);
          return new Promise((res, rej) => {
            const t = setTimeout(() => rej(new Error(`timeout; last: ${JSON.stringify(queue.slice(-3))}`)), timeoutMs);
            waiter = { match, resolve: (v) => (clearTimeout(t), res(v)) };
          });
        },
        close: () => ws.close(),
      });
    ws.onerror = () => reject(new Error(`cannot connect to ${url}`));
  });
}

async function apiRun(url) {
  const c = await open(`${url}/api/v1`);
  const out = [];
  for (let i = 0; i < WARM_API + N_API; i++) {
    const id = `h${i}`;
    const t0 = now();
    c.send({ v: 1, id, op: 'system.health', project: 'local', body: {} });
    const r = await c.until((v) => v.frame === 'response' && v.id === id);
    if (r.ok !== true) throw new Error(JSON.stringify(r));
    if (i >= WARM_API) out.push(now() - t0);
  }
  c.close();
  return stats(out);
}

// 1 s of a 440 Hz tone, 16 kHz mono i16 little-endian, in 100 ms frames.
const FRAMES = Array.from({ length: 10 }, (_, k) => {
  const b = Buffer.alloc(1600 * 2);
  for (let i = 0; i < 1600; i++) b.writeInt16LE(Math.round(8000 * Math.sin((2 * Math.PI * 440 * (k * 1600 + i)) / 16000)), i * 2);
  return b;
});

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function labRun(url, paced) {
  const ready = [];
  const final = [];
  for (let i = 0; i < N_LAB; i++) {
    const t0 = now();
    const c = await open(url);
    c.send({ type: 'start', lang: 'en', sampleRate: 16000 });
    await c.until((v) => v.type === 'ready');
    ready.push(now() - t0);
    for (const fr of FRAMES) {
      c.ws.send(fr);
      if (paced) await sleep(100);
    }
    const t1 = now();
    c.send({ type: 'stop' });
    const fin = await c.until((v) => v.type === 'final');
    if (!/hello world again/i.test(fin.text ?? '')) throw new Error(`unexpected final ${JSON.stringify(fin)}`);
    final.push(now() - t1);
    await c.until((v) => v.type === 'end');
    c.close();
  }
  return { ready: stats(ready), final: stats(final) };
}

const bridge = await startScriptedBridge({ port: PORT, origin: 'http://127.0.0.1:4234', bin: BIN });
try {
  const cpu = os.cpus();
  console.log('## Environment\n');
  console.log(`- ${os.type()} ${os.release()} ${os.arch()}; ${cpu.length} logical CPUs (${cpu[0]?.model ?? 'unknown model'}); ${(os.totalmem() / 2 ** 30).toFixed(1)} GiB`);
  console.log(`- Node ${process.version}; bridge ${path.relative(root, BIN)} (${BIN.includes('/release/') ? 'release' : 'non-release'} build)`);
  console.log(`- ${bridge.banner}`);
  console.log(`- loopback ws://127.0.0.1:${PORT}; ${RUNS} runs per block; times in milliseconds\n`);
  console.log('| Block · run | n | mean | p50 | p95 | p99 | max |\n|---|---|---|---|---|---|---|');
  for (let r = 1; r <= RUNS; r++) console.log(line(`A · API system.health round trip · ${r}`, await apiRun(bridge.url)));
  for (let r = 1; r <= RUNS; r++) {
    const lab = await labRun(bridge.url, true);
    console.log(line(`B · Lab open → ready · ${r}`, lab.ready));
    console.log(line(`C · Lab stop → final, paced audio (scripted) · ${r}`, lab.final));
  }
  for (let r = 1; r <= RUNS; r++) console.log(line(`D · Lab stop → final, burst at ready (scripted) · ${r}`, (await labRun(bridge.url, false)).final));
} finally {
  bridge.stop();
}
