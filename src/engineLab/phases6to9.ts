// Engine Lab, Phases 6–9 (and the Phase 10 corrections): options, state,
// messages and playback. The hook-ins are in labState.ts, useEngineLab.ts and
// EnginePage.tsx.
//   Phase 6 — translation of the session's transcripts
//   Phase 7 — the stages as one supervised pipeline
//   Phase 8 — voice: not reachable through the engine, nothing here
//   Phase 9 — texts played through the bridge → browser audio path
// None of it is real translation or real speech: the bridge has a phrasebook,
// an echo and a tone generator (see its README).

import { useMemo, useRef } from 'react';
import { audioContext } from '../lib/audio';

/* eslint-disable @typescript-eslint/no-explicit-any */
type Json = any;

// --- Options of a test --------------------------------------------------------

export type TranslatorId = 'ce.translate.memory' | 'talktual.scripted-echo';
export type TargetLanguage = 'es' | 'fr' | 'de';

export interface TranslationOptions {
  adapter: TranslatorId;
  target: TargetLanguage;
  /** Check the echo's output against the English–Spanish glossary. */
  glossary: boolean;
}

export interface PipelineOptions {
  /** Stop: finish what was heard, or drop it. */
  stop: 'drain' | 'cancel';
  /** Report final transcripts later than this (ms after the speech ended). */
  finalDeadlineMs: number | null;
}

/** What a test asks for besides the other phases. Absent: not run. */
export interface PhaseOptions {
  translation?: TranslationOptions;
  pipeline?: PipelineOptions;
}

/** The glossary the bridge registers (English → Spanish only). */
const GLOSSARY = 'hospitality-en-es';

/** The options as fields of the bridge's `start`. */
export function startFields({ translation: t, pipeline: p }: PhaseOptions) {
  const echo = t?.adapter === 'talktual.scripted-echo';
  return {
    ...(t && {
      translation: {
        adapter: t.adapter,
        target: t.target,
        source: { policy: 'explicit', language: 'en' },
        ...(echo && { partials: 'full' }),
        ...(echo && t.target === 'es' && t.glossary && { terminology: GLOSSARY }),
      },
    }),
    ...(p && { pipeline: { stop: p.stop, ...(p.finalDeadlineMs && { deadlines: { transcript_final_ms: p.finalDeadlineMs } }) } }),
  };
}

// --- State --------------------------------------------------------------------

/** The latest translation of one utterance, or why there is none. */
export interface TranslationLine {
  utterance: number;
  revision: number;
  sequence: number;
  state: string;
  text: string;
  target: string;
  adapter: string;
  flags: string[];
  /** Reason, when there is no translation. */
  missing: string | null;
}

export interface TranslationSlice {
  lines: TranslationLine[];
  ended: string | null;
  /** `TranslationStatus`. */
  status: Json | null;
}

export interface StageLine {
  kind: string;
  state: string;
  generation: number;
  detail: string | null;
}

export interface PipelineSlice {
  epoch: number;
  resetEpoch: number;
  stages: StageLine[];
  /** Every end of this session's pipeline (a restart ends one, too). */
  stops: { epoch: number; reason: string; outcomes: [string, string][] }[];
  misses: { stage: string; utterance: number; latencyMs: number; budgetMs: number }[];
  notes: string[];
  failed: string | null;
  /** `PipelineStatus`. */
  status: Json | null;
}

export interface DeliveryLine {
  id: string;
  /** Counts up: the first text of this output is 1. */
  n: number;
  key: string | null;
  revision: number;
  state: string;
  playedMs: number;
  totalMs: number | null;
}

export interface SpeechSlice {
  synthesizer: string;
  /** Test tones, not speech. */
  scripted: boolean;
  deliveries: DeliveryLine[];
  rejected: string | null;
  ended: string | null;
  /** `SpeechOutputStatus`. */
  status: Json | null;
}

export interface PhasesState {
  translation: TranslationSlice | null;
  pipeline: PipelineSlice | null;
  speech: SpeechSlice | null;
  /** The bridge's reply to `catalog`. */
  catalog: Json | null;
}

export const initialPhases: PhasesState = { translation: null, pipeline: null, speech: null, catalog: null };

const emptyTranslation: TranslationSlice = { lines: [], ended: null, status: null };
const emptyPipeline: PipelineSlice = { epoch: 0, resetEpoch: 0, stages: [], stops: [], misses: [], notes: [], failed: null, status: null };
const MAX_LINES = 50;

/** A recognition session starts: its slices are fresh; the loudspeaker is not its own. */
export const phasesStarted = (p: PhasesState): PhasesState => ({ ...p, translation: null, pipeline: null });

/** The connection is gone, and with it the bridge's side of everything. */
export const phasesDisconnected = (p: PhasesState): PhasesState => ({ ...p, speech: p.speech && { ...p.speech, ended: p.speech.ended ?? 'disconnected' } });

