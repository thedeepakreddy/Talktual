// Engine Lab state: a pure reducer over messages from the Talktual ↔ CE bridge
// (protocol v1 + diagnostics). Each Communication Engine phase gets its own
// slice so the page can show what every layer is doing:
//   Phase 1 — runtime, sessions, health, metrics, events
//   Phase 2 — the capture stream (state, negotiated format, counters)
//   Phase 3 — audio intelligence (activity, segments, endpoints, quality, conditions)
//   Phase 4 — recognition (partials, commits, finals) and language observations
//   Phase 5 — semantic observations (entities, references, acts) linked to
//             transcript revisions, their lifecycle and the context
//   Phases 6, 7, 9 — in phases6to9.ts
//   Phase 10 — conversation: speaker hypotheses, who-spoke-when segments,
//             turns and overlaps (labels are names the user chose, never
//             identities; no transcript text)
//   Phase 11 — memory (opt-in): its status, the timeline, REWIND windows
//             (transcripts rebuilt from memory, media references, clock
//             maps, gaps) and erasure; memory events carry counts only
//   Phase 12 — routing: which adapter was chosen and why, circuits,
//             fallbacks and outcomes (no transcript text)

import { initialPhases, phasesDisconnected, phasesMessage, phasesStarted, summarizePhases, type PhasesState } from './phases6to9';

/* eslint-disable @typescript-eslint/no-explicit-any */
type Json = any;

export interface LabEvent {
  sequence: number;
  topic: string;
  kind: string;
  privacy: string;
  at: number;
  summary: string;
}

export interface FinalLine {
  utterance: number;
  text: string;
  reason: string;
  language: string | null;
  durationMs: number;
  revisions: number;
  amended: boolean;
  status: 'final' | 'cancelled';
}

export interface SegmentLine {
  segment: number;
  durationMs: number;
  reason: string;
}

/** One semantic observation as the lab shows it (latest version). */
export interface ObservationLine {
  id: string;
  utterance: number;
  revision: number;
  kind: string;
  /** Category, act label or reference outcome. */
  label: string;
  mention: string;
  value: string;
  status: string;
  epistemic: string;
  certainty: string;
  version: number;
  change: string;
}

/** A speaker hypothesis (latest revision). */
export interface SpeakerLine {
  id: number;
  label: string | null;
  status: string;
  source: string;
}

/** A who-spoke-when segment (latest revision); times in engine ns. */
export interface ConvSegmentLine {
  id: number;
  revision: number;
  utterance: number;
  part: number;
  speaker: number | null;
  /** Why the speaker is unknown, when it is. */
  unknown: string | null;
  source: string | null;
  status: string;
  start: number;
  end: number;
}

/** A turn (latest revision); times in engine ns. */
export interface TurnLine {
  id: number;
  revision: number;
  speaker: number | null;
  kind: string;
  status: string;
  boundary: string;
  start: number;
  end: number | null;
  segments: number;
}

/** An overlap of two segments (latest revision); times in engine ns. */
export interface OverlapLine {
  id: number;
  revision: number;
  speakers: (number | null)[];
  status: string;
  start: number;
  end: number | null;
}

export interface ConversationSlice {
  generation: number;
  /** Earliest time seen: the panel shows times relative to it. */
  origin: number | null;
  speakers: SpeakerLine[];
  segments: ConvSegmentLine[];
  turns: TurnLine[];
  overlaps: OverlapLine[];
  corrections: number;
  limits: string[];
  ended: string | null;
  counters: Json | null;
}

/** One timeline record as the lab lists it (no payload); time in engine ns. */
export interface TimelineRow {
  seq: number;
  time: number;
  kind: string;
  cls: string;
  dataClass: string;
  utterance: number | null;
  revision: number | null;
}

/** A transcript span rebuilt from memory by REWIND. */
export interface SpanLine {
  utterance: number;
  revision: number;
  status: string;
  text: string;
  speakers: (number | null)[];
  start: number;
  /** Revisions recorded for the utterance. */
  chain: number;
}

export interface ReplayView {
  start: number;
  end: number;
  records: number;
  truncated: boolean;
  media: Json[];
  sync: Json[];
  gaps: Json[];
  policy: Json | null;
  quarantined: number;
}

export interface MemorySlice {
  generation: number;
  state: 'starting' | 'recording' | 'stopped' | 'erased' | 'revoked' | 'closed';
  /** Why it stopped or was erased. */
  reason: string | null;
  /** Earliest engine time seen (coverage, records, spans, gaps): the panel shows times relative to it. */
  origin: number | null;
  status: Json | null;
  erasure: Json | null;
  limits: string[];
  expired: number;
  quarantined: number;
  timeline: { rows: TimelineRow[]; next: Json | null; gaps: Json[]; coverage: Json | null } | null;
  cursor: Json | null;
  window: ReplayView | null;
  /** Spans replayed since the cursor opened or moved, by utterance. */
  replayed: SpanLine[];
}

