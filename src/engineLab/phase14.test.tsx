import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { Phase14Api } from '../pages/engineLab/Phase14Api';
import type { SocketLike } from '../sdk';

/* eslint-disable @typescript-eslint/no-explicit-any */
type Json = any;

/** The bridge's `/api/v1`, recorded (see src/sdk/ceApi.test.ts). */
const RECORDED: Json[] = readFileSync(join(__dirname, '../sdk/__fixtures__/bridge-api-session.jsonl'), 'utf8')
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l));
const responses = (op: string) => {
  const out: Json[] = [];
  RECORDED.forEach((l, n) => {
    if (l.c?.op === op) {
      const r = RECORDED.slice(n + 1).find((x) => x.s?.frame === 'response' && x.s.id === l.c.id);
      if (r) out.push(r.s);
    }
  });
  return out;
};
const hostSession = responses('sessions.list')[0].result.sessions.find((s: Json) => s.origin === 'host');
const labStream = responses('streams.open')[1].result.stream;
const labFrames = RECORDED.filter((l) => l.s?.frame === 'stream' && l.s.stream === labStream).map((l) => l.s);

/** A gateway that answers from the recording; stream items follow the open response at once. */
function gateway() {
  const urls: string[] = [];
  const ops: Json[] = [];
  const make = (url: string): SocketLike => {
    urls.push(url);
    const ws: SocketLike = {
      onopen: null,
      onmessage: null,
      onerror: null,
      onclose: null,
      close: () => ws.onclose?.({ code: 1000 }),
      send(text) {
        const f = JSON.parse(text);
        ops.push(f);
        const reply = (result: Json, extra: Json = {}) => ws.onmessage?.({ data: JSON.stringify({ frame: 'response', v: 1, id: f.id, ok: true, result, correlation_id: `gw_${ops.length}`, replayed: false, ...extra }) });
        switch (f.op) {
          case 'system.info':
          case 'system.health':
          case 'usage.reconcile':
            return reply(responses(f.op)[0].result);
          case 'sessions.list':
            return reply({ sessions: [hostSession] });
          case 'usage.summary':
            return reply({ totals: { requests: 4, sessions_created: 1, stream_items_delivered: 11 }, pricing: null });
          case 'audit.list':
            return reply({ records: [{ op: 'sessions.list', outcome: 'ok', replayed: false }] });
          case 'sessions.create': {
            const replayed = ops.filter((o) => o.op === 'sessions.create' && o.idempotency_key === f.idempotency_key).length > 1;
            return reply({ session: 'ses_0123456789abcdef', state: 'active', origin: 'api', closable: true }, { replayed });
          }
          case 'sessions.close':
            return reply({ session: f.body.session, state: 'closed', origin: 'api', closable: false });
          case 'streams.open':
            reply({ stream: labStream, capacity: 256 });
            for (const s of labFrames) ws.onmessage?.({ data: JSON.stringify(s) });
            return;
          default:
            return ws.onmessage?.({ data: JSON.stringify({ frame: 'response', v: 1, id: f.id, ok: false, error: { category: 'invalid_request', code: 'op.unknown', message: 'no such operation', retryable: false }, correlation_id: 'gw_x', replayed: false }) });
        }
      },
    };
    setTimeout(() => ws.onopen?.(), 0);
    return ws;
  };
  return { make, urls, ops };
}

describe('Engine Lab Phase 14 panel (CE-P14-R009)', () => {
  it('connects through the SDK, follows the Lab recognition and shows a replayed create', async () => {
    const gw = gateway();
    render(<Phase14Api url="ws://127.0.0.1:8091" openSocket={gw.make} />);
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Connect to the API' })));
    expect(gw.urls).toEqual(['ws://127.0.0.1:8091/api/v1']);
    expect(await screen.findByText('v1 (1.0)')).toBeTruthy();
    expect(screen.getByText('unavailable')).toBeTruthy(); // API keys
    expect(screen.getByText('none configured')).toBeTruthy();
    expect(screen.getByText('4 / 1 / 11')).toBeTruthy();
    expect(screen.getByText(/Lab recognition, read-only/)).toBeTruthy();
    // Every project-scoped call named the local project.
    expect(gw.ops.filter((o) => o.op !== 'system.info').every((o) => o.project === 'local')).toBe(true);

    // Following the Lab session: items that arrive with the open response are kept.
    await act(async () => fireEvent.click(screen.getByRole('button', { name: /^Follow / })));
    expect(gw.ops.at(-1)).toMatchObject({ op: 'streams.open', body: { session: hostSession.session, include_content: true } });
    expect(await screen.findByText('Heard: “hello world again”')).toBeTruthy();
    expect(screen.getByText('ended · session closed')).toBeTruthy();
    const items = within(screen.getByRole('list', { name: 'Stream items' })).getAllByRole('listitem');
    expect(items).toHaveLength(labFrames.length);
    expect(items.at(-1)!.textContent).toContain('end · session closed');

    // Create, then send again with the same key: replayed, not run twice.
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Create a session' })));
    expect(await screen.findByText(/ran once/)).toBeTruthy();
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Send again with the same key' })));
    expect(await screen.findByText(/replayed: the server returned the stored result/)).toBeTruthy();
    const creates = gw.ops.filter((o) => o.op === 'sessions.create');
    expect(creates).toHaveLength(2);
    expect(creates[1].idempotency_key).toBe(creates[0].idempotency_key);
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Close it' })));
    expect(await screen.findByText(/· closed · key/)).toBeTruthy();
  });

  it('shows a failed connection instead of throwing', async () => {
    const make = (): SocketLike => {
      const ws: SocketLike = { onopen: null, onmessage: null, onerror: null, onclose: null, send: () => {}, close: () => {} };
      setTimeout(() => ws.onerror?.(), 0);
      return ws;
    };
    render(<Phase14Api url="ws://127.0.0.1:9" openSocket={make} />);
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Connect to the API' })));
    expect(await screen.findByRole('alert')).toHaveProperty('textContent', expect.stringContaining('transport.connect_failed'));
    expect(screen.getByText('Disconnected')).toBeTruthy();
  });
});