const byUtterance = (lines: TranslationLine[], line: TranslationLine) =>
  [line, ...lines.filter((l) => l.utterance !== line.utterance)].sort((a, b) => b.utterance - a.utterance).slice(0, MAX_LINES);

function translationEvent(t: TranslationSlice, kind: string, d: Json): TranslationSlice {
  const known = t.lines.find((l) => l.utterance === (d.source?.utterance ?? d.utterance));
  switch (kind) {
    case 'started':
      return { ...emptyTranslation, status: d.status };
    case 'result':
      if (known && known.missing == null && known.sequence >= d.sequence) return t;
      return {
        ...t,
        lines: byUtterance(t.lines, {
          utterance: d.source.utterance,
          revision: d.source.revision,
          sequence: d.sequence,
          state: d.state,
          text: d.text,
          target: d.target,
          adapter: d.provenance?.adapter,
          flags: d.flags ?? [],
          missing: null,
        }),
      };
    case 'withdrawn':
      // Everything up to a sequence, or (without one) all of the utterance.
      if (!known || (d.through_sequence != null && known.sequence > d.through_sequence)) return t;
      return { ...t, lines: t.lines.filter((l) => l !== known) };
    case 'unavailable':
      if (d.reason === 'empty_source' || (known && known.revision > d.revision)) return t;
      return {
        ...t,
        lines: byUtterance(t.lines, { utterance: d.utterance, revision: d.revision, sequence: -1, state: d.revision_status, text: '', target: '', adapter: (d.adapters ?? []).join(', '), flags: [], missing: d.reason }),
      };
    case 'failed':
      return { ...t, ended: d.error?.code ?? 'failed' };
    case 'stopped':
      return { ...t, ended: d.reason, status: t.status && { ...t.status, running: false, counters: d.counters } };
    default:
      return t;
  }
}

function pipelineEvent(p: PipelineSlice, kind: string, d: Json): PipelineSlice {
  const stage = (line: Partial<StageLine>): PipelineSlice => {
    // The stages of a new run (epoch) are announced before the run itself.
    const old = d.epoch > p.epoch ? [] : p.stages;
    const before = old.find((s) => s.kind === d.stage) ?? { kind: d.stage, state: 'pending', generation: 0, detail: null };
    const now = { ...before, detail: null, ...line };
    return {
      ...p,
      epoch: d.epoch,
      resetEpoch: d.epoch > p.epoch ? 0 : p.resetEpoch,
      stages: old.includes(before) ? old.map((s) => (s === before ? now : s)) : [...old, now],
    };
  };
  switch (kind) {
    case 'stage_started':
      return stage({ state: 'running', generation: d.generation });
    case 'stage_degraded':
      return stage({ state: 'degraded', detail: d.code });
    case 'stage_ended':
      return stage({ state: d.end === 'failed' ? 'failed' : 'ended', detail: d.end });
    case 'pipeline_started':
      return { ...p, epoch: d.epoch, notes: d.notes ?? [] };
    case 'pipeline_reset':
      return { ...p, resetEpoch: d.reset_epoch };
    case 'pipeline_stopped':
      return { ...p, stops: [{ epoch: d.epoch, reason: d.reason, outcomes: d.outcomes ?? [] }, ...p.stops].slice(0, MAX_LINES) };
    case 'pipeline_failed':
      return { ...p, failed: `${d.stage ?? 'pipeline'}: ${d.error?.code ?? d.fault}` };
    case 'deadline_missed':
      return { ...p, misses: [{ stage: d.stage, utterance: d.utterance, latencyMs: d.latency_ms, budgetMs: d.budget_ms }, ...p.misses].slice(0, MAX_LINES) };
    default:
      return p;
  }
}

const DELIVERY_STATE: Record<string, string> = { synthesis_started: 'preparing', playback_started: 'playing', playback_resumed: 'playing', playback_paused: 'paused' };

function speechEvent(v: SpeechSlice, kind: string, d: Json): SpeechSlice {
  const update = (f: (x: DeliveryLine) => Partial<DeliveryLine>): SpeechSlice => ({ ...v, deliveries: v.deliveries.map((x) => (x.id === d.delivery ? { ...x, ...f(x) } : x)) });
  switch (kind) {
    case 'accepted': {
      const line: DeliveryLine = { id: d.delivery, n: (v.deliveries[0]?.n ?? 0) + 1, key: d.utterance?.key ?? null, revision: d.utterance?.revision ?? 0, state: 'waiting', playedMs: 0, totalMs: null };
      return { ...v, rejected: null, deliveries: [line, ...v.deliveries].slice(0, MAX_LINES) };
    }
    case 'rejected':
      return { ...v, rejected: d.code };
    case 'synthesis_started':
    case 'playback_started':
    case 'playback_paused':
    case 'playback_resumed':
      return update(() => ({ state: DELIVERY_STATE[kind] }));
    case 'playback_progress':
      return update((x) => ({ playedMs: d.played_ms, totalMs: d.total_ms ?? x.totalMs }));
    case 'ended':
      return update(() => ({ state: d.outcome, playedMs: d.played_ms }));
    case 'output_ended':
      return { ...v, ended: d.reason, status: d.status ?? v.status };
    default:
      return v;
  }
}