/** One routing decision (Phase 12). */
export interface RouteDecisionLine {
  id: number;
  revision: number;
  domain: string;
  selected: string | null;
  candidates: { adapter: string; eligible: boolean; reasons: string[] }[];
  fallbackChain: string[];
  snapshotAgeMs: number | null;
  telemetryUnknown: boolean;
}

/** An adapter's circuit (latest state). */
export interface CircuitLine {
  domain: string;
  adapter: string;
  state: string;
  /** Failures counted, the failure that opened it, or the probes left. */
  detail: string;
}

export interface RouteOutcomeLine {
  id: number;
  domain: string;
  result: string;
  /** Failure class or what is missing, if anything. */
  failure: string | null;
  attempts: number;
  history: string[];
}

export interface RouteSlice {
  decisions: RouteDecisionLine[];
  circuits: CircuitLine[];
  outcomes: RouteOutcomeLine[];
  fallbacks: { domain: string; from: string; to: string; reason: string }[];
  limits: string[];
  /** Counted from this session's events, and as the engine last reported. */
  counted: Record<string, number>;
  reported: Record<string, number>;
  /**
   * The larger of the two: events and snapshots count the same things, and
   * either can be ahead of the other.
   */
  counters: Record<string, number>;
  /** The engine's last `RouteStatus`. */
  status: Json | null;
}

export interface LabState {
  connection: 'idle' | 'connecting' | 'connected' | 'error';
  error: string | null;
  // Phase 1
  info: { recognizers: Json[]; health: Json | null } | null;
  health: Json | null;
  metrics: Json | null;
  sessionState: string | null;
  events: LabEvent[];
  // Phase 2
  streamState: string | null;
  format: Json | null;
  audio: Json | null;
  // Phase 3
  analysis: Json | null;
  activity: boolean;
  segments: SegmentLine[];
  endpoints: { tier: number; silenceMs: number; confidence: string }[];
  conditions: string[];
  degraded: string | null;
  // Phase 4
  running: boolean;
  ready: { adapter: string; model: string | null; segmentation: string } | null;
  committed: string;
  provisional: string;
  revisions: number;
  finals: FinalLine[];
  streamLanguage: Json | null;
  recognition: Json | null;
  warnings: string[];
  // Phase 5
  observations: ObservationLine[];
  semantic: Json | null;
  contextItems: number;
  // Phase 10
  conversation: ConversationSlice | null;
  conversationStatus: Json | null;
  // Phase 11
  memory: MemorySlice | null;
  // Phase 12
  routes: RouteSlice | null;
  // Phases 6, 7, 9
  phases: PhasesState;
}

export const MAX_EVENTS = 200;
const MAX_LINES = 50;

export const initialLabState: LabState = {
  connection: 'idle',
  error: null,
  info: null,
  health: null,
  metrics: null,
  sessionState: null,
  events: [],
  streamState: null,
  format: null,
  audio: null,
  analysis: null,
  activity: false,
  segments: [],
  endpoints: [],
  conditions: [],
  degraded: null,
  running: false,
  ready: null,
  committed: '',
  provisional: '',
  revisions: 0,
  finals: [],
  streamLanguage: null,
  recognition: null,
  warnings: [],
  observations: [],
  semantic: null,
  contextItems: 0,
  conversation: null,
  conversationStatus: null,
  memory: null,
  routes: null,
  phases: initialPhases,
};

export const emptyConversation: ConversationSlice = {
  generation: 0,
  origin: null,
  speakers: [],
  segments: [],
  turns: [],
  overlaps: [],
  corrections: 0,
  limits: [],
  ended: null,
  counters: null,
};

export const emptyMemory: MemorySlice = {
  generation: 0,
  state: 'starting',
  reason: null,
  origin: null,
  status: null,
  erasure: null,
  limits: [],
  expired: 0,
  quarantined: 0,
  timeline: null,
  cursor: null,
  window: null,
  replayed: [],
};

export type LabAction =
  | { type: 'connecting' }
  | { type: 'connected' }
  | { type: 'disconnected'; error?: string }
  | { type: 'session-start'; memory?: boolean }
  | { type: 'memory-timeline-reset' }
  | { type: 'message'; msg: Json; at: number };

function decision(obs: Json): string {
  const d = obs?.decision;
  if (!d) return '—';
  return d.decision === 'identified' ? d.language : `abstained (${d.reason})`;
}

