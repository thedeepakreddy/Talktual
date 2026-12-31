// Engine Lab, Phase 14: a second connection to the same bridge, through CE's
// versioned public API (`/api/v1`) and the TypeScript client in ../sdk. It
// shows what an outside application would see: the catalog, health, the
// project's sessions (the Lab's own recognitions appear here read-only), a
// live stream of one session's events, usage and the request audit.

import { useCallback, useEffect, useRef, useState } from 'react';
import { CeApiClient, CeApiError, type CeStream, type SessionView, type SocketLike, type StreamItem } from '../sdk';

/* eslint-disable @typescript-eslint/no-explicit-any */
type Json = any;

/** Stream items kept on screen. */
export const API_ITEMS_SHOWN = 40;

export interface ApiFailure {
  category: string;
  code: string;
  message: string;
  correlationId: string | null;
}

export interface FollowedStream {
  session: string;
  stream: string;
  items: StreamItem[];
  received: number;
  finals: string[];
  ended: boolean;
  endReason: string | null;
  duplicates: number;
}

export interface ApiSession {
  session: string;
  key: string;
  state: string;
  replayed: boolean;
}

export interface ApiPanelState {
  status: 'idle' | 'connecting' | 'connected' | 'closed';
  info: Json | null;
  health: Json | null;
  sessions: SessionView[];
  usage: Json | null;
  reconcile: Json | null;
  audit: Json[];
  created: ApiSession | null;
  followed: FollowedStream | null;
  error: ApiFailure | null;
}

const INITIAL: ApiPanelState = {
  status: 'idle',
  info: null,
  health: null,
  sessions: [],
  usage: null,
  reconcile: null,
  audit: [],
  created: null,
  followed: null,
  error: null,
};

const failure = (e: unknown): ApiFailure =>
  e instanceof CeApiError
    ? { category: e.category, code: e.code, message: e.message, correlationId: e.correlationId }
    : { category: 'internal', code: 'client.unexpected', message: String(e), correlationId: null };

/** The final transcript text an event carries, if it is one. */
export function finalText(i: StreamItem): string | null {
  if (i.item !== 'event' || i.event.kind !== 'transcript' || i.event.redacted) return null;
  const d = i.event.data;
  return d?.status === 'final' ? String(d.text?.committed ?? '') : null;
}

export function useCeApi(url: string, openSocket?: (url: string) => SocketLike) {
  const [state, setState] = useState<ApiPanelState>(INITIAL);
  const client = useRef<CeApiClient | null>(null);
  const stream = useRef<CeStream | null>(null);
  const followToken = useRef<object | null>(null);
  const patch = useCallback((p: Partial<ApiPanelState> | ((s: ApiPanelState) => Partial<ApiPanelState>)) => setState((s) => ({ ...s, ...(typeof p === 'function' ? p(s) : p) })), []);

  /** Run one call; a refusal is shown, not thrown. */
  const run = useCallback(
    async <T,>(f: (c: CeApiClient) => Promise<T>): Promise<T | null> => {
      const c = client.current;
      if (!c) return null;
      try {
        const r = await f(c);
        patch({ error: null });
        return r;
      } catch (e) {
        patch({ error: failure(e) });
        if (c.isClosed) patch({ status: 'closed' });
        return null;
      }
    },
    [patch],
  );

  const refresh = useCallback(async () => {
    const health = await run((c) => c.health(2000));
    const sessions = await run((c) => c.listSessions());
    const usage = await run((c) => c.usageSummary());
    const reconcile = await run((c) => c.reconcile());
    const audit = await run((c) => c.audit(8));
    patch({
      ...(health && { health: health.result }),
      ...(sessions && { sessions: sessions.result.sessions }),
      ...(usage && { usage: usage.result }),
      ...(reconcile && { reconcile: reconcile.result }),
      ...(audit && { audit: audit.result.records ?? [] }),
    });
  }, [patch, run]);

  const connect = useCallback(async () => {
    patch({ ...INITIAL, status: 'connecting' });
    try {
      const c = await CeApiClient.connect(url, { project: 'local' }, openSocket);
      client.current = c;
      patch({ status: 'connected' });
      const info = await run((x) => x.info());
      if (info) patch({ info: info.result });
      await refresh();
    } catch (e) {
      patch({ status: 'closed', error: failure(e) });
    }
  }, [openSocket, patch, refresh, run, url]);

  const disconnect = useCallback(() => {
    client.current?.close();
    client.current = null;
    stream.current = null;
    followToken.current = null;
    patch({ status: 'closed' });
  }, [patch]);

  useEffect(() => () => client.current?.close(), []);

  const createSession = useCallback(
    async (again = false) => {
      const key = again ? state.created?.key : undefined;
      const r = await run((c) => c.createSession({ idempotencyKey: key }));
      if (r) patch({ created: { session: r.result.session, key: r.idempotencyKey ?? '', state: r.result.state, replayed: r.replayed } });
      await refresh();
    },
    [patch, refresh, run, state.created?.key],
  );

  const closeSession = useCallback(async () => {
    const c = state.created;
    if (!c) return;
    const r = await run((x) => x.closeSession(c.session));
    if (r) patch({ created: { ...c, state: r.result.state, replayed: r.replayed } });
    await refresh();
  }, [patch, refresh, run, state.created]);

  const follow = useCallback(
    async (session: string, includeContent: boolean) => {
      // Items can arrive in the frames right after the open response, before
      // the call resolves: a token, not the stream object, says whose they are.
      const token = {};
      followToken.current = token;
      stream.current = null;
      patch({ followed: { session, stream: '', items: [], received: 0, finals: [], ended: false, endReason: null, duplicates: 0 } });
      const onItem = (i: StreamItem) =>
        followToken.current === token &&
        setState((st) => {
          const f = st.followed;
          if (!f) return st;
          const text = finalText(i);
          return {
            ...st,
            followed: {
              ...f,
              items: [...f.items, i].slice(-API_ITEMS_SHOWN),
              received: f.received + 1,
              finals: text != null ? [...f.finals, text] : f.finals,
              ended: f.ended || i.item === 'end',
              endReason: i.item === 'end' ? i.reason : f.endReason,
            },
          };
        });
      const s = await run((c) => c.openStream(session, { includeContent, window: 64, onItem }));
      if (followToken.current !== token) return;
      if (!s) {
        patch({ followed: null });
        return;
      }
      stream.current = s;
      patch((st) => ({ followed: st.followed && { ...st.followed, stream: s.id } }));
    },
    [patch, run],
  );

  const stopFollowing = useCallback(async () => {
    const s = stream.current;
    if (s && !s.ended) await run(() => s.cancel());
    if (s) patch((st) => ({ followed: st.followed && { ...st.followed, duplicates: s.duplicates } }));
  }, [patch, run]);

  return { state, connect, disconnect, refresh, createSession, closeSession, follow, stopFollowing };
}

export type CeApiPanel = ReturnType<typeof useCeApi>;