/** Fold one bridge message in. Messages of other phases change nothing. */
export function phasesMessage(p: PhasesState, m: Json): PhasesState {
  switch (m?.type) {
    case 'ce-event': {
      const d = m.data ?? {};
      if (m.topic === 'translation') return { ...p, translation: translationEvent(p.translation ?? emptyTranslation, m.kind, d) };
      if (m.topic === 'orchestration') return { ...p, pipeline: pipelineEvent(p.pipeline ?? emptyPipeline, m.kind, d) };
      if (m.topic === 'delivery' && p.speech) return { ...p, speech: speechEvent(p.speech, m.kind, d) };
      return p;
    }
    case 'status':
      return {
        ...p,
        translation: m.translation ? { ...(p.translation ?? emptyTranslation), status: m.translation } : p.translation,
        pipeline: m.pipeline ? { ...(p.pipeline ?? emptyPipeline), status: m.pipeline } : p.pipeline,
      };
    case 'speech-ready':
      return { ...p, speech: { synthesizer: m.status?.synthesizer, scripted: Boolean(m.status?.scripted), deliveries: [], rejected: null, ended: null, status: m.status } };
    case 'speech':
      return m.op === 'say' || !p.speech ? p : { ...p, speech: { ...p.speech, status: m.result } };
    case 'catalog':
      return { ...p, catalog: m };
    default:
      return p;
  }
}

const words = (v: unknown) => String(v ?? '').replace(/_/g, ' ');

/** Content-free log line of a Phase 6, 7 or 9 event; `null` for other topics. */
export function summarizePhases(topic: string, kind: string, d: Json): string | null {
  if (topic === 'translation') {
    switch (kind) {
      case 'started':
        return `${d.status?.capabilities?.adapter} → ${d.status?.target}`;
      case 'result':
        return `utterance ${d.source?.utterance} rev ${d.source?.revision} ${d.state} #${d.sequence} by ${d.provenance?.adapter}${d.flags?.length ? ` (${d.flags.map(words).join(', ')})` : ''}`;
      case 'unavailable':
      case 'input_rejected':
        return `utterance ${d.utterance} rev ${d.revision}: ${words(d.reason)}`;
      case 'withdrawn':
        return `utterance ${d.utterance}${d.through_sequence != null ? ` up to #${d.through_sequence}` : ''}: ${words(d.reason)}`;
      default:
        return words(d.error?.code ?? d.reason);
    }
  }
  if (topic === 'orchestration') {
    switch (kind) {
      case 'pipeline_started':
        return `epoch ${d.epoch}: ${(d.stages ?? []).join(', ')}`;
      case 'pipeline_reset':
        return `epoch ${d.epoch}, reset ${d.reset_epoch}`;
      case 'pipeline_stopped':
        return `epoch ${d.epoch} (${words(d.reason)}): ${(d.outcomes ?? []).map((o: Json) => `${o[0]} ${words(o[1])}`).join(', ')}`;
      case 'deadline_missed':
        return `${d.stage}, utterance ${d.utterance}: ${d.latency_ms} ms of ${d.budget_ms} ms`;
      default:
        return `${d.stage ?? 'pipeline'}${d.generation != null ? ` generation ${d.generation}` : ''} ${words(d.end ?? d.error?.code ?? d.code ?? d.kind)}`.trim();
    }
  }
  if (topic === 'delivery') {
    switch (kind) {
      case 'output_started':
        return `${d.synthesizer}${d.scripted ? ' (test tones)' : ''}`;
      case 'accepted':
        return `position ${d.position}${d.utterance ? `, ${d.utterance.key} rev ${d.utterance.revision}` : ''}`;
      case 'playback_progress':
        return `${d.played_ms} of ${d.total_ms ?? '?'} ms`;
      case 'ended':
        return `${words(d.outcome)} after ${d.played_ms} ms`;
      default:
        return words(d.code ?? d.reason ?? d.cause ?? d.change);
    }
  }
  return null;
}

// --- Playback -------------------------------------------------------------------

/** Plays the audio frames of the bridge (format: `protocol.rs`, audio version 1). */
export interface PcmPlayer {
  push(frame: ArrayBuffer, sampleRate: number): void;
  close(): void;
}