/** A compact rendering of a normalized value (content: shown in its panel, never in the log). */
export function normalizedText(n: Json): string {
  if (!n) return '';
  const v = n.value;
  switch (n.type) {
    case 'time_of_day':
      return `${String(v.hour).padStart(2, '0')}:${String(v.minute).padStart(2, '0')}${v.pm == null ? ' (am/pm unknown)' : v.pm ? ' pm' : ' am'}`;
    case 'money':
      return `${v.amount} ${v.currency}`;
    case 'quantity':
      return `${v.amount} ${v.unit}`;
    case 'duration':
      return `${v} s`;
    case 'relative_day':
      return v === 0 ? 'today' : `${v > 0 ? '+' : ''}${v} day(s)`;
    case 'weekday':
      return ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'][v] ?? String(v);
    case 'date':
      return [v.year ?? '????', v.month ?? '??', v.day ?? '??'].join('-');
    case 'percentage':
      return `${v}%`;
    default:
      return typeof v === 'object' ? JSON.stringify(v) : String(v);
  }
}

function observationLine(change: string, o: Json): ObservationLine {
  const p = o.payload ?? {};
  let label = p.type;
  let mention = '';
  let value = '';
  switch (p.type) {
    case 'entity':
      label = p.category;
      mention = p.mention;
      value = normalizedText(p.normalized);
      break;
    case 'reference': {
      const r = p.resolution ?? {};
      label = `reference: ${r.outcome}`;
      mention = p.mention;
      const target = r.outcome === 'resolved' ? p.candidates?.find((c: Json) => c.item === r.target) : null;
      value = target ? `→ ${target.mention}` : r.outcome === 'ambiguous' ? `${p.candidates?.length ?? 0} candidates` : (r.reason ?? '').replace(/_/g, ' ');
      break;
    }
    case 'act':
      label = p.decision?.decision === 'labeled' ? `act: ${p.decision.label}` : `act: abstained (${String(p.decision?.reason ?? '').replace(/_/g, ' ')})`;
      value = p.alternatives?.length ? `cues: ${p.alternatives.join(', ')}` : '';
      break;
    case 'relation':
      label = `relation: ${p.relation}`;
      value = `${p.from} → ${p.to}`;
      break;
  }
  return {
    id: o.id,
    utterance: o.source?.utterance ?? 0,
    revision: o.source?.revision ?? 0,
    kind: p.type,
    label,
    mention,
    value,
    status: o.status,
    epistemic: o.epistemic,
    certainty: o.uncertainty?.level ?? '',
    version: o.version,
    change,
  };
}

const who = (id: number | null | undefined) => (id == null ? 'unknown' : `spk-${id}`);

function attributionText(a: Json): string {
  if (!a) return '—';
  return a.kind === 'speaker' ? `${who(a.speaker)} by ${String(a.source?.kind ?? '').replace(/_/g, ' ')}` : `unknown (${String(a.reason ?? '').replace(/_/g, ' ')})`;
}

/** Content-free summary of a conversation event: ids, kinds and states, no labels or text. */
function summarizeConversation(kind: string, d: Json): string {
  switch (kind) {
    case 'started':
      return `generation ${d.generation}, config ${d.config_fingerprint}`;
    case 'speaker':
      return `${who(d.speaker?.id)} ${d.change?.change ?? ''}${d.change?.into != null ? ` into ${who(d.change.into)}` : ''}${d.change?.from != null ? ` from ${who(d.change.from)}` : ''} · ${d.speaker?.status?.status ?? ''}`;
    case 'segment':
      return `segment ${d.id} rev ${d.revision} · u${d.utterance}.${d.part} ${d.status} · ${attributionText(d.attribution)}`;
    case 'turn':
      return `turn ${d.id} rev ${d.revision} · ${who(d.speaker)} ${d.kind?.kind ?? ''} ${d.status} (${d.boundary})`;
    case 'overlap':
      return `overlap ${d.id} rev ${d.revision} · segments ${d.segments?.[0]} + ${d.segments?.[1]} ${d.status}`;
    case 'corrected':
      return `${d.target?.kind} ${d.target?.id} ${String(d.kind ?? '').replace(/_/g, ' ')} rev ${d.superseded_revision} → ${d.revision}`;
    case 'limit_reached':
      return `${String(d.kind ?? '').replace(/_/g, ' ')} at ${d.capacity}`;
    case 'reset':
      return `generation ${d.generation} (${String(d.reason ?? '').replace(/_/g, ' ')})`;
    case 'stopped':
      return `${String(d.reason ?? '').replace(/_/g, ' ')} · ${d.counters?.segments ?? 0} segment(s), ${d.counters?.turns ?? 0} turn(s)`;
    default:
      return '';
  }
}

const upsert = <T extends { id: number }>(list: T[], line: T, drop: boolean): T[] => {
  const rest = list.filter((x) => x.id !== line.id);
  return (drop ? rest : [line, ...rest]).slice(0, MAX_LINES);
};

const earliest = (a: number | null, b: number | null | undefined) => (b == null ? a : a == null ? b : Math.min(a, b));

