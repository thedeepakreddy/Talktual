import { afterEach, describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { initialLabState, labReducer, type LabState } from './labState';
import { browserPlayer, type PcmPlayer } from './phases6to9';
import { EnginePage } from '../pages/EnginePage';
import type { WebSocketLike } from '../lib/ceSpeech';

/* eslint-disable @typescript-eslint/no-explicit-any */

vi.mock('../lib/audio', () => ({ getMic: vi.fn(), setMicEnabled: vi.fn(), audioContext: vi.fn() }));

const recorded = (name: string): any[] =>
  readFileSync(join(__dirname, `__fixtures__/bridge-${name}-session.jsonl`), 'utf8')
    .trim()
    .split('\n')
    .map((l) => JSON.parse(l));

// Real bridge sessions (scripted recognizer), recorded from the bridge tests in `tests/phases6_9.rs`:
/** `the_phrasebook_translates_its_sentences_and_nothing_else`: two sentences it knows, two it does not. */
const TRANSLATION = recorded('translation');
/** `a_pipeline_runs_every_stage_and_survives_reset_and_restart`. */
const PIPELINE = recorded('pipeline');
/** `speech_is_paused_corrected_interrupted_and_cancelled`: six texts, spoken as tones. */
const SPEECH = recorded('speech');
/** Phase 10, two speakers (see `labState.test.tsx`). */
const CONVERSATION = recorded('conversation');

const replay = (msgs: any[], from: LabState = initialLabState) => msgs.reduce<LabState>((s, msg, i) => labReducer(s, { type: 'message', msg, at: i }), from);
const upTo = (msgs: any[], pred: (m: any) => boolean) => msgs.slice(0, msgs.findIndex(pred) + 1);
const event = (topic: string, kind: string, data: object) => ({ type: 'ce-event', topic, kind, data, sequence: 1, privacy: 'operational' });
const result = (utterance: number, sequence: number, text: string, state = 'provisional') =>
  event('translation', 'result', { sequence, state, source: { utterance, revision: sequence }, target: 'es', text, flags: [], provenance: { adapter: 'a' } });

describe('Phase 6 state', () => {
  it('shows translations and says which sentences have none (recorded)', () => {
    const t = replay(TRANSLATION).phases.translation!;
    expect(t.lines.map((l) => [l.utterance, l.text, l.missing])).toEqual([
      [3, '', 'no_coverage'],
      [2, '¿Está abierta la piscina hoy?', null],
      [1, '', 'no_coverage'],
      [0, 'Buenas noches', null],
    ]);
    expect(t.lines[3]).toMatchObject({ state: 'final', target: 'es', adapter: 'ce.translate.memory' });
    expect(t.ended).toBe('source_ended');
    expect(t.status.counters.results).toBe(2);
  });

  it('keeps the highest sequence per utterance and drops what is withdrawn', () => {
    const started = event('translation', 'started', { status: { target: 'es' } });
    let s = replay([started, result(0, 1, 'b'), result(0, 0, 'a'), result(1, 0, 'x'), result(1, 1, 'y')]);
    expect(s.phases.translation!.lines.map((l) => l.text)).toEqual(['y', 'b']);
    // Withdrawn up to sequence 0: a later one stays. Without a sequence: all of it.
    s = replay([event('translation', 'withdrawn', { utterance: 1, through_sequence: 0, reason: 'reset' })], s);
    expect(s.phases.translation!.lines.map((l) => l.text)).toEqual(['y', 'b']);
    s = replay([event('translation', 'withdrawn', { utterance: 1, through_sequence: null, reason: 'reset' })], s);
    expect(s.phases.translation!.lines.map((l) => l.text)).toEqual(['b']);
    // A restarted stage counts utterances from 0 again.
    s = replay([started, result(0, 0, 'new')], s);
    expect(s.phases.translation!.lines.map((l) => l.text)).toEqual(['new']);
    expect(labReducer(s, { type: 'session-start' }).phases.translation).toBeNull();
  });

  it('does not list silence as untranslatable', () => {
    const s = replay([event('translation', 'unavailable', { utterance: 0, revision: 0, reason: 'empty_source', adapters: [] })]);
    expect(s.phases.translation!.lines).toEqual([]);
  });
});

describe('Phase 7 state', () => {
  it('follows stages, reset, restart and the end (recorded)', () => {
    const p = (s: LabState) => s.phases.pipeline!;
    const reset = p(replay(upTo(PIPELINE, (m) => m.kind === 'pipeline_reset')));
    expect([reset.epoch, reset.resetEpoch]).toEqual([1, 1]);
    expect(reset.stages.map((x) => [x.kind, x.state])).toEqual([
      ['analysis', 'running'],
      ['recognition', 'running'],
      ['semantics', 'running'],
      ['translation', 'running'],
    ]);
    const s = replay(PIPELINE);
    expect([p(s).epoch, p(s).resetEpoch]).toEqual([2, 0]);
    expect(p(s).stops.map((x) => [x.epoch, x.reason])).toEqual([
      [2, 'source_ended'],
      [1, 'restart'],
    ]);
    expect(p(s).stages.map((x) => x.state)).toEqual(['ended', 'ended', 'ended', 'ended']);
    expect(p(s).status.stop_mode).toBe('drain');
    // The restarted translation counts from 0 again, so only its lines are left.
    expect(s.phases.translation!.lines.map((l) => l.text)).toEqual(['[es] GOOD EVENING', '[es] ONE TWO THREE']);
    expect(labReducer(s, { type: 'session-start' }).phases.pipeline).toBeNull();
  });

  it('shows a degraded stage, missed deadlines and a failure', () => {
    const s = replay([
      event('orchestration', 'stage_started', { epoch: 1, stage: 'recognition', generation: 1 }),
      event('orchestration', 'stage_degraded', { epoch: 1, stage: 'translation', fault: 'unsupported', code: 'translation.unsupported_pair' }),
      event('orchestration', 'deadline_missed', { stage: 'recognition', utterance: 0, latency_ms: 40, budget_ms: 1 }),
      event('orchestration', 'pipeline_failed', { epoch: 1, stage: 'recognition', fault: 'internal', error: { code: 'speech.failed' } }),
    ]).phases.pipeline!;
    expect(s.stages).toMatchObject([
      { kind: 'recognition', state: 'running' },
      { kind: 'translation', state: 'degraded', detail: 'translation.unsupported_pair' },
    ]);
    expect(s.misses).toEqual([{ stage: 'recognition', utterance: 0, latencyMs: 40, budgetMs: 1 }]);
    expect(s.failed).toBe('recognition: speech.failed');
  });
});

describe('Phase 9 state', () => {
  it('lists deliveries with their outcome (recorded)', () => {
    const v = replay(SPEECH).phases.speech!;
    expect(v.scripted).toBe(true);
    expect(v.synthesizer).toBe('ce.delivery.scripted');
    expect(v.deliveries.map((d) => [d.n, d.state])).toEqual([
      [5, 'cancelled'],
      [4, 'skipped'],
      [3, 'completed'],
      [2, 'interrupted'],
      [1, 'superseded'],
    ]);
    expect(v.deliveries[4]).toMatchObject({ key: 'line', revision: 1, totalMs: 3000 });
    const paused = replay(upTo(SPEECH, (m) => m.kind === 'playback_paused')).phases.speech!;
    expect(paused.deliveries[0].state).toBe('paused');
  });

  it('outlives a recognition session, but not the connection', () => {
    let s = replay(upTo(SPEECH, (m) => m.kind === 'playback_started'));
    s = labReducer(s, { type: 'session-start' });
    expect(s.phases.speech).toMatchObject({ ended: null, deliveries: [{ state: 'playing' }] });
    expect(replay([event('delivery', 'output_ended', { reason: 'stopped', status: { counters: {} } })], s).phases.speech!.ended).toBe('stopped');
    expect(labReducer(s, { type: 'disconnected' }).phases.speech!.ended).toBe('disconnected');
  });
});

it('keeps translated text out of the event log', () => {
  const log = [...replay(TRANSLATION).events, ...replay(PIPELINE).events, ...replay(SPEECH).events].map((e) => `${e.kind} ${e.summary}`);
  expect(log.join('\n')).not.toMatch(/buenas|piscina|\[es\]/i);
  expect(log).toContain('unavailable utterance 1 rev 4: no coverage');
  expect(log).toContain('pipeline_stopped epoch 1 (restart): recognition clean, semantics clean, translation clean, analysis clean');
  expect(log).toContain('ended completed after 90 ms');
});

/** One audio frame of the bridge: position, then samples. */
function frame(position: number, samples: number[]): ArrayBuffer {
  const b = new ArrayBuffer(8 + samples.length * 2);
  const v = new DataView(b);
  v.setBigUint64(0, BigInt(position), true);
  samples.forEach((x, i) => v.setInt16(8 + i * 2, x, true));
  return b;
}

class FakeContext {
  currentTime = 10;
  destination = {};
  played: { at: number; samples: number[]; rate: number; stopped: boolean }[] = [];
  createBuffer(_c: number, n: number, rate: number) {
    const data = new Float32Array(n);
    return { rate, data, getChannelData: () => data };
  }
  createBufferSource() {
    const line = { at: -1, samples: [] as number[], rate: 0, stopped: false };
    return {
      buffer: null as any,
      connect: () => undefined,
      disconnect: () => undefined,
      onended: null,
      start(this: any, at: number) {
        Object.assign(line, { at, samples: Array.from(this.buffer.data as Float32Array), rate: this.buffer.rate });
        ctx.played.push(line);
      },
      stop: () => void (line.stopped = true),
    };
  }
}
let ctx = new FakeContext();

describe('Phase 9 playback', () => {
  it('schedules frames by their position, so silence that was not sent stays silent', () => {
    ctx = new FakeContext();
    const p = browserPlayer(() => ctx as unknown as AudioContext);
    p.push(frame(0, [16384, -32768]), 1000);
    p.push(frame(2, [0, 1]), 1000);
    p.push(frame(500, [1, 1]), 1000);
    const [a, b, c] = ctx.played;
    expect(a.samples).toEqual([0.5, -1]);
    expect(a.rate).toBe(1000);
    expect(a.at).toBeGreaterThan(ctx.currentTime);
    expect(b.at - a.at).toBeCloseTo(0.002);
    expect(c.at - a.at).toBeCloseTo(0.5);
    p.close();
    expect(ctx.played.every((x) => x.stopped)).toBe(true);
  });

  it('starts afresh when a frame comes too late or lies too far ahead', () => {
    ctx = new FakeContext();
    const p = browserPlayer(() => ctx as unknown as AudioContext);
    p.push(frame(0, [1]), 1000);
    const lead = ctx.played[0].at - ctx.currentTime;
    ctx.currentTime += 5; // the network stalled
    p.push(frame(100, [1]), 1000);
    expect(ctx.played[1].at - ctx.currentTime).toBeCloseTo(lead);
    p.push(frame(9000, [1]), 1000);
    expect(ctx.played[2].at - ctx.currentTime).toBeCloseTo(lead);
  });
});

class FakeSocket implements WebSocketLike {
  binaryType = 'blob';
  readyState = 1;
  sent: any[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: (() => void) | null = null;
  send(d: string | ArrayBufferLike) {
    if (typeof d === 'string') this.sent.push(JSON.parse(d));
  }
  close() {
    this.readyState = 3;
  }
  push(...msgs: any[]) {
    act(() => msgs.forEach((m) => this.onmessage?.({ data: m instanceof ArrayBuffer ? m : JSON.stringify(m) })));
  }
  last() {
    return this.sent[this.sent.length - 1];
  }
}

const button = (name: string | RegExp) => screen.getByRole('button', { name }) as HTMLButtonElement;
const toggle = (name: RegExp) => screen.getByRole('switch', { name });

/** The page, connected, with a fake bridge, microphone and loudspeaker. */
function page() {
  const sock = new FakeSocket();
  const capture = { sampleRate: 16000, stop: vi.fn() };
  const player = { push: vi.fn(), close: vi.fn() } satisfies PcmPlayer;
  const createPlayer = vi.fn(() => player);
  const view = render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => sock, startCapture: async () => capture, createPlayer }} />);
  fireEvent.click(button('Connect'));
  act(() => sock.onopen?.());
  const start = async () => {
    fireEvent.click(screen.getByRole('radio', { name: 'Hands-free' }));
    await act(async () => void fireEvent.click(button('Start listening')));
    sock.push({ type: 'ready', adapter: 'ce.asr.scripted', model: null, segmentation: 'activity' });
    return sock.sent.find((m) => m.type === 'start');
  };
  return { sock, capture, player, createPlayer, start, view };
}

