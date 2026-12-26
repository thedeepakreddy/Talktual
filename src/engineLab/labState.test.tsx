import { describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { initialLabState, labReducer, MAX_EVENTS, type LabState } from './labState';
import { EnginePage } from '../pages/EnginePage';
import type { WebSocketLike } from '../lib/ceSpeech';

vi.mock('../lib/audio', () => ({ getMic: vi.fn(), setMicEnabled: vi.fn(), audioContext: vi.fn() }));

/** A real message sequence recorded from the bridge (scripted adapter, synthetic signal). */
const RECORDED = readFileSync(join(__dirname, '__fixtures__/bridge-session.jsonl'), 'utf8')
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l));

/**
 * A real bridge session with Phase 10 conversation assembly (scripted ASR: "hello world again"),
 * recorded from the bridge test `a_conversation_attributes_turns_to_the_speakers_the_user_names`:
 * Alice speaks from the first audio, Bob from half-way; two refused speaker messages.
 */
const RECORDED_CONVERSATION = readFileSync(join(__dirname, '__fixtures__/bridge-conversation-session.jsonl'), 'utf8')
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l));

/** A real bridge session with Phase 5 semantics (scripted ASR: "set a timer for twenty five minutes"). */
const RECORDED_SEMANTIC = readFileSync(join(__dirname, '__fixtures__/bridge-semantic-session.jsonl'), 'utf8')
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l));

const INFO = {
  type: 'info',
  protocol: 1,
  recognizers: [{ adapter: 'ce.asr.scripted', streaming: true, partial_results: true, endpointing: true, punctuation: false, casing: false, word_timestamps: false, score_semantics: null, model: null }],
  health: { state: 'running', overall: { status: 'healthy' }, open_sessions: 0, metrics: { events_dispatched: 3, recognitions_started: 0 } },
};

function replay(msgs: unknown[], from: LabState = initialLabState): LabState {
  return msgs.reduce<LabState>((s, msg, i) => labReducer(s, { type: 'message', msg, at: i }), labReducer(from, { type: 'session-start' }));
}

describe('Engine Lab state (recorded bridge session)', () => {
  it('fills a slice for every phase from real bridge messages', () => {
    const s = replay([INFO, { type: 'ready', adapter: 'ce.asr.scripted', model: null, segmentation: 'continuous' }, ...RECORDED]);
    // Phase 1
    expect(s.health.state).toBe('running');
    expect(s.sessionState).toBe('active');
    expect(s.metrics.recognitions_started).toBeGreaterThanOrEqual(1);
    // Phase 2
    expect(s.streamState).toBe('closed');
    expect(s.format.device.sample_format).toBe('i16');
    expect(s.audio.counters.frames).toBeGreaterThan(0);
    // Phase 3
    expect(s.segments[0]).toMatchObject({ segment: 0, reason: 'stream_end' });
    expect(s.analysis.algorithm.vad).toBe('ce.vad.spectral');
    expect(s.activity).toBe(false); // ended inactive
    // Phase 4
    expect(s.revisions).toBeGreaterThanOrEqual(4);
    expect(s.finals[0]).toMatchObject({ status: 'cancelled', reason: 'reset', text: 'hello' });
    expect(s.running).toBe(false);
    // Event log: newest first, content flagged, no transcript text in summaries.
    expect(s.events[0].sequence).toBeGreaterThan(s.events[s.events.length - 1].sequence);
    const tr = s.events.find((e) => e.kind === 'transcript')!;
    expect(tr.privacy).toBe('content');
    expect(s.events.map((e) => e.summary).join(' ')).not.toContain('hello');
  });

  it('keeps the event log bounded and handles partials, conditions and errors', () => {
    let s = labReducer(initialLabState, { type: 'session-start' });
    for (let i = 0; i < MAX_EVENTS + 50; i++) {
      s = labReducer(s, { type: 'message', at: i, msg: { type: 'ce-event', sequence: i, topic: 'analysis', kind: 'condition_changed', privacy: 'operational', data: { condition: 'clipping', active: i % 2 === 0 } } });
    }
    expect(s.events).toHaveLength(MAX_EVENTS);
    expect(s.conditions).toEqual([]); // last event switched it off
    s = labReducer(s, { type: 'message', at: 0, msg: { type: 'ce-event', sequence: 1, topic: 'speech', kind: 'transcript', privacy: 'content', data: { status: 'partial', revision: 0, text: { committed: 'GOOD', provisional: 'MORNING' }, meta: { utterance: 0 } } } });
    expect([s.committed, s.provisional]).toEqual(['GOOD', 'MORNING']);
    s = labReducer(s, { type: 'message', at: 0, msg: { type: 'error', code: 'language-unsupported', message: 'x', fatal: true } });
    expect(s.error).toContain('language-unsupported');
    expect(s.running).toBe(false);
  });
});