/** Fold one conversation event into the slice. */
export function conversationReducer(c: ConversationSlice, kind: string, d: Json): ConversationSlice {
  switch (kind) {
    case 'started':
      return { ...emptyConversation, generation: d.generation ?? 0 };
    case 'reset':
      return { ...emptyConversation, generation: d.generation ?? c.generation + 1 };
    case 'speaker': {
      const sp = d.speaker ?? {};
      const line: SpeakerLine = { id: sp.id, label: sp.label ?? null, status: sp.status?.status ?? '', source: sp.provenance?.source?.kind ?? '' };
      const at = c.speakers.findIndex((x) => x.id === line.id);
      const speakers = at < 0 ? [...c.speakers, line] : c.speakers.map((x, i) => (i === at ? line : x));
      return { ...c, speakers };
    }
    case 'segment': {
      const a = d.attribution ?? {};
      const line: ConvSegmentLine = {
        id: d.id,
        revision: d.revision,
        utterance: d.utterance,
        part: d.part,
        speaker: a.kind === 'speaker' ? a.speaker : null,
        unknown: a.kind === 'unknown' ? (a.reason ?? '') : null,
        source: a.kind === 'speaker' ? (a.source?.kind ?? '') : null,
        status: d.status,
        start: d.time_range?.[0] ?? 0,
        end: d.time_range?.[1] ?? 0,
      };
      const segments = upsert(c.segments, line, d.status === 'retracted').sort((x, y) => y.start - x.start || y.id - x.id);
      return { ...c, segments, origin: earliest(c.origin, line.start) };
    }
    case 'turn': {
      const line: TurnLine = {
        id: d.id,
        revision: d.revision,
        speaker: d.speaker ?? null,
        kind: d.kind?.kind ?? 'regular',
        status: d.status,
        boundary: d.boundary,
        start: d.start ?? 0,
        end: d.end ?? null,
        segments: d.segments?.length ?? 0,
      };
      const turns = upsert(c.turns, line, d.status === 'retracted').sort((x, y) => y.start - x.start || y.id - x.id);
      return { ...c, turns, origin: earliest(c.origin, line.start) };
    }
    case 'overlap': {
      const line: OverlapLine = {
        id: d.id,
        revision: d.revision,
        speakers: (d.participants ?? []).map((p: Json) => (p.kind === 'speaker' ? p.speaker : null)),
        status: d.status,
        start: d.start ?? 0,
        end: d.end ?? null,
      };
      return { ...c, overlaps: upsert(c.overlaps, line, d.status === 'retracted').sort((x, y) => y.start - x.start || y.id - x.id) };
    }
    case 'corrected':
      return { ...c, corrections: c.corrections + 1 };
    case 'limit_reached':
      return { ...c, limits: Array.from(new Set([...c.limits, String(d.kind)])) };
    case 'stopped':
      return { ...c, ended: d.reason ?? 'stopped', counters: d.counters ?? c.counters };
    default:
      return c;
  }
}

const label = (v: string) => v.replace(/_/g, ' ');

/** Content-free summary of a memory event (memory events carry counts only). */
function summarizeMemory(kind: string, d: Json): string {
  const r = d.retention;
  switch (kind) {
    case 'started':
      return `generation ${d.generation} · ${(d.classes ?? []).join(', ')} · retention ${r?.kind === 'bounded' ? `${r.max_ms} ms` : (r?.kind ?? '')} · policy ${d.policy_fingerprint}`;
    case 'limit_reached':
      return `${d.kind} at ${d.capacity}${d.on_full ? ` (${label(d.on_full)})` : ''}`;
    case 'expired':
      return `${d.records} record(s)`;
    case 'quarantined':
      return `record ${d.seq}: ${label(String(d.failure ?? ''))}`;
    case 'stopped':
      return `${label(String(d.reason ?? ''))} · ${d.counters?.recorded ?? 0} recorded`;
    case 'erased':
      return `${label(String(d.reason ?? ''))} · ${d.report?.records ?? 0} record(s), ${d.report?.verified ? 'verified' : 'NOT verified'}${d.report?.remaining ? `, ${d.report.remaining} remaining` : ''}`;
    default:
      return '';
  }
}

const emptyRoutes: RouteSlice = { decisions: [], circuits: [], outcomes: [], fallbacks: [], limits: [], counted: {}, reported: {}, counters: {}, status: null };

const words = (v: unknown) => String(v ?? '').replace(/_/g, ' ');
const wordList = (v: unknown) => (Array.isArray(v) ? v.map(words).join(', ') : '');

function withCounts(r: RouteSlice, counted: Record<string, number>, reported: Record<string, number>): RouteSlice {
  const counters = { ...reported };
  for (const [name, n] of Object.entries(counted)) counters[name] = Math.max(n, counters[name] ?? 0);
  return { ...r, counted, reported, counters };
}