/** Audio version this page understands. */
const AUDIO_VERSION = 1;
/** Sound is scheduled this far ahead, so frames may arrive unevenly (s). */
const LEAD = 0.12;
/** A frame that would play later than this means the two clocks drifted (s). */
const MAX_AHEAD = 1;

/** Plays each frame at its position, so silence that was not sent stays silent. */
export function browserPlayer(context: () => AudioContext = audioContext): PcmPlayer {
  const ac = context();
  void ac.resume?.();
  const playing = new Set<AudioBufferSourceNode>();
  /** When position 0 is due on the context's clock. */
  let origin: number | null = null;
  return {
    push(frame, sampleRate) {
      const view = new DataView(frame);
      const count = Math.floor((frame.byteLength - 8) / 2);
      if (count <= 0) return;
      const offset = Number(view.getBigUint64(0, true)) / sampleRate;
      let at = origin == null ? -1 : origin + offset;
      if (at < ac.currentTime || at > ac.currentTime + MAX_AHEAD) {
        at = ac.currentTime + LEAD;
        origin = at - offset;
      }
      const buffer = ac.createBuffer(1, count, sampleRate);
      const out = buffer.getChannelData(0);
      for (let i = 0; i < count; i++) out[i] = view.getInt16(8 + i * 2, true) / 0x8000;
      const node = ac.createBufferSource();
      node.buffer = buffer;
      node.connect(ac.destination);
      node.onended = () => playing.delete(node);
      playing.add(node);
      node.start(at);
    },
    close() {
      playing.forEach((n) => n.stop());
      playing.clear();
    },
  };
}

// --- Messages -------------------------------------------------------------------

export type SpeechControl = 'pause' | 'resume' | 'skip' | 'interrupt' | 'cancel_all';

export interface SpeechText {
  text: string;
  /** Cut in instead of waiting. */
  interrupt: boolean;
  /** A higher revision of the same key replaces the earlier text. */
  utterance: { key: string; revision: number };
}

export interface PhaseControls {
  resetTranslation(): void;
  stopTranslation(): void;
  resetPipeline(): void;
  restartPipeline(): void;
  /** Ends the test, in the pipeline's stop mode. */
  stopPipeline(): void;
  /** Phase 10: a CE `ConversationCorrection`. */
  correctConversation(correction: object): void;
  resetConversation(): void;
  listCatalog(): void;
  /** Call it from a click: browsers allow sound only after one. */
  openSpeech(): void;
  say(text: SpeechText): void;
  controlSpeech(control: SpeechControl): void;
  closeSpeech(): void;
}

export interface PhasesHook {
  controls: PhaseControls;
  /** A bridge message, before the state sees it. */
  message(m: Json): void;
  /** A binary frame from the bridge. */
  audio(data: unknown): void;
  /** Silence the loudspeaker: the connection or the page is gone. */
  silence(): void;
}

/** Messages and playback for useEngineLab. */
export function usePhases6to9(send: (m: object) => void, stopCapture: () => void, createPlayer: () => PcmPlayer = browserPlayer): PhasesHook {
  const player = useRef<PcmPlayer | null>(null);
  const rate = useRef<number | null>(null);
  const create = useRef(createPlayer);
  create.current = createPlayer;
  return useMemo(() => {
    const silence = () => {
      player.current?.close();
      player.current = null;
      rate.current = null;
    };
    return {
      silence,
      message(m) {
        if (m.type === 'speech-ready') {
          player.current ??= create.current();
          rate.current = m.sampleRate;
        } else if ((m.type === 'error' && rate.current == null) || (m.type === 'ce-event' && m.kind === 'output_ended')) {
          silence(); // refused, or closed
        }
      },
      audio(data) {
        if (data instanceof ArrayBuffer && rate.current) player.current?.push(data, rate.current);
      },
      controls: {
        resetTranslation: () => send({ type: 'translation-reset' }),
        stopTranslation: () => send({ type: 'translation-stop' }),
        resetPipeline: () => send({ type: 'pipeline-reset' }),
        restartPipeline: () => send({ type: 'pipeline-restart' }),
        stopPipeline: () => {
          stopCapture();
          send({ type: 'pipeline-stop' });
        },
        correctConversation: (correction) => send({ type: 'conversation-correct', correction }),
        resetConversation: () => send({ type: 'conversation-reset' }),
        listCatalog: () => send({ type: 'catalog' }),
        openSpeech: () => {
          silence();
          player.current = create.current();
          send({ type: 'speech-open', audio: AUDIO_VERSION });
        },
        say: (text) => send({ type: 'speech-say', ...text }),
        controlSpeech: (control) => send({ type: 'speech-control', control: { control } }),
        closeSpeech: () => send({ type: 'speech-close' }),
      },
    };
  }, [send, stopCapture]);
}
