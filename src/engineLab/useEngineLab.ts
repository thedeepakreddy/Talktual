// Engine Lab controller: one WebSocket to the Talktual ↔ CE bridge for the
// page's lifetime, microphone capture only between start and stop/abort,
// and the pure reducer in labState.ts for everything shown.

import { useCallback, useEffect, useMemo, useReducer, useRef } from 'react';
import { CE_BRIDGE_URL, RELEASE_TAIL_MS } from '../lib/config';
import { bridgeAddress, remoteHost } from './bridgeAddress';
import { setMicEnabled } from '../lib/audio';
import { startMicPcm, toPcm16, type PcmCapture, type StartPcmCapture, type WebSocketLike } from '../lib/ceSpeech';
import { initialLabState, labReducer, type LabState } from './labState';
import { startFields, usePhases6to9, type PcmPlayer, type PhaseControls, type PhaseOptions } from './phases6to9';

export type LabMode = 'push-to-talk' | 'hands-free';

export interface LabDeps {
  openSocket?: (url: string) => WebSocketLike;
  startCapture?: StartPcmCapture;
  /** Phase 9: plays the bridge's audio. */
  createPlayer?: () => PcmPlayer;
}

export interface StartOptions extends PhaseOptions {
  mode: LabMode;
  analysis: boolean;
  lang: string;
  semantics?: boolean;
  /** Phase 10: assemble speakers, turns and overlaps. */
  conversation?: boolean;
  /** Phase 10: who speaks on this microphone from the first audio. */
  speaker?: string;
  /** Phase 11: keep this session's memory (the user's opt-in). */
  memory?: MemoryOptions;
  /** Phase 12: route policy of the session (the engine's `RoutePolicy`). Absent: no routing. */
  routes?: RoutePolicyInput;
  /** Phase 13: the modalities of the session (the engine's `ModalityPolicy`). Absent: none. */
  modalities?: ModalityPolicyInput;
}

/** Phase 13: a modality the engine can enable. */
export type ModalityKind = 'audio' | 'visual_frame' | 'ocr' | 'captions';

/** Phase 13: the engine's `ModalityPolicy` as this page fills it in (limits: the engine's defaults). */
export interface ModalityPolicyInput {
  enabled: ModalityKind[];
  captions?: { partials: boolean; speakers: boolean };
}

/** Phase 13: who answers a visual permission. */
export type PermissionSide = 'user' | 'platform';

/** The simulated camera: frames are described, never sent (the engine holds no pixels). */
export const LAB_CAMERA = { width: 640, height: 480, format: 'rgba8', frameMs: 40 } as const;

/** Phase 13: the session's modalities. Sources and frames are simulated: metadata only. */
export interface ModalityControls {
  status(): void;
  stop(): void;
  /** Describe the simulated camera (a visual source with a monotonic clock). */
  addCamera(): void;
  /** Register an OCR source (its results take the time of the frame they read). */
  addReader(): void;
  /** Report a host source state: connected, disconnected or failed with a host code. */
  sourceState(source: number, state: 'connected' | 'disconnected' | { failed: string }): void;
  /** Report a visual permission answer (audio permission comes from consent and the platform only). */
  permission(side: PermissionSide, status: 'granted' | 'denied'): void;
  /** Describe frame `sequence` of `camera` (40 ms apart); no pixel data. */
  frame(camera: number, sequence: number): void;
  /** Submit what a reader “read” on a held frame: one region, the right half of the top. */
  ocr(reader: number, sequence: number, frame: { source: number; item: number }, text: string): void;
  /** Ask which capture format a device would deliver. */
  negotiate(device: number, sampleRate: number): void;
}

/** The engine's `ModalityInput` for a described frame (`LAB_CAMERA`, no pixels). */
export function frameInput(camera: number, sequence: number) {
  const at = (ms: number) => ({ ticks: null, at: ms * 1_000_000 });
  return {
    source: camera,
    sequence,
    item: sequence,
    revision: 0,
    discontinuity: null,
    payload: {
      kind: 'frame',
      interval: [at(sequence * LAB_CAMERA.frameMs), at((sequence + 1) * LAB_CAMERA.frameMs)],
      width: LAB_CAMERA.width,
      height: LAB_CAMERA.height,
      format: LAB_CAMERA.format,
      integrity: { integrity: 'not_provided' },
    },
  };
}