function circuitLine(d: Json, circuit: Json): CircuitLine {
  const c = circuit ?? {};
  const detail = c.state === 'open' ? words(c.class) : c.state === 'half_open' ? `${c.probes_left} probe(s) left` : `${c.failures ?? 0} failure(s) in a row`;
  return { domain: d.domain, adapter: d.adapter, state: words(c.state), detail };
}

function decisionLine(d: Json): RouteDecisionLine {
  return {
    id: d.id,
    revision: d.revision ?? 0,
    domain: d.domain,
    selected: d.selected ?? null,
    candidates: d.candidates ?? [],
    fallbackChain: d.fallback_chain ?? [],
    snapshotAgeMs: d.snapshot_age_ms ?? null,
    telemetryUnknown: Boolean(d.telemetry_unknown),
  };
}

function withDecisions(known: RouteDecisionLine[], more: RouteDecisionLine[]): RouteDecisionLine[] {
  const fresh = more.filter((d) => !known.some((k) => k.id === d.id && k.revision === d.revision));
  return [...fresh, ...known].sort((x, y) => y.id - x.id || y.revision - x.revision).slice(0, MAX_LINES);
}

const outcomeCounter: Record<string, string> = { success: 'succeeded', failure: 'failed' };

/** Content-free summary of a route event. */
function summarizeRoute(kind: string, d: Json): string {
  switch (kind) {
    case 'decided':
      return `${d.domain} ${d.id}.${d.revision} → ${d.selected ?? 'no route'}`;
    case 'fallback_used':
      return `${d.domain}: ${d.from} → ${d.to} (${words(d.reason)})`;
    case 'circuit_changed':
      return `${d.domain} ${d.adapter}: ${words(d.from?.state)} → ${words(d.to?.state)}${d.class ? ` (${words(d.class)})` : ''}`;
    case 'saturated':
      return `${d.domain}: ${words(d.limit)} (${d.max})`;
    case 'recovered':
      return `${d.domain} ${d.adapter}`;
    case 'rejected':
      return `${d.domain}: ${wordList(d.reasons)}`;
    case 'outcome':
      return `${d.domain} ${d.id}: ${words(d.outcome?.result)} after ${d.attempts} attempt(s)`;
    default:
      return '';
  }
}

/** The earliest of the slice's origin and the given engine times. */
function originOf(m: MemorySlice, ...times: (number | null | undefined)[]): number | null {
  return times.reduce<number | null>((o, t) => earliest(o, t), m.origin);
}

/** Fold one memory event into the slice. */
export function memoryEventReducer(m: MemorySlice, kind: string, d: Json): MemorySlice {
  switch (kind) {
    case 'started':
      return { ...emptyMemory, generation: d.generation ?? 0, state: 'recording' };
    case 'stopped':
      return { ...m, state: m.state === 'recording' || m.state === 'starting' ? 'stopped' : m.state, reason: d.reason ?? null };
    case 'erased':
      return { ...emptyMemory, generation: d.generation ?? m.generation, origin: m.origin, state: d.reason === 'revoked' ? 'revoked' : 'erased', reason: d.reason ?? null, erasure: d.report ?? null };
    case 'limit_reached':
      return { ...m, limits: Array.from(new Set([...m.limits, String(d.kind)])) };
    case 'expired':
      return { ...m, expired: m.expired + (d.records ?? 0) };
    case 'quarantined':
      return { ...m, quarantined: m.quarantined + 1 };
    default:
      return m;
  }
}

function spanLine(t: Json): SpanLine {
  return {
    utterance: t.utterance,
    revision: t.revision,
    status: t.status,
    text: t.text ?? '',
    speakers: (t.speakers ?? []).map((x: Json) => x.speaker ?? null),
    start: t.time_range?.[0] ?? 0,
    chain: t.chain?.length ?? 0,
  };
}

