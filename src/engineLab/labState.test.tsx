import { describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { emptyMemory, initialLabState, labReducer, MAX_EVENTS, type LabState } from './labState';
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

/**
 * Two real bridge sessions with Phase 11 memory, recorded from the bridge test
 * `memory_records_the_session_and_rewinds_it_after_the_end` (scripted ASR: "hello world again";
 * Alice speaks): refused requests; record → end (kept) → status → timeline → REWIND (final
 * text, then as it happened) → erase. Then a new session whose consent is withdrawn.
 */
const RECORDED_MEMORY = readFileSync(join(__dirname, '__fixtures__/bridge-memory-session.jsonl'), 'utf8')
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l));
const MEMORY_SPLIT = RECORDED_MEMORY.findIndex((m) => m.code === 'memory.not_found') + 1;
const MEMORY_A = RECORDED_MEMORY.slice(0, MEMORY_SPLIT);
const MEMORY_B = RECORDED_MEMORY.slice(MEMORY_SPLIT);
const memoryAt = (pred: (m: any) => boolean) => MEMORY_A.findIndex(pred); // eslint-disable-line @typescript-eslint/no-explicit-any

/**
 * Two real bridge sessions on one connection with a Phase 12 route policy, recorded from the bridge test
 * `routes_are_decided_reported_and_enforced`: the scripted recognizer fails to load and its circuit opens,
 * then it recovers. Its circuit numbers are local-development values of that test.
 */
const RECORDED_ROUTE = readFileSync(join(__dirname, '__fixtures__/bridge-route-session.jsonl'), 'utf8')
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l));

/**
 * A real bridge session with Phase 13 modalities, recorded from the bridge test
 * `modalities_report_devices_permissions_captions_and_frames` (scripted ASR: "hello world again"):
 * two refused starts, then audio, a described camera (frames wait for both permissions), a repeated
 * frame, a text reader with two results (the second as the Engine Lab sends it, without confidence),
 * a format negotiation and a final caption.
 */
const RECORDED_MODALITY = readFileSync(join(__dirname, '__fixtures__/bridge-modality-session.jsonl'), 'utf8')
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l));
const modalityAt = (pred: (m: any) => boolean, nth = 0) => RECORDED_MODALITY.map((m, i) => (pred(m) ? i : -1)).filter((i) => i >= 0)[nth]; // eslint-disable-line @typescript-eslint/no-explicit-any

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