/** The engine's `ModalityInput` for a simulated OCR result: no confidence is claimed. */
export function ocrInput(reader: number, sequence: number, frame: { source: number; item: number }, text: string) {
  return {
    source: reader,
    sequence,
    item: sequence,
    revision: 0,
    discontinuity: null,
    payload: {
      kind: 'ocr',
      frame,
      regions: [{ text, bounds: { x: LAB_CAMERA.width / 2, y: 0, width: LAB_CAMERA.width / 2, height: LAB_CAMERA.height / 2 }, confidence: null, language: null }],
      scale: 'unit',
      semantics: 'heuristic_confidence',
      confidence: null,
      language: null,
    },
  };
}

/** Phase 12: the part of the engine's `RoutePolicy` this page can fill in. */
export interface RoutePolicyInput {
  circuit?: { failure_threshold: number; cooldown_ms: number; half_open_probes: number };
}

/** Phase 11: the host's memory decisions. */
export interface MemoryOptions {
  /** What happens when the record limit is reached. */
  onFull: 'stop' | 'drop_oldest';
  /** Keep records this long (ms), or for the whole session (`null`). */
  boundedMs: number | null;
}

export type RevisionPolicy = 'latest' | 'as_recorded';

/** The CE `MemoryPolicy` for a lab session: only the classes that run. */
export function memoryPolicy(o: MemoryOptions, run: { semantics: boolean; conversation: boolean }) {
  return {
    purpose: 'rewind',
    classes: ['transcript', 'lifecycle', ...(run.conversation ? ['conversation'] : []), ...(run.semantics ? ['semantic'] : [])],
    retention: o.boundedMs ? { kind: 'bounded', max_ms: o.boundedMs } : { kind: 'session' },
    on_full: o.onFull,
  };
}

/** Phase 11: memory of the current (or kept) session. */
export interface MemoryControls {
  status(): void;
  /** Stop recording; what is recorded stays. */
  stop(): void;
  /** The first page (no `after`) or the next one. */
  timeline(after?: unknown): void;
  open(revisions: RevisionPolicy): void;
  step(cursor: number, durationMs: number): void;
  seek(cursor: number, position: number): void;
  close(cursor: number): void;
  erase(): void;
  /** Withdraw the Retention consent: memory is erased at once. */
  revoke(): void;
}

/** Records per timeline page in the lab. */
export const TIMELINE_PAGE = 50;

/** Phase 10: who speaks from now on. */
export type SpeakerChoice = { label: string } | { unknown: true } | { clear: true };

export interface EngineLab {
  state: LabState;
  url: string;
  connect(url?: string): void;
  disconnect(): void;
  start(opts: StartOptions): Promise<void>;
  /** Phase 10: say who speaks on this microphone from now on. */
  assertSpeaker(choice: SpeakerChoice): void;
  /** Phase 12: ask for the session's routing now. */
  requestRoutes(): void;
  /** Phase 5: clear the semantic context. */
  resetContext(): void;
  /** Phase 5: record that the user confirmed an observation. */
  confirm(observation: string): void;
  /** Phase 11: memory, timeline and REWIND. */
  memory: MemoryControls;
  /** Phases 6, 7 and 9, and the Phase 10 corrections. */
  phases: PhaseControls;
  /** Phase 13: modalities, sources, permissions, frames and OCR. */
  modality: ModalityControls;
  stop(): void;
  abort(): void;
  reset(): void;
  refreshHealth(): void;
}

