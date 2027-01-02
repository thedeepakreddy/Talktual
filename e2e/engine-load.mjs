// Load on the engine bridge with Talktual's own models (lean launch L2):
// N simulated people at once, each translating a sentence and hearing the
// translation in the own voice, the way the app does it (a text session
// with `talktual.default` translation, and a speech session that says the
// result). Reports, per N: translation latency, time to the first audio,
// failures, the bridge's memory and CPU.
//
// Not a test: it drives a real bridge with real models (none in CI).
//
// Usage:
//   talktual-bridge --listen 127.0.0.1:8095 --own-models ~/own-models &
//   BRIDGE_PID=$! node e2e/engine-load.mjs [--url ws://127.0.0.1:8095]
//     [--people 1,2,4,8] [--seconds 60] [--think 8] [--from en --to hu]
//     [--voice hu] [--out result.json]
//
// --think: mean pause between one person's sentences, seconds (random,
// exponential, so people do not speak in step). 0 = as fast as possible.

import fs from 'node:fs';

const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => (a.startsWith('--') ? [...acc, [a.slice(2), all[i + 1]]] : acc), [])
);
const URL_ = args.url ?? 'ws://127.0.0.1:8095';
const PEOPLE = (args.people ?? '1,2,4,8').split(',').map(Number);
const SECONDS = Number(args.seconds ?? 60);
const THINK = Number(args.think ?? 8);
const FROM = args.from ?? 'en';
const TO = args.to ?? 'hu';
const VOICE = args.voice ?? TO;
const PID = Number(process.env.BRIDGE_PID || 0);
const TIMEOUT_MS = 30_000;

// Everyday sentences, the kind said in a conversation (varied lengths).
const SENTENCES = [
  'Excuse me, where is the nearest metro station?',
  'How much is a ticket to the airport?',
  'I would like a table for two, please.',
  'Could you bring us the bill?',
  'Is this seat free?',
  'My train leaves at a quarter to eight from platform three.',
  'I lost my phone. Can you help me?',
  'Do you have this in a smaller size?',
  "I'm allergic to nuts, is there any in this dish?",
  'Can I pay by card?',
  'We are staying at the hotel near the river, about ten minutes from here.',
  'Please call a taxi for me.',
  'Thank you very much, that was really helpful.',
  'What time does the museum close today?',
  'I think there is a mistake on the receipt.',
  'Could you speak a little more slowly, please?',
];

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pct = (xs, p) => {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b);
  return Math.round(s[Math.min(s.length - 1, Math.floor(p * s.length))]);
};

function procStats() {
  if (!PID) return null;
  try {
    const status = fs.readFileSync(`/proc/${PID}/status`, 'utf8');
    const rss = Number(/VmRSS:\s+(\d+)/.exec(status)[1]) / 1024;
    const stat = fs.readFileSync(`/proc/${PID}/stat`, 'utf8').split(') ')[1].split(' ');
    const ticks = Number(stat[11]) + Number(stat[12]); // utime + stime
    return { rssMb: rss, cpuS: ticks / 100 };
  } catch {
    return null;
  }
}

/** Opens a socket and resolves when `ready(msg)` is true for a text message. */
function connect(first, ready) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(URL_);
    ws.binaryType = 'arraybuffer';
    const timer = setTimeout(() => {
      reject(new Error('no answer'));
      ws.close();
    }, TIMEOUT_MS);
    ws.onopen = () => ws.send(JSON.stringify(first));
    ws.onerror = () => {
      clearTimeout(timer);
      reject(new Error('connection failed'));
    };
    ws.onmessage = (e) => {
      if (typeof e.data !== 'string') return;
      const m = JSON.parse(e.data);
      if (ready(m)) {
        clearTimeout(timer);
        ws.onmessage = null;
        resolve(ws);
      } else if (m.type === 'error') {
        clearTimeout(timer);
        reject(new Error(`${first.type}: ${m.code}`));
      }
    };
  });
}

class Person {
  constructor(n, stats) {
    this.n = n;
    this.stats = stats;
  }

  async open() {
    this.text = await connect(
      {
        type: 'start', lang: FROM, sampleRate: 16000, input: 'text', cloud: false,
        translation: { target: TO, adapter: 'talktual.default', source: { policy: 'explicit', language: FROM }, privacy: { allow_remote: false }, budget: { deadline_ms: 10_000 } },
      },
      (m) => m.type === 'ready'
    );
    this.speech = await connect({ type: 'speech-open', audio: 1, config: { synthesizer: 'talktual.default', allow_remote: false } }, (m) => m.type === 'speech-ready');
  }