function replay(msgs: unknown[], from: LabState = initialLabState, memory = false): LabState {
  return msgs.reduce<LabState>((s, msg, i) => labReducer(s, { type: 'message', msg, at: i }), labReducer(from, { type: 'session-start', memory }));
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

describe('Engine Lab state (Phase 11, recorded bridge session)', () => {
  const erasedAt = memoryAt((m) => m.type === 'memory' && m.op === 'erase');

  it('keeps the session after the end, then shows its status, timeline and REWIND windows', () => {
    const s = replay(MEMORY_A.slice(0, erasedAt), initialLabState, true);
    const m = s.memory!;
    expect(m.state).toBe('stopped');
    expect(m.reason).toBe('requested');
    expect(m.generation).toBe(1);
    expect(s.running).toBe(false);
    const st = m.status;
    expect(st.policy).toMatchObject({ purpose: 'rewind', on_full: 'stop', retention: { kind: 'session' } });
    expect(st.retention.erase_on_session_close).toBe(true);
    // Times are shown from the earliest engine time memory holds: the
    // utterance started (audio frame 0) before memory's own start.
    expect(m.origin).toBe(Math.min(st.coverage.from, ...m.timeline!.rows.map((r) => r.time)));
    expect(m.origin).toBe(st.sync[0].segments[0].anchor_time);
    // The whole timeline, in (event time, journal) order, without payloads.
    const rows = m.timeline!.rows;
    expect(rows).toHaveLength(st.records);
    expect(rows.every((r, i) => i === 0 || r.time > rows[i - 1].time || (r.time === rows[i - 1].time && r.seq > rows[i - 1].seq))).toBe(true);
    expect(new Set(rows.map((r) => r.kind))).toEqual(expect.objectContaining({}));
    for (const k of ['speech.transcript', 'conversation.segment', 'conversation.turn', 'audio.stream_state_changed']) expect(rows.some((r) => r.kind === k)).toBe(true);
    expect(rows.find((r) => r.kind === 'speech.transcript')).toMatchObject({ cls: 'transcript', dataClass: 'content', utterance: 0 });
    expect(m.timeline!.gaps.map((g) => g.reason)).toEqual(['not_recorded', 'not_recorded']);
    // The last cursor replayed "as it happened" to its end. It asked for
    // transcripts only, so its spans carry no speaker links.
    expect(m.cursor).toMatchObject({ revisions: 'as_recorded', classes: ['transcript'], state: 'ended' });
    expect(m.replayed).toEqual([expect.objectContaining({ utterance: 0, status: 'final', text: 'hello world again', speakers: [] })]);
    expect(m.window!.policy.purpose).toBe('rewind');
    // The final-text cursor (all classes) linked the span to Alice.
    const latest = replay(MEMORY_A.slice(0, memoryAt((x) => x.type === 'memory' && x.op === 'rewind-seek')), initialLabState, true);
    const alice = latest.conversation!.speakers.find((x) => x.label === 'Alice')!.id;
    expect(latest.memory!.cursor).toMatchObject({ revisions: 'latest', state: 'ended', steps: 4 });
    expect(latest.memory!.replayed).toEqual([expect.objectContaining({ utterance: 0, status: 'final', revision: 3, chain: 4, text: 'hello world again', speakers: [alice] })]);
    // Memory events carry counts only.
    const ev = s.events.filter((e) => e.topic === 'memory');
    expect(ev.map((e) => e.kind).sort()).toEqual(['started', 'stopped']);
    expect(ev.every((e) => e.privacy === 'operational')).toBe(true);
    expect(ev.find((e) => e.kind === 'started')!.summary).toMatch(/^generation 1 · transcript, conversation, lifecycle · retention session · policy [0-9a-f]{16}$/);
    expect(ev.map((e) => e.summary).join(' ')).not.toMatch(/hello/);
  });

  it('replays the text as it grew, window by window', () => {
    let s = labReducer(initialLabState, { type: 'session-start', memory: true });
    const seen: [string, string][] = [];
    MEMORY_A.slice(0, erasedAt).forEach((msg, i) => {
      s = labReducer(s, { type: 'message', msg, at: i });
      if (msg.type === 'memory' && msg.op === 'rewind-step' && msg.result.cursor.revisions === 'as_recorded' && msg.result.transcripts.length) {
        seen.push([s.memory!.replayed[0].text, s.memory!.replayed[0].status]);
      }
    });
    expect(seen.map(([t]) => t)).toEqual(['hello', 'hello world', 'hello world again', 'hello world again']);
    expect(seen.at(-1)![1]).toBe('final');
    // A media reference says the audio was not kept.
    expect(s.memory!.window!.media[0].availability).toEqual({ state: 'unavailable', reason: 'not_retained' });
  });

  it('erases on request, and on withdrawn consent at once', () => {
    let s = replay(MEMORY_A, initialLabState, true);
    expect(s.memory).toMatchObject({ state: 'erased', reason: 'requested', timeline: null, cursor: null, replayed: [] });
    expect(s.memory!.erasure).toMatchObject({ verified: true, remaining: 0 });
    expect(s.error).toMatch(/^memory\.not_found/);
    expect(s.events.find((e) => e.topic === 'memory' && e.kind === 'erased')!.summary).toMatch(/^requested · \d+ record\(s\), verified$/);
    s = replay(MEMORY_B, s, true);
    expect(s.memory).toMatchObject({ state: 'revoked', reason: 'revoked' });
    expect(s.memory!.erasure.verified).toBe(true);
    expect(s.error).toMatch(/^memory\.revoked/);
    expect(s.running).toBe(false);
    // Without the opt-in there is no memory slice, and stray replies are ignored.
    const off = replay(RECORDED_CONVERSATION);
    expect(off.memory).toBeNull();
    expect(labReducer(off, { type: 'message', msg: MEMORY_A[memoryAt((x) => x.type === 'memory' && x.op === 'status')], at: 0 }).memory).toBeNull();
  });

  it('marks kept memory erased when the connection closes, and folds limits and expiry', () => {
    const ev = (kind: string, data: object) => ({ type: 'ce-event', sequence: 1, topic: 'memory', kind, privacy: 'operational', data });
    let s = replay([ev('started', { generation: 2, classes: ['transcript'], retention: { kind: 'bounded', max_ms: 60000 }, policy_fingerprint: 'ab' }), ev('limit_reached', { kind: 'records', capacity: 4096, on_full: 'drop_oldest' }), ev('expired', { records: 3 }), ev('expired', { records: 2 }), ev('quarantined', { seq: 7, failure: 'digest_mismatch' })], initialLabState, true);
    expect(s.memory).toMatchObject({ state: 'recording', generation: 2, limits: ['records'], expired: 5, quarantined: 1 });
    expect(s.events[0].summary).toBe('record 7: digest mismatch');
    expect(s.events.at(-1)!.summary).toMatch(/retention 60000 ms/);
    s = labReducer(s, { type: 'disconnected' });
    expect(s.memory!.state).toBe('closed');
    expect(labReducer(s, { type: 'session-start' }).memory).toBeNull();
  });
});

describe('Engine Lab state (Phase 12, recorded bridge sessions)', () => {
  it('folds decisions, circuits and outcomes, newest first', () => {
    const r = replay(RECORDED_ROUTE).routes!;
    expect(r.decisions.map((d) => [d.id, d.domain, d.selected])).toEqual([
      [2, 'recognition', 'ce.asr.scripted'],
      [1, 'recognition', 'ce.asr.scripted'],
    ]);
    expect(r.decisions[0].candidates).toEqual([{ adapter: 'ce.asr.scripted', eligible: true, reasons: ['preferred'] }]);
    expect(r.circuits).toEqual([{ domain: 'recognition', adapter: 'ce.asr.scripted', state: 'closed', detail: '0 failure(s) in a row' }]);
    expect(r.outcomes.map((o) => [o.id, o.result, o.failure, o.attempts])).toEqual([
      [2, 'success', null, 1],
      [1, 'failure', 'unavailable', 1],
    ]);
    expect(r.counters).toMatchObject({ decided: 2, circuits_opened: 1, recovered: 1, succeeded: 1, failed: 1, fallbacks: 0 });
    expect(r.status.policy.prefer).toEqual(['ce.asr.scripted']);
  });

  it('shows the circuit as it changes and says why in the log, without content', () => {
    const until = (kind: string, nth: number) => {
      const at = RECORDED_ROUTE.map((m, i) => (m.topic === 'route' && m.kind === kind ? i : -1)).filter((i) => i >= 0)[nth];
      return replay(RECORDED_ROUTE.slice(0, at + 1));
    };
    const open = until('circuit_changed', 0);
    expect(open.routes!.circuits[0]).toMatchObject({ state: 'open', detail: 'unavailable' });
    expect(open.events[0].summary).toBe('recognition ce.asr.scripted: closed → open (unavailable)');
    expect(until('circuit_changed', 1).routes!.circuits[0]).toMatchObject({ state: 'half open', detail: '0 probe(s) left' });
    const log = replay(RECORDED_ROUTE).events.filter((e) => e.topic === 'route');
    expect(log.every((e) => e.privacy === 'operational')).toBe(true);
    expect(log.map((e) => e.summary).join(' ')).not.toContain('hello');
    expect(log.find((e) => e.kind === 'decided')?.summary).toBe('recognition 2.0 → ce.asr.scripted');
  });

  it('merges snapshots with events, keeps refusals and fallbacks, and starts empty', () => {
    const ev = (kind: string, data: object, sequence = 1) => ({ type: 'ce-event', sequence, topic: 'route', kind, privacy: 'operational', data });
    const decided = (id: number, revision: number, selected: string | null) => ({
      id,
      revision,
      domain: 'recognition',
      selected,
      candidates: [{ adapter: 'a', eligible: false, reasons: ['denied', 'locality'] }],
      fallback_chain: ['c'],
      snapshot_age_ms: null,
      telemetry_unknown: true,
    });
    const msgs = [
      ev('decided', decided(7, 0, 'b')),
      ev('fallback_used', { domain: 'recognition', from: 'b', to: 'c', reason: 'load_timeout' }),
      ev('decided', decided(7, 1, 'c')),
      ev('saturated', { domain: 'recognition', limit: 'engine_workers', max: 4 }),
      ev('decided', decided(8, 0, null)),
      ev('rejected', { domain: 'recognition', reasons: ['denied', 'locality'] }),
    ];
    const s = replay(msgs);
    expect(s.events[0].summary).toBe('recognition: denied, locality');
    expect(s.routes!.decisions.map((d) => [d.id, d.revision, d.selected])).toEqual([
      [8, 0, null],
      [7, 1, 'c'],
      [7, 0, 'b'],
    ]);
    expect(s.routes!.decisions[0]).toMatchObject({ telemetryUnknown: true, snapshotAgeMs: null, fallbackChain: ['c'] });
    expect(s.routes!.fallbacks).toEqual([{ domain: 'recognition', from: 'b', to: 'c', reason: 'load_timeout' }]);
    expect(s.routes!.limits).toEqual(['recognition: engine workers (4)']);
    expect(s.routes!.counters).toMatchObject({ decided: 2, rejected: 1, fallbacks: 1, saturated: 1 });
    // A snapshot that already counts what the events said does not count it twice.
    const status = { policy: {}, circuits: [], recent_decisions: [decided(7, 0, 'b'), decided(7, 1, 'c'), decided(8, 0, null), decided(9, 0, 'b')], counters: { decided: 3, rejected: 1, decisions_dropped: 2 } };
    const merged = labReducer(s, { type: 'message', at: 9, msg: { type: 'routes', ...status } });
    expect(merged.routes!.decisions.map((d) => d.id)).toEqual([9, 8, 7, 7]);
    expect(merged.routes!.counters).toMatchObject({ decided: 3, rejected: 1, fallbacks: 1, decisions_dropped: 2 });
    expect(labReducer(s, { type: 'message', at: 9, msg: { type: 'status', routes: status } }).routes).toEqual(merged.routes);
    // Sessions without a policy never get a slice.
    expect(replay(RECORDED).routes).toBeNull();
    expect(labReducer(merged, { type: 'session-start' }).routes).toBeNull();
  });
});

describe('Engine Lab state (Phase 13, recorded bridge session)', () => {
  it('folds health, the indicator, devices, permissions, sources, frames, text and captions', () => {
    const m = replay(RECORDED_MODALITY.slice(0, -1)).modality!; // up to the bridge's `end`
    expect(m.generation).toBe(1);
    expect(m.enabled).toEqual(['audio', 'visual_frame', 'ocr', 'captions']);
    expect(m.health).toEqual({ audio: 'idle', visual_frame: 'active', ocr: 'active', captions: 'active' });
    expect(m.capturing).toEqual(['visual_frame']);
    expect(m.permissions).toEqual({ audio: { user: 'granted', platform: 'granted' }, visual_frame: { user: 'granted', platform: 'granted' } });
    expect(m.devices.map((d) => [d.id, d.modality, d.lifecycle, d.stability, d.backend])).toEqual([
      [1, 'audio', 'connected', 'stable', 'talktual-push'],
      [2, 'visual_frame', 'connected', 'session', null],
    ]);
    expect(m.devices[0].formats).toBe('8000–96000 Hz, 1 ch, i16');
    expect(m.devices[1].formats).toBe('rgba8 up to 640×480');
    expect(m.sources.map((x) => [x.id, x.modality, x.state])).toEqual([
      [1, 'visual_frame', 'connected'],
      [2, 'ocr', 'connected'],
    ]);
    expect(m.frames).toEqual([{ source: 1, item: 0, revision: 0, width: 640, height: 480, format: 'rgba8', integrity: 'not provided' }]);
    expect(m.ocr.map((o) => [o.source, o.item, o.frame, o.regions.map((r) => [r.text, r.x, r.y, r.width, r.height, r.confidence])])).toEqual([
      [2, 1, { source: 1, item: 0 }, [['EXIT', 0.5, 0, 0.5, 0.5, null]]],
      [2, 0, { source: 1, item: 0 }, [['EXIT', 0.5, 0, 0.5, 0.5, 0.5]]],
    ]);
    expect(m.captions).toHaveLength(1);
    expect(m.captions[0]).toMatchObject({ utterance: 0, status: 'final', text: 'hello world again', speaker: null });
    expect(m.duplicates).toBe(1);
    expect(m.lastSubmit).toBe('accepted: ocr item 1, revision 0');
    expect(m.negotiated.delivered).toMatchObject({ sample_rate: 16000, channels: 1 });
    expect(m.refusals).toEqual(['modality.permission_not_granted', 'modality.derived_permission', 'modality.invalid_policy', 'bridge.no_modalities']);
    expect(m.limits).toMatchObject({ max_sources: 4, max_frames: 64 });
    expect(m.stopped).toBeNull();
    // Without memory the bridge closes the session after `end`, and its
    // modalities with it: the indicator ends there (no later event says so).
    expect(replay(RECORDED_MODALITY).modality).toMatchObject({ capturing: [], stopped: 'session closed', captions: m.captions });
  });

  it('keeps text read and captions out of the log, and never shows a device name', () => {
    const s = replay(RECORDED_MODALITY);
    const log = s.events.filter((e) => e.topic === 'modality');
    const text = log.map((e) => e.summary).join(' | ');
    expect(text).not.toMatch(/EXIT|hello|world/);
    expect(log.filter((e) => e.privacy === 'content').map((e) => e.summary)).toEqual([
      'captions item 0 rev 0: utterance 0 final',
      'ocr item 1 rev 0: 1 region(s) on frame 1:0',
      'ocr item 0 rev 0: 1 region(s) on frame 1:0',
    ]);
    expect(log.find((e) => e.kind === 'observation' && e.summary.startsWith('visual'))).toMatchObject({ privacy: 'operational', summary: 'visual frame item 0 rev 0: frame 640×480 rgba8' });
    expect(log.find((e) => e.kind === 'device_changed')?.summary).toBe('device 2 (visual frame) connected');
    expect(log.find((e) => e.kind === 'started')?.summary).toBe('generation 1: audio, visual frame, ocr, captions');
    expect(JSON.stringify(s.modality)).not.toContain('Talktual browser microphone');
  });

  it('shows a visual source blocked until both answers are in', () => {
    const upto = (i: number) => replay(RECORDED_MODALITY.slice(0, i + 1)).modality!;
    const blocked = modalityAt((m) => m.topic === 'modality' && m.kind === 'health' && m.data.health.health === 'blocked', 1);
    expect(upto(blocked).health.visual_frame).toBe('blocked (you: granted, platform: unknown)');
    expect(upto(blocked).capturing).toEqual(['audio']);
    const both = modalityAt((m) => m.topic === 'modality' && m.kind === 'capturing' && m.data.modalities.includes('visual_frame'));
    expect(upto(both).capturing).toEqual(['audio', 'visual_frame']);
    expect(replay(RECORDED_MODALITY.slice(0, both + 1)).events[0].summary).toBe('capturing audio, visual frame');
  });

  it('ends the indicator on stop, starts a new generation empty and keeps sessions without modalities empty', () => {
    const ev = (kind: string, data: object, privacy = 'operational', sequence = 900) => ({ type: 'ce-event', sequence, topic: 'modality', kind, privacy, data: { modality_event: kind, ...data } });
    const s = replay(RECORDED_MODALITY.slice(0, -1)); // still open
    // Later messages of the same session (no new start).
    const fold = (msgs: unknown[], from: LabState) => msgs.reduce<LabState>((st, msg, i) => labReducer(st, { type: 'message', msg, at: 1000 + i }), from);
    const caption = (revision: number, status: string, text: string) =>
      ev('observation', { modality: 'captions', item: 5, revision, origin: { origin: 'stream', stream: 'x' }, payload: { kind: 'caption', stream: 'x', utterance: 5, status, text, speaker: 3 } }, 'content');
    // Only a newer revision replaces a caption.
    const later = fold([caption(1, 'final', 'two'), caption(0, 'partial', 'one')], s);
    expect(later.modality!.captions.map((c) => c.utterance)).toEqual([5, 0]);
    expect(later.modality!.captions.find((c) => c.utterance === 5)).toMatchObject({ revision: 1, status: 'final', text: 'two', speaker: 3 });
    const more = fold(
      [
        ev('gap', { source: 1, from_sequence: 2, to_sequence: 4 }),
        ev('source_changed', { source: 1, state: { state: 'failed', code: 'camera_busy' } }),
        ev('health', { modality: 'visual_frame', health: { health: 'degraded', reason: { reason: 'source_failed', code: 'camera_busy' } } }),
      ],
      s
    );
    expect(more.modality!.gaps).toEqual(['source 1: 2–4']);
    expect(more.modality!.sources.map((x) => [x.id, x.modality, x.state])).toEqual([
      [1, 'visual_frame', 'failed (camera_busy)'],
      [2, 'ocr', 'connected'],
    ]);
    expect(more.modality!.health.visual_frame).toBe('degraded: source failed (camera_busy)');
    expect(more.events.map((e) => e.summary).slice(0, 3)).toEqual(['visual frame: degraded: source failed (camera_busy)', 'source 1: failed (camera_busy)', 'source 1: 2–4 missing']);

    // A stop ends the indicator; a later status of that generation does not bring it back.
    const stopped = fold([ev('stopped', { generation: 1, reason: 'requested' })], s);
    expect(stopped.modality).toMatchObject({ capturing: [], stopped: 'requested' });
    const status = RECORDED_MODALITY.filter((m) => m.type === 'status').at(-1).modality;
    expect(status.capturing.length).toBeGreaterThan(0);
    expect(fold([{ type: 'modality', op: 'status', result: status }], stopped).modality!.capturing).toEqual([]);
    expect(fold([{ type: 'modality', op: 'stop', result: status }], s).modality).toMatchObject({ capturing: [], stopped: 'requested' });
    // A new generation starts empty (refusals stay with the page).
    const next = fold([ev('started', { generation: 2, enabled: ['captions'] })], stopped).modality!;
    expect(next).toMatchObject({ generation: 2, enabled: ['captions'], captions: [], frames: [], devices: [], stopped: null });
    expect(next.refusals).toHaveLength(4);
    // The session closes with the connection, and after `end` unless memory keeps it (an abort always closes it).
    expect(labReducer(s, { type: 'disconnected' }).modality).toMatchObject({ capturing: [], stopped: 'session closed' });
    const kept: LabState = { ...s, memory: { ...emptyMemory, state: 'stopped' as const } };
    expect(fold([{ type: 'end', aborted: false }], kept).modality).toMatchObject({ capturing: ['visual_frame'], stopped: null });
    expect(fold([{ type: 'end', aborted: true }], kept).modality).toMatchObject({ capturing: [], stopped: 'session closed' });
    expect(fold([ev('stopped', { generation: 1, reason: 'requested' }), { type: 'end', aborted: false }], s).modality!.stopped).toBe('requested');
    expect(replay(RECORDED).modality).toBeNull();
    expect(labReducer(s, { type: 'session-start' }).modality).toBeNull();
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

  it('opts in to memory, rewinds the kept session and erases it', async () => {
    const sock = new FakeSocket();
    const capture = { sampleRate: 16000, stop: vi.fn() };
    render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => sock, startCapture: async () => capture }} />);
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => {
      sock.readyState = 1;
      sock.onopen?.();
      sock.push(INFO);
    });
    // Off by default: memory is an opt-in.
    const sw = screen.getByRole('switch', { name: /Keep this session’s memory/ });
    expect(sw.getAttribute('aria-checked')).toBe('false');
    expect(screen.getByText(/Turn on “Keep this session’s memory”/)).toBeTruthy();
    fireEvent.click(sw);
    fireEvent.click(screen.getByRole('radio', { name: '1 minute' }));
    fireEvent.click(screen.getByRole('radio', { name: 'For the session' }));
    await act(async () => {
      fireEvent.pointerDown(screen.getByRole('button', { name: 'Hold to talk' }));
    });
    const sent = () => sock.sent.filter((m): m is string => typeof m === 'string').map((m) => JSON.parse(m));
    expect(sent().find((m) => m.type === 'start').memory).toEqual({
      purpose: 'rewind',
      classes: ['transcript', 'lifecycle', 'conversation', 'semantic'],
      retention: { kind: 'session' },
      on_full: 'stop',
    });
    const push = (from: number, to: number) => act(() => MEMORY_A.slice(from, to).forEach((m) => sock.push(m)));
    const op = (name: string, nth = 0) => MEMORY_A.map((m, i) => [m, i] as const).filter(([m]) => m.type === 'memory' && m.op === name)[nth][1];
    const end = memoryAt((m) => m.type === 'end');
    // From `ready` (the fixture starts with two refused requests).
    push(memoryAt((m) => m.type === 'ready'), end + 1);
    // After a graceful end the lab asks what was kept.
    expect(sent().at(-1)).toEqual({ type: 'memory-status' });
    fireEvent.click(screen.getByRole('button', { name: 'Load timeline' }));
    expect(sent().at(-1)).toEqual({ type: 'timeline', query: { limit: 50 } });
    push(end + 1, op('rewind-open'));
    expect(screen.getByRole('heading', { name: /^Phase 11 ·/ })).toBeTruthy();
    expect(screen.getByText('stopped, kept')).toBeTruthy();
    expect(screen.getByText('requested')).toBeTruthy();
    expect(screen.getByText('until the session ends')).toBeTruthy();
    expect((screen.getByRole('button', { name: 'Stop recording' }) as HTMLButtonElement).disabled).toBe(true);
    const timeline = screen.getByRole('list', { name: 'Timeline' });
    expect(within(timeline).getAllByText('speech.transcript').length).toBeGreaterThan(0);
    expect(within(timeline).getAllByText('[content]').length).toBeGreaterThan(0);
    expect(within(screen.getByRole('list', { name: 'Clock maps' })).getByText(/16000 Hz · 1 segment\(s\), max residual 0 ns · 0 discontinuities · absolute time unknown/)).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Step' })!.hasAttribute('disabled')).toBe(true);

    // Final text: the span is linked to Alice.
    fireEvent.click(screen.getByRole('radio', { name: 'Final text' }));
    fireEvent.click(screen.getByRole('button', { name: 'Open cursor' }));
    expect(sent().at(-1)).toEqual({ type: 'rewind-open', request: { revisions: 'latest' } });
    push(op('rewind-open'), op('rewind-open') + 1);
    fireEvent.click(screen.getByRole('button', { name: 'Step' }));
    expect(sent().at(-1)).toEqual({ type: 'rewind-step', cursor: 0, step: { duration_ms: 250 } });
    push(op('rewind-open') + 1, op('rewind-seek'));
    const rewound = screen.getByRole('list', { name: 'Rewound transcript' });
    expect(within(rewound).getByText('Alice:')).toBeTruthy();
    expect(within(rewound).getByText('hello world again')).toBeTruthy();
    expect(within(rewound).getByText(/^#0 · final rev 3 · 4 revision\(s\) recorded/)).toBeTruthy();
    expect(screen.getByText(/^Cursor 0 · final text · ended/)).toBeTruthy();
    expect((screen.getByRole('button', { name: 'Step' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: 'Back to start' }));
    expect(sent().at(-1)).toEqual({ type: 'rewind-seek', cursor: 0, position: MEMORY_A[op('status')].result.coverage.from });
    push(op('rewind-seek'), op('rewind-seek') + 1);
    expect(screen.queryByRole('list', { name: 'Rewound transcript' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Close cursor' }));
    expect(sent().at(-1)).toEqual({ type: 'rewind-close', cursor: 0 });
    push(op('rewind-close'), op('rewind-close') + 1);

    // As it happened: the text grows window by window.
    fireEvent.click(screen.getByRole('radio', { name: 'As it happened' }));
    fireEvent.click(screen.getByRole('button', { name: 'Open cursor' }));
    expect(sent().at(-1)).toEqual({ type: 'rewind-open', request: { revisions: 'as_recorded' } });
    push(op('rewind-close') + 1, op('rewind-step', 5));
    expect(within(screen.getByRole('list', { name: 'Rewound transcript' })).getByText('hello')).toBeTruthy();
    push(op('rewind-step', 5), op('erase'));
    expect(within(screen.getByRole('list', { name: 'Rewound transcript' })).getByText('hello world again')).toBeTruthy();
    expect(screen.getByText(/^Cursor 1 · as it happened · ended/)).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Withdraw consent' }));
    expect(sent().at(-1)).toEqual({ type: 'memory-revoke' });
    fireEvent.click(screen.getByRole('button', { name: 'Erase memory' }));
    expect(sent().at(-1)).toEqual({ type: 'memory-erase' });
    push(op('erase'), MEMORY_A.length);
    expect(screen.getByText(/^Erased \d+ record\(s\).* · verified empty$/)).toBeTruthy();
    expect((screen.getByRole('button', { name: 'Erase memory' }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByRole('list', { name: 'Timeline' })).toBeNull();
    expect(screen.queryByRole('list', { name: 'Rewound transcript' })).toBeNull();
  });

  it('sends a route policy when asked and shows decisions, circuits and counters', async () => {
    const sock = new FakeSocket();
    const capture = { sampleRate: 16000, stop: vi.fn() };
    render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => sock, startCapture: async () => capture }} />);
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => {
      sock.readyState = 1;
      sock.onopen?.();
      sock.push(INFO);
    });
    expect(screen.getByRole('heading', { name: /^Phase 12 ·/ })).toBeTruthy();
    expect(screen.getByText(/circuit numbers come from the host/i).textContent).toMatch(/not from the engine/);
    const sent = () => sock.sent.filter((m): m is string => typeof m === 'string').map((m) => JSON.parse(m));
    const hold = async () => {
      await act(async () => {
        fireEvent.pointerDown(screen.getByRole('button', { name: 'Hold to talk' }));
      });
    };
    const failed = RECORDED_ROUTE.findIndex((m) => m.type === 'end') + 1;

    // Off unless asked for: the engine then behaves as without Phase 12.
    await hold();
    expect(sent().at(-1)).not.toHaveProperty('routes');
    act(() => sock.push({ type: 'end', aborted: false }));

    // A policy without circuit numbers has none; a half-filled circuit is not completed by the page.
    fireEvent.click(screen.getByRole('switch', { name: 'Choose the recognizer by policy (Phase 12)' }));
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Failures that open a circuit' }), { target: { value: '1' } });
    await hold();
    expect(sent().at(-1).routes).toEqual({});
    act(() => sock.push({ type: 'end', aborted: false }));
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Cooldown (ms)' }), { target: { value: '10' } });
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Half-open probes' }), { target: { value: '1' } });
    await hold();
    expect(sent().at(-1).routes).toEqual({ circuit: { failure_threshold: 1, cooldown_ms: 10, half_open_probes: 1 } });

    act(() => RECORDED_ROUTE.slice(0, failed).forEach((m) => sock.push(m)));
    const circuits = () => screen.getByRole('table', { name: 'Circuits' });
    expect(within(circuits()).getByText('open')).toBeTruthy();
    expect(within(circuits()).getByText('unavailable')).toBeTruthy();
    expect(within(screen.getByRole('list', { name: 'Route outcomes' })).getByText(/failure \(unavailable\)/)).toBeTruthy();

    await hold();
    act(() => RECORDED_ROUTE.slice(failed, -1).forEach((m) => sock.push(m)));
    expect(within(screen.getByRole('list', { name: 'Latest decision' })).getByText(/preferred/)).toBeTruthy();
    expect(within(circuits()).getByText('closed')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Refresh routing' }));
    expect(sent().at(-1)).toEqual({ type: 'routes' });
    act(() => sock.push(RECORDED_ROUTE.at(-1)));
    expect((screen.getByRole('button', { name: 'Refresh routing' }) as HTMLButtonElement).disabled).toBe(true);
  });

  it('starts modalities when asked, drives the simulated camera and reader, and shows captions', async () => {
    const sock = new FakeSocket();
    const capture = { sampleRate: 16000, stop: vi.fn() };
    render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => sock, startCapture: async () => capture }} />);
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => {
      sock.readyState = 1;
      sock.onopen?.();
      sock.push(INFO);
    });
    expect(screen.getByRole('heading', { name: /^Phase 13 ·/ })).toBeTruthy();
    expect(screen.getByText(/No camera or text reader ships/).textContent).toMatch(/never sent/);
    expect((screen.getByRole('button', { name: 'Describe a camera' }) as HTMLButtonElement).disabled).toBe(true);
    const sent = () => sock.sent.filter((m): m is string => typeof m === 'string').map((m) => JSON.parse(m));
    const hold = async () => {
      await act(async () => {
        fireEvent.pointerDown(screen.getByRole('button', { name: 'Hold to talk' }));
      });
    };
    const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));
    const push = (from: number, to?: number) => act(() => RECORDED_MODALITY.slice(from, to).forEach((m) => sock.push(m)));

    // Off unless asked for.
    await hold();
    expect(sent().at(-1)).not.toHaveProperty('modalities');
    act(() => sock.push({ type: 'end', aborted: false }));

    fireEvent.click(screen.getByRole('switch', { name: 'Run modalities (Phase 13)' }));
    expect(screen.getByRole('switch', { name: 'Show captions while they change' })).toBeTruthy();
    await hold();
    expect(sent().at(-1).modalities).toEqual({ enabled: ['audio', 'visual_frame', 'ocr', 'captions'], captions: { partials: false, speakers: true } });

    // The bridge session after its refused start (the recording's second start).
    const camera = modalityAt((m) => m.type === 'modality' && m.op === 'source');
    const reader = modalityAt((m) => m.type === 'modality' && m.op === 'source', 1);
    push(2, camera);
    expect(screen.getByRole('status', { name: 'Capture indicator' }).textContent).toBe('Capturing now: Audio');
    expect(within(screen.getByRole('list', { name: 'Devices' })).getByText(/Device 1 · Audio · connected · id stable · backend talktual-push/)).toBeTruthy();
    click('Describe a camera');
    expect(sent().at(-1)).toEqual({ type: 'modality-source', spec: { modality: 'visual_frame', clock: { clock: 'monotonic' }, capabilities: { formats: ['rgba8'], max_width: 640, max_height: 480 } } });
    push(camera, reader);
    const rows = within(screen.getByRole('table', { name: 'Modalities' }));
    expect(rows.getByText('Visual frames').closest('tr')!.textContent).toMatch(/active.*granted \/ granted/);
    expect(rows.getByText('Captions').closest('tr')!.textContent).toMatch(/not needed/);
    click('You allow the camera');
    expect(sent().at(-1)).toEqual({ type: 'modality-permission', report: { modality: 'visual_frame', status: 'granted', source: 'user', scope: { scope: 'session' } } });
    click('Platform allows it');
    expect(sent().at(-1).report).toMatchObject({ source: 'platform', status: 'granted' });
    click('Describe frame 0');
    expect(sent().at(-1)).toEqual({
      type: 'modality-submit',
      input: { source: 1, sequence: 0, item: 0, revision: 0, discontinuity: null, payload: { kind: 'frame', interval: [{ ticks: null, at: 0 }, { ticks: null, at: 40000000 }], width: 640, height: 480, format: 'rgba8', integrity: { integrity: 'not_provided' } } },
    });
    click('Send it again');
    expect(sent().at(-1).input.sequence).toBe(0);
    expect(screen.getByRole('button', { name: 'Describe frame 1' })).toBeTruthy();
    click('Add a text reader');
    expect(sent().at(-1)).toEqual({ type: 'modality-source', spec: { modality: 'ocr' } });
    push(reader, modalityAt((m) => m.type === 'modality' && m.op === 'negotiate'));
    fireEvent.change(screen.getByRole('textbox', { name: 'Text the reader saw' }), { target: { value: ' EXIT ' } });
    click('Read the last frame');
    expect(sent().at(-1).input).toMatchObject({ source: 2, sequence: 0, payload: { kind: 'ocr', frame: { source: 1, item: 0 }, regions: [{ text: 'EXIT', confidence: null }], confidence: null } });
    click('Ask for 16 kHz mono');
    expect(sent().at(-1)).toEqual({ type: 'modality-negotiate', device: 1, preference: { sample_rate: 16000, channels: 1 } });
    push(modalityAt((m) => m.type === 'modality' && m.op === 'negotiate'), -1);

    // The camera's lifecycle and the user's refusal, as the bridge expects them.
    click('Unplug the camera');
    expect(sent().at(-1)).toEqual({ type: 'modality-source-state', source: 1, state: { state: 'disconnected' } });
    click('Camera fails');
    expect(sent().at(-1)).toEqual({ type: 'modality-source-state', source: 1, state: { state: 'failed', code: 'camera_busy' } });
    click('Reconnect the camera');
    expect(sent().at(-1)).toEqual({ type: 'modality-source-state', source: 1, state: { state: 'connected' } });
    click('You deny it');
    expect(sent().at(-1)).toEqual({ type: 'modality-permission', report: { modality: 'visual_frame', status: 'denied', source: 'user', scope: { scope: 'session' } } });

    expect(screen.getByRole('status', { name: 'Capture indicator' }).textContent).toBe('Capturing now: Visual frames');
    expect(within(screen.getByRole('list', { name: 'Captions' })).getByText(/hello world again/)).toBeTruthy();
    expect(within(screen.getByRole('list', { name: 'Text read' })).getAllByText(/EXIT/)).toHaveLength(2);
    expect(within(screen.getByRole('list', { name: 'Text read' })).getByText(/no confidence given/)).toBeTruthy();
    expect(within(screen.getByRole('list', { name: 'Frames' })).getByText(/Frame 0 of source 1: 640×480 rgba8, integrity not provided \(a reference, no pixels\)/)).toBeTruthy();
    expect(screen.getByText(/repeats ignored: 1/)).toBeTruthy();
    expect(screen.getByText(/would deliver 16000 Hz, 1 ch, f32/)).toBeTruthy();
    expect(document.body.textContent).not.toContain('Talktual browser microphone');
    const log = within(screen.getByRole('list', { name: 'Events' }));
    expect(log.queryByText(/hello world|EXIT/)).toBeNull();

    click('Stop modalities');
    expect(sent().at(-1)).toEqual({ type: 'modality-stop' });
    act(() => sock.push({ type: 'ce-event', sequence: 999, topic: 'modality', kind: 'stopped', privacy: 'operational', data: { modality_event: 'stopped', generation: 1, reason: 'requested' } }));
    expect(screen.getByRole('status', { name: 'Capture indicator' }).textContent).toMatch(/^Modalities stopped \(requested\)/);
    expect((screen.getByRole('button', { name: 'Stop modalities' }) as HTMLButtonElement).disabled).toBe(true);
    push(RECORDED_MODALITY.length - 1);
    expect(sent().at(-1)).toEqual({ type: 'modality-stop' }); // nothing to ask: the session closed

    // A session memory keeps open after `end`: its modalities still run, so the page asks for them.
    fireEvent.click(screen.getByRole('switch', { name: 'Keep this session’s memory (Phase 11)' }));
    await hold();
    act(() => sock.push({ type: 'end', aborted: false }));
    expect(sent().slice(-2)).toEqual([{ type: 'memory-status' }, { type: 'modality-status' }]);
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