/** Fold a reply to a memory message into the slice. */
export function memoryReplyReducer(m: MemorySlice, op: string, r: Json): MemorySlice {
  switch (op) {
    case 'status':
    case 'stop': {
      const st = r?.state?.state;
      const state = st === 'recording' || st === 'stopped' || st === 'revoked' ? st : m.state;
      return { ...m, status: r, generation: r?.generation ?? m.generation, state, reason: r?.state?.reason ?? m.reason, origin: originOf(m, r?.coverage?.from, ...(r?.sync ?? []).map((x: Json) => x.segments?.[0]?.anchor_time)) };
    }
    case 'timeline': {
      const rows: TimelineRow[] = (r?.records ?? []).map((x: Json) => ({
        seq: x.seq,
        time: x.event_time,
        kind: x.kind,
        cls: x.class,
        dataClass: x.data_class,
        utterance: x.utterance ?? null,
        revision: x.revision ?? null,
      }));
      const prev = m.timeline?.rows ?? [];
      const known = new Set(prev.map((x) => x.seq));
      return {
        ...m,
        origin: originOf(m, r?.coverage?.from, ...rows.map((x) => x.time)),
        timeline: { rows: [...prev, ...rows.filter((x) => !known.has(x.seq))], next: r?.next ?? null, gaps: r?.gaps ?? [], coverage: r?.coverage ?? null },
      };
    }
    case 'rewind-open':
    case 'rewind-seek':
      return { ...m, cursor: r, window: null, replayed: [] };
    case 'rewind-close':
      return { ...m, cursor: r };
    case 'rewind-step': {
      const spans: SpanLine[] = (r?.transcripts ?? []).map(spanLine);
      const replayed = [...m.replayed.filter((x) => !spans.some((y) => y.utterance === x.utterance)), ...spans].sort((x, y) => x.start - y.start || x.utterance - y.utterance);
      return {
        ...m,
        cursor: r?.cursor ?? m.cursor,
        origin: originOf(m, r?.coverage?.from, r?.window?.[0], ...spans.map((x) => x.start)),
        window: {
          start: r?.window?.[0] ?? 0,
          end: r?.window?.[1] ?? 0,
          records: r?.records?.length ?? 0,
          truncated: Boolean(r?.truncated),
          media: r?.media ?? [],
          sync: r?.sync ?? [],
          gaps: r?.gaps ?? [],
          policy: r?.policy ?? null,
          quarantined: r?.quarantined ?? 0,
        },
        replayed,
      };
    }
    case 'erase':
      return { ...emptyMemory, generation: m.generation, origin: m.origin, state: 'erased', reason: 'requested', erasure: r };
    default:
      return m;
  }
}

/** Fold one route event into the slice. */
function routeReducer(r: RouteSlice, kind: string, d: Json): RouteSlice {
  const count = (name: string) => withCounts(r, { ...r.counted, [name]: (r.counted[name] ?? 0) + 1 }, r.reported);
  switch (kind) {
    case 'decided':
      return { ...count(d.selected ? 'decided' : 'rejected'), decisions: withDecisions(r.decisions, [decisionLine(d)]) };
    case 'circuit_changed': {
      const line = circuitLine(d, d.to);
      const rest = r.circuits.filter((c) => c.domain !== line.domain || c.adapter !== line.adapter);
      return { ...(d.to?.state === 'open' ? count('circuits_opened') : r), circuits: [...rest, line] };
    }
    case 'recovered':
      return count('recovered');
    case 'fallback_used':
      return { ...count('fallbacks'), fallbacks: [{ domain: d.domain, from: d.from, to: d.to, reason: d.reason }, ...r.fallbacks].slice(0, MAX_LINES) };
    case 'saturated':
      return { ...count('saturated'), limits: Array.from(new Set([...r.limits, `${d.domain}: ${words(d.limit)} (${d.max})`])) };
    case 'outcome': {
      const o = d.outcome ?? {};
      const line: RouteOutcomeLine = { id: d.id, domain: d.domain, result: o.result, failure: o.class ?? o.reason ?? null, attempts: d.attempts, history: d.route_history ?? [] };
      return { ...count(outcomeCounter[o.result] ?? o.result), outcomes: [line, ...r.outcomes].slice(0, MAX_LINES) };
    }
    default:
      return r;
  }
}

/** Take over the engine's `RouteStatus`. */
function withRouteStatus(s: LabState, status: Json): LabState {
  if (!status) return s;
  const r = s.routes ?? emptyRoutes;
  return {
    ...s,
    routes: {
      ...withCounts(r, r.counted, status.counters ?? {}),
      decisions: withDecisions(r.decisions, (status.recent_decisions ?? []).map(decisionLine)),
      circuits: (status.circuits ?? []).map((c: Json) => circuitLine(c, c.circuit)),
      status: { policy: status.policy ?? null, governor: status.governor ?? null, descriptors: status.descriptors ?? [] },
    },
  };
}