describe('Engine Lab state (Phase 5, recorded bridge session)', () => {
  it('tracks observations by id through new → updated → finalized and retraction', () => {
    const s = replay(RECORDED_SEMANTIC);
    const duration = s.observations.find((o) => o.label === 'duration')!;
    expect(duration).toMatchObject({ status: 'final', epistemic: 'observation', mention: 'twenty five minutes', value: '1500 s', change: 'finalized' });
    // The provisional "twenty" number was retracted when the duration appeared.
    expect(s.observations.find((o) => o.label === 'number')?.status).toBe('retracted');
    const act = s.observations.find((o) => o.kind === 'act')!;
    expect(act.label).toBe('act: request');
    expect(act.epistemic).toBe('hypothesis');
    // One line per observation id (latest version).
    expect(new Set(s.observations.map((o) => o.id)).size).toBe(s.observations.length);
    expect(s.semantic.capabilities.adapter).toBe('ce.semantic.rules');
    // The event log flags observations as content and never repeats their text.
    const obs = s.events.filter((e) => e.topic === 'semantic' && e.kind === 'observation');
    expect(obs.length).toBeGreaterThan(0);
    expect(obs.every((e) => e.privacy === 'content')).toBe(true);
    expect(s.events.map((e) => e.summary).join(' ')).not.toMatch(/twenty|minutes/i);
    expect(s.events.find((e) => e.kind === 'context')?.privacy).toBe('operational');
  });
});

describe('Engine Lab state (Phase 10, recorded bridge session)', () => {
  it('folds speakers, segments and turns by id and keeps labels and text out of the log', () => {
    const s = replay(RECORDED_CONVERSATION);
    const c = s.conversation!;
    expect(c.generation).toBe(0);
    expect(c.speakers.map((x) => x.label)).toEqual(['Alice', 'Bob']);
    expect(c.speakers.every((x) => x.status === 'active' && x.source === 'user_assertion')).toBe(true);
    const [alice, bob] = c.speakers.map((x) => x.id);
    // Latest revision per segment, newest first: Bob's half, then Alice's.
    expect(new Set(c.segments.map((g) => g.id)).size).toBe(c.segments.length);
    expect(c.segments.map((g) => [g.speaker, g.status])).toEqual([
      [bob, 'closed'],
      [alice, 'closed'],
    ]);
    expect(c.segments[1].start).toBe(c.origin);
    expect(c.segments[0].start).toBe(c.segments[1].end);
    expect(c.turns.map((t) => [t.speaker, t.status, t.boundary])).toEqual([
      [bob, 'ended', 'confirmed'],
      [alice, 'ended', 'confirmed'],
    ]);
    expect(c.ended).toBe('stopped');
    expect(c.counters.unknown_segments).toBe(0);
    expect(s.conversationStatus.counters.assertions).toBeGreaterThanOrEqual(1);
    // Labels are personal data and transcripts content: neither reaches the log.
    const conv = s.events.filter((e) => e.topic === 'conversation');
    expect(conv.find((e) => e.kind === 'speaker')?.privacy).toBe('personal');
    expect(conv.find((e) => e.kind === 'started')?.privacy).toBe('operational');
    expect(conv.map((e) => e.summary).join(' ')).not.toMatch(/Alice|Bob|hello/);
    expect(conv.find((e) => e.kind === 'segment')?.summary).toMatch(/^segment \d+ rev \d+ · u0\.\d (open|closed) · spk-\d+ by user assertion$/);
    // A refused speaker message is reported, not fatal.
    expect(s.error).toMatch(/^bridge\.bad_message/);
  });

  it('retracts, resets and limits the conversation slice', () => {
    const ev = (kind: string, data: object, sequence = 1) => ({ type: 'ce-event', sequence, topic: 'conversation', kind, privacy: 'personal', data });
    let s = replay([
      ev('started', { generation: 2, config_fingerprint: 'x', schema_version: 1 }),
      ev('segment', { id: 4, revision: 0, utterance: 1, part: 0, status: 'open', time_range: [5e9, 6e9], attribution: { kind: 'unknown', reason: 'no_evidence' } }),
      ev('turn', { id: 9, revision: 0, speaker: null, start: 5e9, end: null, status: 'open', boundary: 'provisional', kind: { kind: 'regular' }, segments: [4] }),
      ev('overlap', { id: 1, revision: 0, start: 5.5e9, end: null, participants: [{ kind: 'unknown', reason: 'no_evidence' }, { kind: 'speaker', speaker: 3 }], segments: [4, 5], status: 'open' }),
      ev('limit_reached', { kind: 'speakers', capacity: 16 }),
    ]);
    expect(s.conversation!.segments[0]).toMatchObject({ id: 4, speaker: null, unknown: 'no_evidence' });
    expect(s.conversation!.overlaps[0].speakers).toEqual([null, 3]);
    expect(s.conversation!.limits).toEqual(['speakers']);
    expect(s.conversation!.origin).toBe(5e9);
    s = replay([ev('segment', { id: 4, revision: 1, utterance: 1, part: 0, status: 'retracted', time_range: [5e9, 6e9], attribution: { kind: 'unknown', reason: 'no_evidence' } }), ev('corrected', { target: { kind: 'segment', id: 4 }, kind: 'retracted', superseded_revision: 0, revision: 1 })], s);
    expect(s.conversation!.segments).toEqual([]);
    expect(s.conversation!.corrections).toBe(1);
    s = replay([ev('reset', { generation: 3, reason: 'requested' })], s);
    expect(s.conversation).toMatchObject({ generation: 3, segments: [], turns: [], overlaps: [], speakers: [] });
    // A new test session starts with no conversation.
    expect(labReducer(s, { type: 'session-start' }).conversation).toBeNull();
  });
});