describe('Engine Lab panels for Phases 6–9', () => {
  afterEach(() => vi.clearAllMocks());

  it('asks for nothing extra by default and says that all of it is test output', async () => {
    const { sock, start, createPlayer } = page();
    const described = (el: HTMLElement) => document.getElementById(el.getAttribute('aria-describedby')!)!.textContent!;
    expect(toggle(/Phase 6/).getAttribute('aria-checked')).toBe('false');
    expect(described(toggle(/Phase 6/))).toMatch(/scripted test output/i);
    expect(toggle(/Phase 7/).getAttribute('aria-checked')).toBe('false');
    const m = await start();
    expect(m).not.toHaveProperty('translation');
    expect(m).not.toHaveProperty('pipeline');
    expect(sock.sent.some((x) => x.type.startsWith('speech'))).toBe(false);
    expect(createPlayer).not.toHaveBeenCalled();
  });

  it('translates with the phrasebook, shows source and translation, and resets and stops', async () => {
    const { sock, start } = page();
    fireEvent.click(toggle(/Phase 6/));
    const m = await start();
    expect(m.translation).toEqual({ adapter: 'ce.translate.memory', target: 'es', source: { policy: 'explicit', language: 'en' } });
    sock.push(...TRANSLATION.filter((x) => x.type !== 'end' && x.kind !== 'stopped' && x.type !== 'ready'));
    const list = within(screen.getByRole('list', { name: 'Test translations' }));
    expect(list.getByText('GOOD EVENING')).toBeTruthy();
    expect(list.getByText('Buenas noches')).toBeTruthy();
    expect(list.getAllByText(/no translation \(no coverage\)/)).toHaveLength(2);
    fireEvent.click(button('Reset translation'));
    expect(sock.last()).toEqual({ type: 'translation-reset' });
    fireEvent.click(button('Stop translation'));
    expect(sock.last()).toEqual({ type: 'translation-stop' });
  });

  it('never shows the words of an earlier test as the source of a new translation', async () => {
    const { sock, start } = page();
    fireEvent.click(toggle(/Phase 6/));
    await start();
    sock.push(...TRANSLATION.filter((x) => x.type !== 'ready')); // "GOOD EVENING" was utterance 0
    await start();
    sock.push(event('translation', 'started', { status: { target: 'es' } }), result(0, 0, '[es] HE'));
    const list = screen.getByRole('list', { name: 'Test translations' });
    expect(list.textContent).toContain('[es] HE');
    expect(list.textContent).not.toContain('GOOD EVENING');
  });

  it('lets the echo translate partials and check the glossary, for Spanish only', async () => {
    const { start } = page();
    fireEvent.click(toggle(/Phase 6/));
    fireEvent.click(screen.getByRole('radio', { name: 'Scripted echo' }));
    fireEvent.click(toggle(/glossary/i));
    fireEvent.click(screen.getByRole('radio', { name: 'French' }));
    expect(screen.queryByRole('switch', { name: /glossary/i })).toBeNull();
    fireEvent.click(screen.getByRole('radio', { name: 'Spanish' }));
    expect(toggle(/glossary/i).getAttribute('aria-checked')).toBe('true');
    expect((await start()).translation).toEqual({
      adapter: 'talktual.scripted-echo',
      target: 'es',
      source: { policy: 'explicit', language: 'en' },
      partials: 'full',
      terminology: 'hospitality-en-es',
    });
  });

  it('runs the stages as one pipeline and resets, restarts and stops it', async () => {
    const { sock, start, capture } = page();
    fireEvent.click(toggle(/Phase 7/));
    fireEvent.click(screen.getByRole('radio', { name: 'Cancel' }));
    fireEvent.change(screen.getByRole('spinbutton', { name: /final transcript/i }), { target: { value: '5' } });
    expect((await start()).pipeline).toEqual({ stop: 'cancel', deadlines: { transcript_final_ms: 5 } });
    sock.push(...upTo(PIPELINE, (m) => m.kind === 'pipeline_reset').filter((m) => m.type !== 'ready'));
    const stages = within(screen.getByRole('table', { name: 'Pipeline stages' }));
    expect(stages.getByRole('row', { name: /translation optional running/ })).toBeTruthy();
    fireEvent.click(button('Reset pipeline'));
    expect(sock.last()).toEqual({ type: 'pipeline-reset' });
    fireEvent.click(button('Restart pipeline'));
    expect(sock.last()).toEqual({ type: 'pipeline-restart' });
    expect(capture.stop).not.toHaveBeenCalled();
    // Stopping it ends the test: the microphone closes at once.
    fireEvent.click(button('Stop pipeline'));
    expect(sock.last()).toEqual({ type: 'pipeline-stop' });
    expect(capture.stop).toHaveBeenCalledTimes(1);
    const rest = PIPELINE.slice(PIPELINE.findIndex((m) => m.kind === 'pipeline_reset') + 1);
    sock.push(...rest);
    expect(screen.getByRole('list', { name: 'Pipeline ends' }).textContent).toMatch(/epoch 1.*restart/i);
    expect(button('Stop pipeline').disabled).toBe(true);
  });

  it('plays texts as test tones, without a microphone', () => {
    const { sock, player, createPlayer, view } = page();
    expect(button('Speak').disabled).toBe(true);
    fireEvent.click(button('Open test loudspeaker'));
    expect(createPlayer).toHaveBeenCalledTimes(1); // inside the click: browsers need a gesture for sound
    expect(sock.last()).toEqual({ type: 'speech-open', audio: 1 });
    sock.push(...upTo(SPEECH, (m) => m.type === 'speech-ready'));
    expect(screen.getByText(/test tones, not speech/i)).toBeTruthy();

    fireEvent.change(screen.getByRole('textbox', { name: 'Text to play' }), { target: { value: ' Hello ' } });
    fireEvent.click(button('Speak'));
    const first = sock.last();
    expect(first).toMatchObject({ type: 'speech-say', text: 'Hello', interrupt: false, utterance: { revision: 1 } });
    fireEvent.change(screen.getByRole('textbox', { name: 'Text to play' }), { target: { value: 'Hello again' } });
    fireEvent.click(button('Correct the last text'));
    expect(sock.last()).toMatchObject({ type: 'speech-say', text: 'Hello again', utterance: { key: first.utterance.key, revision: 2 } });
    fireEvent.click(button('Interrupt with this'));
    expect(sock.last()).toMatchObject({ interrupt: true, utterance: { revision: 1 } });
    expect(sock.last().utterance.key).not.toBe(first.utterance.key);

    const audio = frame(0, [1]);
    sock.push(audio);
    expect(player.push).toHaveBeenCalledWith(audio, 24000);
    sock.push(...upTo(SPEECH, (m) => m.kind === 'playback_started').slice(1));
    expect(screen.getByRole('list', { name: 'Deliveries' }).textContent).toMatch(/playing/);
    for (const [name, control] of [
      ['Pause', 'pause'],
      ['Resume', 'resume'],
      ['Skip', 'skip'],
      ['Silence now', 'interrupt'],
      ['Cancel all', 'cancel_all'],
    ]) {
      fireEvent.click(button(name));
      expect(sock.last()).toEqual({ type: 'speech-control', control: { control } });
    }
    fireEvent.click(button('Close test loudspeaker'));
    expect(sock.last()).toEqual({ type: 'speech-close' });
    sock.push(event('delivery', 'output_ended', { reason: 'stopped', status: { counters: {} } }));
    expect(player.close).toHaveBeenCalled();
    expect(button('Speak').disabled).toBe(true);
    // Leaving the page silences it, too.
    fireEvent.click(button('Open test loudspeaker'));
    const closed = player.close.mock.calls.length;
    view.unmount();
    expect(player.close.mock.calls.length).toBeGreaterThan(closed);
  });

  it('closes the loudspeaker when the bridge refuses it or the connection drops', () => {
    const { sock, player } = page();
    fireEvent.click(button('Open test loudspeaker'));
    sock.push({ type: 'error', code: 'bridge.audio_version', message: 'this bridge sends audio version 1', fatal: false });
    expect(player.close).toHaveBeenCalledTimes(1);
    fireEvent.click(button('Open test loudspeaker'));
    sock.push(SPEECH[0]);
    act(() => sock.onclose?.());
    expect(player.close.mock.calls.length).toBeGreaterThan(1);
    expect(button('Speak').disabled).toBe(true);
  });

  it('says that voice (Phase 8) is not connected and offers nothing', () => {
    page();
    const heading = screen.getByRole('heading', { name: /^Phase 8/ });
    const section = heading.closest('section')!;
    expect(section.textContent).toMatch(/not connected/i);
    expect(section.querySelectorAll('button, input, select')).toHaveLength(0);
  });

  it('lists devices, adapters and the phrasebook on request', () => {
    const { sock } = page();
    fireEvent.click(button('List devices and adapters'));
    expect(sock.last()).toEqual({ type: 'catalog' });
    sock.push({
      type: 'catalog',
      devices: { devices: [{ id: 'd1', name: 'Talktual browser microphone (network)', supports_input: true, supports_output: false }] },
      semantics: [{ adapter: 'ce.semantic.rules', version: '1' }],
      translators: [{ adapter: 'ce.translate.memory', version: '1', pairs: [{ source: 'en', target: 'es' }] }],
      synthesizers: [{ adapter: 'ce.delivery.scripted', version: '1', implementation: 'scripted' }],
      phrases: [
        { source: 'en', target: 'es', text: 'Good evening' },
        { source: 'en', target: 'fr', text: 'Where is the bathroom, please?' },
        { source: 'es', target: 'en', text: 'Buenas noches' },
      ],
    });
    const list = screen.getByRole('list', { name: 'Devices and adapters' }).textContent!;
    for (const id of ['browser microphone', 'ce.semantic.rules', 'ce.translate.memory', 'ce.delivery.scripted']) expect(list).toContain(id);
    expect(list).toMatch(/scripted/);
    // The sentences for the chosen language only.
    const phrases = screen.getByRole('list', { name: 'Phrasebook sentences' }).textContent!;
    expect(phrases).toBe('Good evening');
  });

  it('corrects who said what, and starts the conversation afresh', async () => {
    const { sock, start } = page();
    await start();
    sock.push(...upTo(CONVERSATION, (m) => m.type === 'end').filter((m) => !['end', 'error', 'ready'].includes(m.type) && m.kind !== 'stopped'));
    const correction = () => sock.last();
    const segment = screen.getByRole('combobox', { name: 'Segment' }) as HTMLSelectElement;
    const speaker = screen.getByRole('combobox', { name: 'Speaker' }) as HTMLSelectElement;
    const into = screen.getByRole('combobox', { name: 'Merge into' }) as HTMLSelectElement;
    const ids = Array.from(speaker.options, (o) => [o.textContent, Number(o.value)] as const);
    const alice = ids.find(([n]) => n === 'Alice')![1];
    const bob = ids.find(([n]) => n === 'Bob')![1];
    const name = screen.getByRole('textbox', { name: 'Corrected name' });
    expect(button('Reassign segment').disabled).toBe(true); // no name yet
    fireEvent.change(name, { target: { value: ' Carol ' } });
    fireEvent.click(button('Reassign segment'));
    expect(correction()).toEqual({ type: 'conversation-correct', correction: { kind: 'reassign', segment: Number(segment.value), speaker: { kind: 'label', value: 'Carol' } } });
    fireEvent.click(button('Segment speaker unknown'));
    expect(correction().correction.speaker).toEqual({ kind: 'unknown' });
    fireEvent.change(speaker, { target: { value: String(bob) } });
    fireEvent.click(button('Rename speaker'));
    expect(correction().correction).toEqual({ kind: 'relabel', speaker: bob, label: 'Carol' });
    fireEvent.change(into, { target: { value: String(alice) } });
    fireEvent.click(button('Merge speakers'));
    expect(correction().correction).toEqual({ kind: 'merge', from: bob, into: alice });
    fireEvent.click(button('Retire speaker'));
    expect(correction().correction).toEqual({ kind: 'retire', speaker: bob });
    fireEvent.click(button('Split segment off'));
    expect(correction().correction).toMatchObject({ kind: 'split', segments: [Number(segment.value)], label: 'Carol' });
    fireEvent.click(button('Start the conversation afresh'));
    expect(correction()).toEqual({ type: 'conversation-reset' });
  });
});

/** Found by using the panels of Phases 1–5 and 10 with a real bridge. */
describe('Engine Lab panels of earlier phases', () => {
  it('goes on saying why it could not connect after the browser closes the socket', () => {
    const sock = new FakeSocket();
    render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => sock }} />);
    fireEvent.click(button('Connect'));
    // Browsers report a failed connection as an error and then a close.
    act(() => sock.onerror?.());
    act(() => sock.onclose?.());
    expect(screen.getByRole('alert').textContent).toMatch(/not reachable/);
    fireEvent.click(button('Connect'));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('keeps the finals of two tests apart although both count from 0', async () => {
    const errors = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const { sock, start } = page();
    for (let test = 0; test < 2; test++) {
      await start();
      // The engine's event numbers go on from test to test.
      sock.push(...PIPELINE.filter((m) => m.type !== 'ready').map((m) => (m.sequence ? { ...m, sequence: m.sequence + test * 10_000 } : m)));
    }
    const finals = within(screen.getByRole('list', { name: 'Final utterances' }));
    expect(finals.getAllByText('GOOD EVENING')).toHaveLength(3); // the newest eight finals: two runs of the second test, one of the first
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });
});