/** One-line, content-free summary for the event log (no transcript text). */
export function summarize(topic: string, kind: string, d: Json): string {
  if (topic === 'conversation') return summarizeConversation(kind, d);
  if (topic === 'memory') return summarizeMemory(kind, d);
  if (topic === 'route') return summarizeRoute(kind, d);
  const phases = summarizePhases(topic, kind, d);
  if (phases != null) return phases;
  switch (kind) {
    case 'session_state_changed':
      return `${d.from} → ${d.to}`;
    case 'stream_state_changed':
      return `${d.from ?? 'new'} → ${d.to}`;
    case 'stream_format_resolved':
      return `${d.format?.device?.sample_rate} Hz ${d.format?.device?.sample_format} → ${d.format?.delivered?.sample_rate} Hz ${d.format?.delivered?.sample_format}`;
    case 'activity_changed':
      return `${d.state}${d.score != null ? ` (score ${Number(d.score).toFixed(2)})` : ''}, decided after ${d.decision_latency_ms} ms`;
    case 'segment_started':
      return `segment ${d.segment}${d.continuation ? ' (continuation)' : ''}`;
    case 'segment_ended':
      return `segment ${d.segment}: ${d.duration_ms} ms, ${d.reason}`;
    case 'endpoint_candidate':
      return `tier ${d.tier} (${d.confidence}) after ${d.silence_ms} ms silence`;
    case 'silence_window':
      return `${d.duration_ms} ms at ${Number(d.mean_level_dbfs).toFixed(0)} dBFS`;
    case 'quality_changed':
      return `${d.metrics?.usability}${d.metrics?.reasons?.length ? ` (${d.metrics.reasons.join(', ')})` : ''}`;
    case 'condition_changed':
      return `${d.condition} ${d.active ? 'on' : 'off'}`;
    case 'degraded_mode_changed':
      return `${d.from} → ${d.to}`;
    case 'policy_changed':
      return `${String(d.decision).replace(/_/g, ' ')} ${d.active ? 'applied' : 'reverted'}`;
    case 'model_ready':
      return `loaded in ${d.load_ms} ms${d.reused ? ' (shared model)' : ''}`;
    case 'utterance_started':
      return `utterance ${d.meta?.utterance}`;
    case 'transcript':
      return `utterance ${d.meta?.utterance} rev ${d.revision} ${d.status}${d.final_reason ? ` (${d.final_reason})` : ''}`;
    case 'language_observed':
      return `stream language: ${decision(d.observation)}`;
    case 'reset':
    case 'hints_changed':
    case 'mode_changed':
      return d.reason ?? d.hints ?? `${d.from} → ${d.to}`;
    case 'discontinuity':
      return `${d.context?.context ?? 'gap'}, resumes at frame ${d.resume_frame}`;
    case 'queue_pressure':
      return `backlog ${d.backlog}, dropped ${d.dropped_total}`;
    case 'observation': {
      const o = d.observation ?? {};
      const p = o.payload ?? {};
      const what = p.type === 'entity' ? p.category : p.type === 'act' ? (p.decision?.label ?? 'abstained') : p.type === 'reference' ? p.resolution?.outcome : p.relation;
      return `${d.change} ${p.type} ${what} · ${o.status}, ${o.epistemic?.replace(/_/g, ' ')}, ${o.uncertainty?.level} · u${o.source?.utterance} rev ${o.source?.revision}`;
    }
    case 'utterance_finalized':
      return `utterance ${d.utterance}: ${d.observations} observation(s)`;
    case 'utterance_cancelled':
      return `utterance ${d.utterance}`;
    case 'context':
      return `${d.change}${d.item ? ` ${d.item}` : ''} · ${d.size?.items} item(s), ${d.size?.bytes} B`;
    case 'input_rejected':
      return `utterance ${d.utterance} rev ${d.revision}: ${d.reason}`;
    case 'degraded':
      return String(d.reason ?? '').replace(/_/g, ' ');
    case 'failed':
      return d.error?.code ?? 'failed';
    case 'stopped':
      return d.reason ?? '';
    default:
      return topic === kind ? '' : topic;
  }
}

function ceEvent(s: LabState, m: Json, at: number): LabState {
  const d = m.data ?? {};
  const ev: LabEvent = { sequence: m.sequence, topic: m.topic, kind: m.kind, privacy: m.privacy, at, summary: summarize(m.topic, m.kind, d) };
  let next: LabState = { ...s, events: [ev, ...s.events].slice(0, MAX_EVENTS) };
  if (m.topic === 'conversation') {
    next.conversation = conversationReducer(s.conversation ?? emptyConversation, m.kind, d);
    return next;
  }
  if (m.topic === 'memory') {
    next.memory = memoryEventReducer(s.memory ?? emptyMemory, m.kind, d);
    return next;
  }
  if (m.topic === 'route') {
    next.routes = routeReducer(s.routes ?? emptyRoutes, m.kind, d);
    return next;
  }
  switch (m.kind) {
    case 'session_state_changed':
      next.sessionState = d.to;
      break;
    case 'stream_state_changed':
      next.streamState = d.to;
      break;
    case 'stream_format_resolved':
      next.format = d.format;
      break;
    case 'activity_changed':
      next.activity = d.state === 'active';
      break;
    case 'segment_ended':
      next.segments = [{ segment: d.segment, durationMs: d.duration_ms, reason: d.reason }, ...s.segments].slice(0, MAX_LINES);
      break;
    case 'endpoint_candidate':
      next.endpoints = [{ tier: d.tier, silenceMs: d.silence_ms, confidence: d.confidence }, ...s.endpoints].slice(0, MAX_LINES);
      break;
    case 'condition_changed':
      next.conditions = d.active ? Array.from(new Set([...s.conditions, d.condition])) : s.conditions.filter((c) => c !== d.condition);
      break;
    case 'degraded_mode_changed':
      next.degraded = d.to;
      break;
    case 'language_observed':
      next.streamLanguage = d.observation;
      break;
    case 'observation': {
      if (m.topic !== 'semantic') break;
      const line = observationLine(d.change, d.observation ?? {});
      const rest = s.observations.filter((o) => o.id !== line.id);
      next.observations = [line, ...rest].slice(0, MAX_LINES);
      break;
    }
    case 'context':
      if (m.topic === 'semantic') next.contextItems = d.size?.items ?? 0;
      break;
    case 'transcript': {
      next.revisions = s.revisions + 1;
      if (d.status !== 'partial') {
        const line: FinalLine = {
          utterance: d.meta?.utterance ?? 0,
          text: d.text?.committed ?? '',
          reason: d.final_reason ?? '',
          language: d.language ? decision(d.language) : null,
          durationMs: Math.round(((d.meta?.time_range?.[1] ?? 0) - (d.meta?.time_range?.[0] ?? 0)) / 1e6),
          revisions: (d.revision ?? 0) + 1,
          amended: Boolean(d.commit_amended),
          status: d.status === 'final' ? 'final' : 'cancelled',
        };
        next.finals = [line, ...s.finals].slice(0, MAX_LINES);
        next.committed = '';
        next.provisional = '';
      } else {
        next.committed = d.text?.committed ?? '';
        next.provisional = d.text?.provisional ?? '';
      }
      break;
    }
    default:
      break;
  }
  return next;
}