  translate(sentence) {
    return new Promise((resolve, reject) => {
      const t0 = performance.now();
      const timer = setTimeout(() => reject(new Error('translation timeout')), TIMEOUT_MS);
      this.text.onmessage = (e) => {
        const m = JSON.parse(e.data);
        if (m.type === 'translated') {
          clearTimeout(timer);
          resolve({ text: m.text, ms: performance.now() - t0 });
        } else if (m.type === 'untranslated' || m.type === 'error' || (m.type === 'warning' && m.kind === 'text_backlog')) {
          clearTimeout(timer);
          reject(new Error(`translation ${m.type}: ${m.reason ?? m.code ?? m.kind}`));
        }
      };
      this.text.send(JSON.stringify({ type: 'text', text: sentence, final: true }));
    });
  }

  speak(text) {
    return new Promise((resolve, reject) => {
      const t0 = performance.now();
      let first = null;
      let delivery = null;
      let bytes = 0;
      const timer = setTimeout(() => reject(new Error('speech timeout')), TIMEOUT_MS);
      this.speech.onmessage = (e) => {
        if (typeof e.data !== 'string') {
          if (first === null) first = performance.now() - t0;
          bytes += e.data.byteLength;
          return;
        }
        const m = JSON.parse(e.data);
        if (m.type === 'speech' && m.op === 'say') delivery = m.result?.delivery;
        else if (m.type === 'error') {
          clearTimeout(timer);
          reject(new Error(`speech: ${m.code}`));
        } else if (m.type === 'ce-event' && m.topic === 'delivery' && m.kind === 'ended' && m.data?.delivery === delivery) {
          clearTimeout(timer);
          if (m.data.outcome !== 'completed') return reject(new Error(`speech ended: ${m.data.outcome}`));
          resolve({ firstMs: first, allMs: performance.now() - t0, bytes });
        }
      };
      this.speech.send(JSON.stringify({ type: 'speech-say', text, lang: VOICE }));
    });
  }

  async run(until) {
    let i = this.n;
    // Start spread over the first pause so people do not all begin at once.
    await sleep(Math.random() * THINK * 1000);
    while (performance.now() < until) {
      const sentence = SENTENCES[i++ % SENTENCES.length];
      try {
        const t = await this.translate(sentence);
        this.stats.translate.push(t.ms);
        const s = await this.speak(t.text);
        if (s.firstMs !== null) this.stats.firstAudio.push(s.firstMs);
        this.stats.audioS += s.bytes / 2 / 24_000;
        this.stats.done++;
      } catch (e) {
        this.stats.failures[e.message] = (this.stats.failures[e.message] ?? 0) + 1;
      }
      if (THINK > 0) await sleep(-Math.log(1 - Math.random()) * THINK * 1000);
    }
  }

  close() {
    for (const ws of [this.text, this.speech]) {
      try {
        ws?.close();
      } catch {
        /* closed */
      }
    }
  }
}

const results = [];
for (const n of PEOPLE) {
  const stats = { translate: [], firstAudio: [], failures: {}, done: 0, audioS: 0 };
  const people = Array.from({ length: n }, (_, i) => new Person(i, stats));
  const opened = await Promise.allSettled(people.map((p) => p.open()));
  const openFailures = opened.filter((r) => r.status === 'rejected').length;
  const openReasons = {};
  for (const r of opened) if (r.status === 'rejected') openReasons[r.reason.message] = (openReasons[r.reason.message] ?? 0) + 1;
  const live = people.filter((_, i) => opened[i].status === 'fulfilled');
  const before = procStats();
  let peakRss = before?.rssMb ?? 0;
  const sampler = setInterval(() => {
    const s = procStats();
    if (s) peakRss = Math.max(peakRss, s.rssMb);
  }, 500);
  const t0 = performance.now();
  await Promise.all(live.map((p) => p.run(t0 + SECONDS * 1000)));
  const wall = (performance.now() - t0) / 1000;
  clearInterval(sampler);
  const after = procStats();
  for (const p of people) p.close();
  const r = {
    people: n,
    open_failures: openFailures,
    ...(openFailures ? { open_failure_reasons: openReasons } : {}),
    sentences: stats.done,
    sentences_per_min: Math.round((stats.done / wall) * 60),
    failures: stats.failures,
    translate_ms: { p50: pct(stats.translate, 0.5), p95: pct(stats.translate, 0.95), max: pct(stats.translate, 1) },
    first_audio_ms: { p50: pct(stats.firstAudio, 0.5), p95: pct(stats.firstAudio, 0.95), max: pct(stats.firstAudio, 1) },
    audio_s: Math.round(stats.audioS),
    bridge: before && after ? { rss_mb_peak: Math.round(peakRss), cpu_cores_avg: +((after.cpuS - before.cpuS) / wall).toFixed(2) } : null,
  };
  results.push(r);
  console.log(JSON.stringify(r));
  await sleep(1000);
}

const summary = { url: URL_, from: FROM, to: TO, voice: VOICE, seconds: SECONDS, think_s: THINK, results };
if (args.out) fs.writeFileSync(args.out, JSON.stringify(summary, null, 2) + '\n');
// Sockets refused mid-handshake can keep the event loop alive.
process.exit(0);