class FakeSocket implements WebSocketLike {
  binaryType = 'blob';
  readyState = 0;
  sent: (string | ArrayBufferLike)[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: (() => void) | null = null;
  send(d: string | ArrayBufferLike) {
    this.sent.push(d);
  }
  close() {
    this.readyState = 3;
  }
  push(m: unknown) {
    this.onmessage?.({ data: JSON.stringify(m) });
  }
}

describe('Engine Lab page', () => {
  it('connects, runs a push-to-talk test and shows all four phases', async () => {
    const sock = new FakeSocket();
    const capture = { sampleRate: 48000, stop: vi.fn() };
    render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => sock, startCapture: async () => capture }} />);
    expect(screen.getByRole('heading', { name: 'Engine Lab' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => {
      sock.readyState = 1;
      sock.onopen?.();
    });
    expect(JSON.parse(sock.sent[0] as string)).toEqual({ type: 'info' });
    act(() => sock.push(INFO));
    expect(screen.getByText(/Connected · 1 recognizer/)).toBeTruthy();

    await act(async () => {
      fireEvent.pointerDown(screen.getByRole('button', { name: 'Hold to talk' }));
    });
    const start = JSON.parse(sock.sent[1] as string);
    expect(start).toMatchObject({ type: 'start', lang: 'en-US', sampleRate: 48000, segmentation: 'continuous', diagnostics: true, analysis: true, semantics: true });
    act(() => {
      sock.push({ type: 'ready', adapter: 'ce.asr.scripted', model: null, segmentation: 'continuous' });
      RECORDED.forEach((m) => sock.push(m));
    });
    for (const title of [/^Phase 1 ·/, /^Phase 2 ·/, /^Phase 3 ·/, /^Phase 4 ·/, /^Phase 10 ·/, /CE event log/]) {
      expect(screen.getByRole('heading', { name: title })).toBeTruthy();
    }
    expect(screen.getByText('ce.vad.spectral')).toBeTruthy();
    expect(within(screen.getByRole('list', { name: 'Final utterances' })).getByText(/cancelled \(reset\)/)).toBeTruthy();
    expect(screen.getAllByText(/16000 Hz/).length).toBeGreaterThan(0);
    expect(screen.getByText(/healthy/)).toBeTruthy();
    expect(screen.getAllByText('transcript').length).toBeGreaterThan(0);
  });

  it('shows Phase 5 observations and sends confirmations and context resets', async () => {
    const sock = new FakeSocket();
    const capture = { sampleRate: 16000, stop: vi.fn() };
    render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => sock, startCapture: async () => capture }} />);
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => {
      sock.readyState = 1;
      sock.onopen?.();
      sock.push(INFO);
    });
    await act(async () => {
      fireEvent.pointerDown(screen.getByRole('button', { name: 'Hold to talk' }));
    });
    act(() => {
      sock.push({ type: 'ready', adapter: 'ce.asr.scripted', model: null, segmentation: 'continuous' });
      // Everything up to (not including) the end, so the session is still running.
      RECORDED_SEMANTIC.filter((m) => m.type !== 'end').forEach((m) => sock.push(m));
    });
    expect(screen.getByRole('heading', { name: /Phase 5/ })).toBeTruthy();
    const list = screen.getByRole('list', { name: 'Semantic observations' });
    expect(within(list).getByText(/twenty five minutes/)).toBeTruthy();
    expect(within(list).getByText(/1500 s/)).toBeTruthy();
    fireEvent.click(within(list).getByRole('button', { name: 'Confirm duration' }));
    const sent = sock.sent.filter((m): m is string => typeof m === 'string').map((m) => JSON.parse(m));
    const confirm = sent.find((m) => m.type === 'confirm');
    expect(confirm.observation).toMatch(/^u0\.entity\./);
    fireEvent.click(screen.getByRole('button', { name: 'Clear context' }));
    expect(JSON.parse(sock.sent[sock.sent.length - 1] as string)).toEqual({ type: 'reset-context' });
  });

  it('starts a conversation with a speaker, shows turns and sends speaker changes', async () => {
    const sock = new FakeSocket();
    const capture = { sampleRate: 16000, stop: vi.fn() };
    render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => sock, startCapture: async () => capture }} />);
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => {
      sock.readyState = 1;
      sock.onopen?.();
      sock.push(INFO);
    });
    expect(screen.getByRole('switch', { name: 'Assemble the conversation (Phase 10)' }).getAttribute('aria-checked')).toBe('true');
    fireEvent.change(screen.getByRole('textbox', { name: 'Who is speaking' }), { target: { value: '  Alice ' } });
    await act(async () => {
      fireEvent.pointerDown(screen.getByRole('button', { name: 'Hold to talk' }));
    });
    const sent = () => sock.sent.filter((m): m is string => typeof m === 'string').map((m) => JSON.parse(m));
    expect(sent().find((m) => m.type === 'start')).toMatchObject({ conversation: true, speaker: 'Alice' });
    act(() => {
      sock.push({ type: 'ready', adapter: 'ce.asr.scripted', model: null, segmentation: 'continuous' });
      // Up to Bob's assertion, still running.
      RECORDED_CONVERSATION.slice(0, 20).forEach((m) => sock.push(m));
    });
    const turns = screen.getByRole('list', { name: 'Turns' });
    expect(within(turns).getByText('Alice')).toBeTruthy();
    expect(within(turns).getByText(/0\.0 s – … · regular · open \(provisional\)/)).toBeTruthy();
    expect(within(screen.getByRole('list', { name: 'Speaker segments' })).getByText(/Alice by user assertion · open/)).toBeTruthy();
    fireEvent.change(screen.getByRole('textbox', { name: 'Who is speaking' }), { target: { value: 'Bob' } });
    fireEvent.click(screen.getByRole('button', { name: 'Speaking now' }));
    expect(sent().at(-1)).toEqual({ type: 'speaker', label: 'Bob' });
    fireEvent.click(screen.getByRole('button', { name: 'Now Alice speaks' }));
    expect(sent().at(-1)).toEqual({ type: 'speaker', label: 'Alice' });
    fireEvent.click(screen.getByRole('button', { name: 'Nobody known' }));
    expect(sent().at(-1)).toEqual({ type: 'speaker', unknown: true });
    fireEvent.click(screen.getByRole('button', { name: 'Clear' }));
    expect(sent().at(-1)).toEqual({ type: 'speaker' });
    // An empty name cannot be asserted.
    fireEvent.change(screen.getByRole('textbox', { name: 'Who is speaking' }), { target: { value: '   ' } });
    expect((screen.getByRole('button', { name: 'Speaking now' }) as HTMLButtonElement).disabled).toBe(true);
    act(() => RECORDED_CONVERSATION.slice(20).forEach((m) => sock.push(m)));
    expect(screen.getByText('ended (stopped)')).toBeTruthy();
    expect(within(screen.getByRole('list', { name: 'Turns' })).getAllByText(/ended \(confirmed\)/)).toHaveLength(2);
    expect((screen.getByRole('button', { name: 'Nobody known' }) as HTMLButtonElement).disabled).toBe(true);
  });

  it('explains when the bridge cannot be reached', () => {
    const sock = new FakeSocket();
    render(<EnginePage language={{ code: 'es', bcp47: 'es-ES' }} deps={{ openSocket: () => sock }} />);
    expect(screen.getByText(/English only/)).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => sock.onerror?.());
    expect(screen.getByRole('alert').textContent).toMatch(/not reachable/);
  });
});