export function useEngineLab(deps: LabDeps = {}): EngineLab {
  const [state, dispatch] = useReducer(labReducer, initialLabState);
  const ws = useRef<WebSocketLike | null>(null);
  const capture = useRef<PcmCapture | null>(null);
  /** A capture that is starting (the browser may be asking), and whether it is still wanted. */
  const starting = useRef<{ wanted: boolean } | null>(null);
  const ready = useRef(false);
  const memoryAsked = useRef(false);
  const modalitiesAsked = useRef(false);
  const urlRef = useRef(CE_BRIDGE_URL);
  const openSocket = deps.openSocket ?? ((u: string) => new WebSocket(u) as unknown as WebSocketLike);
  const startCapture = deps.startCapture ?? startMicPcm;

  const stopCapture = useCallback(() => {
    if (starting.current) starting.current.wanted = false;
    capture.current?.stop();
    capture.current = null;
    setMicEnabled(false);
  }, []);

  const send = useCallback((m: object) => {
    const s = ws.current;
    if (s && s.readyState === 1) s.send(JSON.stringify(m));
  }, []);

  const phases = usePhases6to9(send, stopCapture, deps.createPlayer);

  const connect = useCallback(
    (url?: string) => {
      if (url) urlRef.current = bridgeAddress(url);
      ws.current?.close();
      dispatch({ type: 'connecting' });
      let s: WebSocketLike;
      try {
        s = openSocket(urlRef.current);
      } catch {
        dispatch({ type: 'disconnected', error: `Cannot open ${urlRef.current}` });
        return;
      }
      ws.current = s;
      s.binaryType = 'arraybuffer';
      s.onopen = () => {
        dispatch({ type: 'connected' });
        s.send(JSON.stringify({ type: 'info' }));
      };
      s.onmessage = (e) => {
        if (typeof e.data !== 'string') return phases.audio(e.data);
        let msg: { type?: string };
        try {
          msg = JSON.parse(e.data);
        } catch {
          return;
        }
        if (msg.type === 'ready') ready.current = true;
        if (msg.type === 'end' || (msg.type === 'error' && (msg as { fatal?: boolean }).fatal)) {
          ready.current = false;
          stopCapture();
        }
        phases.message(msg);
        dispatch({ type: 'message', msg, at: Date.now() });
        // The bridge keeps a session with memory open after `end`: show
        // what it kept.
        if (msg.type === 'end' && !(msg as { aborted?: boolean }).aborted && memoryAsked.current) {
          s.send(JSON.stringify({ type: 'memory-status' }));
          if (modalitiesAsked.current) s.send(JSON.stringify({ type: 'modality-status' }));
        }
      };
      s.onerror = () => dispatch({ type: 'disconnected', error: `The bridge is not reachable at ${urlRef.current}. ${remoteHost(urlRef.current) ? 'It may be waking up: wait a minute' : 'Start it (see the bridge README)'} and connect again.` });
      s.onclose = () => {
        if (ws.current === s) {
          ws.current = null;
          ready.current = false;
          stopCapture();
          phases.silence();
          dispatch({ type: 'disconnected' });
        }
      };
    },
    [openSocket, stopCapture, phases]
  );

  const disconnect = useCallback(() => {
    const s = ws.current;
    ws.current = null;
    stopCapture();
    phases.silence();
    s?.close();
    dispatch({ type: 'disconnected' });
  }, [stopCapture, phases]);

  const start = useCallback(
    async ({ mode, analysis, lang, semantics = false, conversation = false, speaker, memory, routes, translation, pipeline, modalities }: StartOptions) => {
      if (!ws.current || ws.current.readyState !== 1 || capture.current || starting.current) return;
      memoryAsked.current = Boolean(memory);
      modalitiesAsked.current = Boolean(modalities);
      dispatch({ type: 'session-start', memory: Boolean(memory) });
      ready.current = false;
      const held: ArrayBuffer[] = [];
      let cap: PcmCapture;
      const request = { wanted: true };
      starting.current = request;
      try {
        cap = await startCapture((chunk) => {
          const buf = toPcm16(chunk);
          if (ready.current) ws.current?.send(buf);
          else if (held.length < 150) held.push(buf); // ≤ ~3 s before ready
        });
      } catch (err) {
        dispatch({ type: 'message', msg: { type: 'error', code: 'microphone', message: String(err), fatal: true }, at: Date.now() });
        return;
      } finally {
        starting.current = null;
      }
      if (!request.wanted) {
        // Let go, or left, before the microphone was there: it stays off.
        cap.stop();
        setMicEnabled(false);
        dispatch({ type: 'message', msg: { type: 'end', aborted: true }, at: Date.now() });
        return;
      }
      capture.current = cap;
      setMicEnabled(true);
      send({
        type: 'start',
        lang,
        sampleRate: cap.sampleRate,
        segmentation: mode === 'hands-free' ? 'activity' : 'continuous',
        diagnostics: true,
        analysis,
        semantics,
        conversation,
        ...(conversation && speaker ? { speaker } : {}),
        ...(memory ? { memory: memoryPolicy(memory, { semantics, conversation }) } : {}),
        ...(routes ? { routes } : {}),
        ...startFields({ translation, pipeline }),
        ...(modalities ? { modalities } : {}),
      });
      // Flush what was captured while the bridge was getting ready.
      const flush = () => {
        if (!ready.current) {
          if (capture.current === cap) setTimeout(flush, 20);
          return;
        }
        held.splice(0).forEach((b) => ws.current?.send(b));
      };
      flush();
    },
    [send, startCapture]
  );

  const stop = useCallback(() => {
    if (starting.current) starting.current.wanted = false;
    if (!capture.current) return;
    const cap = capture.current;
    setTimeout(() => {
      if (capture.current === cap) stopCapture();
      send({ type: 'stop' });
    }, RELEASE_TAIL_MS);
  }, [send, stopCapture]);

  const abort = useCallback(() => {
    stopCapture();
    send({ type: 'abort' });
  }, [send, stopCapture]);

  const reset = useCallback(() => send({ type: 'reset' }), [send]);
  const refreshHealth = useCallback(() => send({ type: 'health' }), [send]);
  const resetContext = useCallback(() => send({ type: 'reset-context' }), [send]);
  const confirm = useCallback((observation: string) => send({ type: 'confirm', observation }), [send]);
  const assertSpeaker = useCallback(
    (c: SpeakerChoice) => send('label' in c ? { type: 'speaker', label: c.label } : 'unknown' in c ? { type: 'speaker', unknown: true } : { type: 'speaker' }),
    [send]
  );
  const requestRoutes = useCallback(() => send({ type: 'routes' }), [send]);

  const memory = useMemo<MemoryControls>(
    () => ({
      status: () => send({ type: 'memory-status' }),
      stop: () => send({ type: 'memory-stop' }),
      timeline: (after?: unknown) => {
        if (after == null) dispatch({ type: 'memory-timeline-reset' });
        send({ type: 'timeline', query: { limit: TIMELINE_PAGE, ...(after != null ? { after } : {}) } });
      },
      open: (revisions: RevisionPolicy) => send({ type: 'rewind-open', request: { revisions } }),
      step: (cursor: number, durationMs: number) => send({ type: 'rewind-step', cursor, step: { duration_ms: durationMs } }),
      seek: (cursor: number, position: number) => send({ type: 'rewind-seek', cursor, position }),
      close: (cursor: number) => send({ type: 'rewind-close', cursor }),
      erase: () => send({ type: 'memory-erase' }),
      revoke: () => send({ type: 'memory-revoke' }),
    }),
    [send]
  );

  const modality = useMemo<ModalityControls>(
    () => ({
      status: () => send({ type: 'modality-status' }),
      stop: () => send({ type: 'modality-stop' }),
      addCamera: () =>
        send({
          type: 'modality-source',
          spec: { modality: 'visual_frame', clock: { clock: 'monotonic' }, capabilities: { formats: [LAB_CAMERA.format], max_width: LAB_CAMERA.width, max_height: LAB_CAMERA.height } },
        }),
      addReader: () => send({ type: 'modality-source', spec: { modality: 'ocr' } }),
      sourceState: (source, state) =>
        send({ type: 'modality-source-state', source, state: typeof state === 'string' ? { state } : { state: 'failed', code: state.failed } }),
      permission: (side, status) => send({ type: 'modality-permission', report: { modality: 'visual_frame', status, source: side, scope: { scope: 'session' } } }),
      frame: (camera, sequence) => send({ type: 'modality-submit', input: frameInput(camera, sequence) }),
      ocr: (reader, sequence, frame, text) => send({ type: 'modality-submit', input: ocrInput(reader, sequence, frame, text) }),
      negotiate: (device, sampleRate) => send({ type: 'modality-negotiate', device, preference: { sample_rate: sampleRate, channels: 1 } }),
    }),
    [send]
  );

  useEffect(() => () => {
    if (starting.current) starting.current.wanted = false;
    capture.current?.stop();
    phases.silence();
    ws.current?.close();
  }, [phases]);

  return { state, url: urlRef.current, connect, disconnect, start, stop, abort, reset, refreshHealth, resetContext, confirm, assertSpeaker, memory, phases: phases.controls, requestRoutes, modality };
}