export function labReducer(s: LabState, a: LabAction): LabState {
  switch (a.type) {
    case 'connecting':
      return { ...s, connection: 'connecting', error: null };
    case 'connected':
      return { ...s, connection: 'connected' };
    case 'disconnected':
      // The bridge closes the session with the connection: memory is erased.
      return {
        ...s,
        // A failed connection is an error and then a close: keep the reason.
        connection: a.error || s.connection === 'error' ? 'error' : 'idle',
        error: a.error ?? (s.connection === 'error' ? s.error : null),
        running: false,
        activity: false,
        memory: s.memory ? { ...s.memory, state: s.memory.state === 'erased' || s.memory.state === 'revoked' ? s.memory.state : 'closed', cursor: null } : null,
        phases: phasesDisconnected(s.phases),
      };
    case 'memory-timeline-reset':
      return s.memory ? { ...s, memory: { ...s.memory, timeline: null } } : s;
    case 'session-start':
      return {
        ...s,
        running: true,
        ready: null,
        committed: '',
        provisional: '',
        revisions: 0,
        segments: [],
        endpoints: [],
        conditions: [],
        degraded: null,
        activity: false,
        streamState: null,
        format: null,
        audio: null,
        analysis: null,
        recognition: null,
        streamLanguage: null,
        warnings: [],
        error: null,
        observations: [],
        semantic: null,
        contextItems: 0,
        conversation: null,
        conversationStatus: null,
        memory: a.memory ? emptyMemory : null,
        routes: null,
        phases: phasesStarted(s.phases),
      };
    case 'message': {
      const m = a.msg;
      s = { ...s, phases: phasesMessage(s.phases, m) };
      switch (m?.type) {
        case 'info':
          return { ...s, info: { recognizers: m.recognizers ?? [], health: m.health ?? null }, health: m.health ?? null, metrics: m.health?.metrics ?? s.metrics };
        case 'health':
          return { ...s, health: m.health, metrics: m.health?.metrics ?? s.metrics };
        case 'ready':
          return { ...s, ready: { adapter: m.adapter, model: m.model ?? null, segmentation: m.segmentation } };
        case 'ce-event':
          return ceEvent(s, m, a.at);
        case 'status':
          return {
            ...withRouteStatus(s, m.routes),
            audio: m.audio ?? s.audio,
            analysis: m.analysis ?? s.analysis,
            recognition: m.recognition ?? s.recognition,
            semantic: m.semantic ?? s.semantic,
            conversationStatus: m.conversation ?? s.conversationStatus,
            metrics: m.metrics ?? s.metrics,
            memory: m.memory && s.memory ? memoryReplyReducer(s.memory, 'status', m.memory) : s.memory,
          };
        case 'memory':
          return s.memory ? { ...s, memory: memoryReplyReducer(s.memory, m.op, m.result) } : s;
        case 'routes':
          return withRouteStatus(s, m);
        case 'warning':
          return { ...s, warnings: [m.kind, ...s.warnings].slice(0, 10) };
        case 'error':
          return { ...s, error: `${m.code}: ${m.message}`, running: m.fatal ? false : s.running };
        case 'end':
          return { ...s, running: false, activity: false };
        default:
          return s; // utterance / partial / final / activity duplicates of ce-events
      }
    }
    default:
      return s;
  }
}
