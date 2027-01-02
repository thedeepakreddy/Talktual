import { describe, expect, it, vi } from 'vitest';
import { EngineLink, EngineUnavailable, EngineUntranslated, ENGINE_RETRY_MS, type EngineSocket, type FramePlayer } from './engineLink';

/** A socket the test drives: what the page sent, and what the "bridge" answers. */
class FakeSocket implements EngineSocket {
  binaryType = 'blob';
  readyState = 0;
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: (() => void) | null = null;
  sent: Record<string, unknown>[] = [];
  closed = false;
  constructor(readonly url: string) {}
  send(data: string) {
    this.sent.push(JSON.parse(data));
  }
  close() {
    this.closed = true;
  }
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
  say(m: object) {
    this.onmessage?.({ data: JSON.stringify(m) });
  }
  frame(buf: ArrayBuffer) {
    this.onmessage?.({ data: buf });
  }
}

const flush = () => new Promise((r) => setTimeout(r, 0));

function setup(available = true) {
  const sockets: FakeSocket[] = [];
  let now = 1_000;
  const link = new EngineLink({
    openSocket: (url) => {
      const s = new FakeSocket(url);
      sockets.push(s);
      return s;
    },
    available: () => available,
    now: () => now,
  });
  return { link, sockets, advance: (ms: number) => (now += ms) };
}

/** Open the pair session the first translate made, and make it ready. */
async function ready(s: FakeSocket) {
  s.open();
  s.say({ type: 'ready', adapter: 'talktual.host-text' });
  await flush();
}

describe('engine translation', () => {
  it('starts a text session for the pair with remote processing, and answers phrases in order', async () => {
    const { link, sockets } = setup();
    const a = link.translate('नमस्ते', 'hi-IN', 'es-ES');
    const b = link.translate('फिर मिलेंगे', 'hi-IN', 'es-ES');
    expect(sockets).toHaveLength(1);
    expect(sockets[0].url).toMatch(/\/engine$/);
    await ready(sockets[0]);
    const start = sockets[0].sent[0];
    expect(start).toMatchObject({ type: 'start', lang: 'hi-IN', input: 'text', cloud: true });
    expect(start.translation).toMatchObject({ target: 'es', adapter: 'talktual.default', source: { policy: 'explicit', language: 'hi-IN' }, privacy: { allow_remote: true } });
    expect(sockets[0].sent.slice(1)).toEqual([
      { type: 'text', text: 'नमस्ते', final: true },
      { type: 'text', text: 'फिर मिलेंगे', final: true },
    ]);
    const s = sockets[0];
    s.say({ type: 'final', utterance: 1, text: 'नमस्ते' });
    s.say({ type: 'final', utterance: 2, text: 'फिर मिलेंगे' });
    // Answers may come in any order; each goes to its own phrase.
    s.say({ type: 'translated', utterance: 2, text: 'hasta luego', target: 'es', adapter: 'talktual.services' });
    s.say({ type: 'translated', utterance: 1, text: 'hola', target: 'es', adapter: 'talktual.services' });
    await expect(a).resolves.toBe('hola');
    await expect(b).resolves.toBe('hasta luego');
    expect(link.current).toBe('connected');
  });

  it('reports what the engine could not translate, and a rate limit, without inventing text', async () => {
    const { link, sockets } = setup();
    const a = link.translate('one', 'en', 'xx');
    await ready(sockets[0]);
    sockets[0].say({ type: 'final', utterance: 1, text: 'one' });
    sockets[0].say({ type: 'untranslated', utterance: 1, reason: 'unsupported_pair' });
    await expect(a).rejects.toBeInstanceOf(EngineUntranslated);
    const b = link.translate('two', 'en', 'xx');
    await flush();
    sockets[0].say({ type: 'error', code: 'bridge.rate_limited', message: 'x', fatal: false });
    await expect(b).rejects.toMatchObject({ rateLimited: true });
  });

  it('an empty final (the engine closing its open utterance) answers nothing', async () => {
    const { link, sockets } = setup();
    const a = link.translate('hello', 'en', 'es');
    await ready(sockets[0]);
    sockets[0].say({ type: 'final', utterance: 0, text: '' });
    sockets[0].say({ type: 'final', utterance: 1, text: 'hello' });
    sockets[0].say({ type: 'translated', utterance: 0, text: 'WRONG' });
    sockets[0].say({ type: 'translated', utterance: 1, text: 'hola' });
    await expect(a).resolves.toBe('hola');
  });

  it('a caller that gives up gets an AbortError; the late answer goes nowhere', async () => {
    const { link, sockets } = setup();
    const ac = new AbortController();
    const a = link.translate('hello', 'en', 'es', ac.signal);
    const b = link.translate('bye', 'en', 'es');
    await ready(sockets[0]);
    ac.abort();
    await expect(a).rejects.toMatchObject({ name: 'AbortError' });
    sockets[0].say({ type: 'final', utterance: 1, text: 'hello' });
    sockets[0].say({ type: 'final', utterance: 2, text: 'bye' });
    sockets[0].say({ type: 'translated', utterance: 1, text: 'hola' });
    sockets[0].say({ type: 'translated', utterance: 2, text: 'adiós' });
    await expect(b).resolves.toBe('adiós');
  });

  it('an unreachable engine is reported unavailable and not retried for a while', async () => {
    const { link, sockets, advance } = setup();
    const a = link.translate('hello', 'en', 'es');
    sockets[0].onerror?.();
    await expect(a).rejects.toBeInstanceOf(EngineUnavailable);
    expect(link.current).toBe('unavailable');
    expect(link.usable()).toBe(false);
    await expect(link.translate('again', 'en', 'es')).rejects.toBeInstanceOf(EngineUnavailable);
    expect(sockets).toHaveLength(1);
    advance(ENGINE_RETRY_MS);
    expect(link.usable()).toBe(true);
  });

  it('a session refused at start (fatal error) is unavailable', async () => {
    const { link, sockets } = setup();
    const a = link.translate('hello', 'en', 'es');
    sockets[0].open();
    sockets[0].say({ type: 'error', code: 'invalid_config', message: 'x', fatal: true });
    await expect(a).rejects.toBeInstanceOf(EngineUnavailable);
  });

  it('a server without the engine is never contacted', async () => {
    const { link, sockets } = setup(false);
    expect(link.usable()).toBe(false);
    await expect(link.translate('hello', 'en', 'es')).rejects.toBeInstanceOf(EngineUnavailable);
    expect(sockets).toHaveLength(0);
    expect(link.current).toBe('off');
  });

  it('close() ends every session', async () => {
    const { link, sockets } = setup();
    const a = link.translate('hello', 'en', 'es');
    await ready(sockets[0]);
    link.close();
    await expect(a).rejects.toThrow();
    expect(sockets[0].closed).toBe(true);
  });
});

describe('engine speech', () => {
  function player() {
    const pushed: number[] = [];
    let stopped = false;
    const p: FramePlayer = {
      push: (frame) => pushed.push(frame.byteLength),
      remaining: () => 0,
      stop: () => {
        stopped = true;
      },
    };
    return { p, pushed, stopped: () => stopped };
  }

  async function open(link: EngineLink, sockets: FakeSocket[], pl: FramePlayer, signal = new AbortController().signal) {
    const r = link.speak('hola', 'es-ES', pl, signal);
    const s = sockets[sockets.length - 1];
    s.open();
    expect(s.sent[0]).toEqual({ type: 'speech-open', audio: 1, config: { synthesizer: 'talktual.default', allow_remote: true } });
    s.say({ type: 'speech-ready', audioVersion: 1, sampleRate: 24000, channels: 1, status: {} });
    await flush();
    expect(s.sent[1]).toEqual({ type: 'speech-say', text: 'hola', lang: 'es-ES' });
    return { r, s };
  }

  it('plays the delivery’s frames once it starts and finishes when the engine says completed', async () => {
    const { link, sockets } = setup();
    const pl = player();
    const { r, s } = await open(link, sockets, pl.p);
    s.frame(new ArrayBuffer(16)); // before the receipt: not this delivery's
    s.say({ type: 'speech', op: 'say', result: { delivery: 'd1', position: 0 } });
    s.say({ type: 'ce-event', topic: 'delivery', kind: 'playback_started', data: { delivery: 'd1' } });
    s.frame(new ArrayBuffer(4808));
    s.say({ type: 'ce-event', topic: 'delivery', kind: 'ended', data: { delivery: 'd1', outcome: 'completed' } });
    await expect(r).resolves.toBe('ok');
    expect(pl.pushed).toEqual([4808]);
  });

  it('a delivery the engine could not complete is failed (the caller uses the browser voice)', async () => {
    const { link, sockets } = setup();
    const { r, s } = await open(link, sockets, player().p);
    s.say({ type: 'speech', op: 'say', result: { delivery: 'd1' } });
    s.say({ type: 'ce-event', topic: 'delivery', kind: 'ended', data: { delivery: 'd1', outcome: 'failed' } });
    await expect(r).resolves.toBe('failed');
  });

  it('cancelling stops the sound and cancels in the engine', async () => {
    const { link, sockets } = setup();
    const pl = player();
    const ac = new AbortController();
    const { r, s } = await open(link, sockets, pl.p, ac.signal);
    s.say({ type: 'speech', op: 'say', result: { delivery: 'd1' } });
    ac.abort();
    await expect(r).resolves.toBe('cancelled');
    expect(pl.stopped()).toBe(true);
    expect(s.sent[2]).toEqual({ type: 'speech-control', control: { control: 'cancel_all' } });
  });

  /** Open an output whose synthesizer is `synthesizer`, and speak with `shape`. */
  async function openShaped(link: EngineLink, sockets: FakeSocket[], synthesizer: string, shape = { targetF0Hz: 700, rate: 1.1 }) {
    const r = link.speak('szia', 'hu', player().p, new AbortController().signal, shape);
    const s = sockets[sockets.length - 1];
    s.open();
    s.say({ type: 'speech-ready', audioVersion: 1, sampleRate: 24000, channels: 1, status: { synthesizer } });
    await flush();
    return { r, s };
  }

  it('the own voice gets the speaker’s coarse hints, in the bridge’s ranges', async () => {
    const { link, sockets } = setup();
    const { r, s } = await openShaped(link, sockets, 'talktual.own');
    expect(s.sent[1]).toEqual({ type: 'speech-say', text: 'szia', lang: 'hu', shape: { targetF0Hz: 500, rate: 1.1 } });
    s.say({ type: 'speech', op: 'say', result: { delivery: 'd1' } });
    s.say({ type: 'ce-event', topic: 'delivery', kind: 'ended', data: { delivery: 'd1', outcome: 'completed' } });
    await expect(r).resolves.toBe('ok');
  });

  it('with the server’s voice, hints are left to the direct path', async () => {
    const { link, sockets } = setup();
    const { r, s } = await openShaped(link, sockets, 'talktual.services');
    await expect(r).resolves.toBe('unavailable');
    expect(s.sent).toHaveLength(1); // speech-open only: nothing was said
    expect(link.current).not.toBe('unavailable'); // the engine stays usable
  });

  it('a language the own voice lacks is unsupported, and the engine stays usable', async () => {
    const { link, sockets } = setup();
    const { r, s } = await openShaped(link, sockets, 'talktual.own');
    s.say({ type: 'error', code: 'bridge.voice_language', message: 'x', fatal: false });
    await expect(r).resolves.toBe('unsupported');
    expect(link.usable()).toBe(true);
  });

  it('an engine that cannot open a speech output is unavailable', async () => {
    const { link, sockets } = setup();
    const r = link.speak('hola', 'es', player().p, new AbortController().signal);
    sockets[0].open();
    sockets[0].say({ type: 'error', code: 'delivery.denied', message: 'x', fatal: false });
    await expect(r).resolves.toBe('unavailable');
    expect(link.current).toBe('unavailable');
  });
});

describe('the verifier’s checks on a translation (malformed input)', () => {
  it('keeps only known check names from a list, and nothing from anything else', async () => {
    const { link, sockets } = setup();
    const cases: Array<[unknown, string[]]> = [
      [['number_mismatch'], ['number_mismatch']],
      [['protected_span_lost', 'number_mismatch'], ['protected_span_lost', 'number_mismatch']],
      [[], []],
      [undefined, []],
      [null, []],
      ['number_mismatch', []],
      [{ 0: 'number_mismatch' }, []],
      [[1, null, { x: 1 }, 'NUMBER_MISMATCH', 'made_up'], []],
      [Array(50).fill('number_mismatch'), Array(4).fill('number_mismatch')],
    ];
    let u = 0;
    for (const [check, want] of cases) {
      const p = link.translateChecked(`phrase ${u}`, 'en', 'hu');
      await flush();
      if (u === 0) await ready(sockets[0]);
      u++;
      sockets[0].say({ type: 'final', utterance: u, text: `phrase ${u}` });
      sockets[0].say({ type: 'translated', utterance: u, text: `mondat ${u}`, ...(check === undefined ? {} : { check }) });
      await expect(p).resolves.toEqual({ text: `mondat ${u}`, check: want });
    }
  });

  it('translate() still answers with the text alone', async () => {
    const { link, sockets } = setup();
    const p = link.translate('at 7', 'en', 'hu');
    await flush();
    await ready(sockets[0]);
    sockets[0].say({ type: 'final', utterance: 1, text: 'at 7' });
    sockets[0].say({ type: 'translated', utterance: 1, text: '1-kor', check: ['number_mismatch'] });
    await expect(p).resolves.toBe('1-kor');
  });
});

describe('translateText uses the engine when the server has it', () => {
  it('falls back to the direct request when the engine is unreachable', async () => {
    vi.resetModules();
    const { setEngineLinkForTests, EngineLink: Link } = await import('./engineLink');
    const sockets: FakeSocket[] = [];
    setEngineLinkForTests(
      new Link({
        openSocket: (url) => {
          const s = new FakeSocket(url);
          sockets.push(s);
          queueMicrotask(() => s.onerror?.());
          return s;
        },
        available: () => true,
      })
    );
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ text: 'hola (direct)' }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);
    const { translateText } = await import('./translate');
    await expect(translateText('hello', 'en', 'es')).resolves.toBe('hola (direct)');
    expect(sockets).toHaveLength(1);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    vi.unstubAllGlobals();
    setEngineLinkForTests(null);
  });

  it('uses the engine’s answer and never asks the server a second time', async () => {
    vi.resetModules();
    const { setEngineLinkForTests, EngineLink: Link } = await import('./engineLink');
    const sockets: FakeSocket[] = [];
    setEngineLinkForTests(
      new Link({
        openSocket: (url) => {
          const s = new FakeSocket(url);
          sockets.push(s);
          return s;
        },
        available: () => true,
      })
    );
    const fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);
    const { translateText, TranslationError } = await import('./translate');
    const p = translateText('hello', 'en', 'es');
    await flush();
    await ready(sockets[0]);
    sockets[0].say({ type: 'final', utterance: 1, text: 'hello' });
    sockets[0].say({ type: 'translated', utterance: 1, text: 'hola' });
    await expect(p).resolves.toBe('hola');
    const q = translateText('bye', 'en', 'es');
    await flush();
    sockets[0].say({ type: 'final', utterance: 2, text: 'bye' });
    sockets[0].say({ type: 'untranslated', utterance: 2, reason: 'adapter_failed' });
    await expect(q).rejects.toBeInstanceOf(TranslationError);
    expect(fetchMock).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
    setEngineLinkForTests(null);
  });

  it('carries the verifier’s number check to the segment result, and caches it with the text', async () => {
    vi.resetModules();
    const { setEngineLinkForTests, EngineLink: Link } = await import('./engineLink');
    const sockets: FakeSocket[] = [];
    setEngineLinkForTests(
      new Link({
        openSocket: (url) => {
          const s = new FakeSocket(url);
          sockets.push(s);
          return s;
        },
        available: () => true,
      })
    );
    vi.stubGlobal('fetch', vi.fn());
    const { translateSegment } = await import('./translate');
    const p = translateSegment({ segmentId: 's1', text: 'The bus leaves at 7:30.', from: 'en', to: 'hu' });
    await flush();
    await ready(sockets[0]);
    sockets[0].say({ type: 'final', utterance: 1, text: 'The bus leaves at 7:30.' });
    // Unknown check names are dropped, not shown.
    sockets[0].say({ type: 'translated', utterance: 1, text: 'A busz 1:30-kor indul.', check: ['number_mismatch', 'made_up'] });
    await expect(p).resolves.toMatchObject({ status: 'translated', text: 'A busz 1:30-kor indul.', checkNumbers: true });
    // From the cache: the same answer, still marked.
    await expect(translateSegment({ segmentId: 's2', text: 'The bus leaves at 7:30.', from: 'en', to: 'hu' })).resolves.toMatchObject({ checkNumbers: true });
    // A translation with nothing to check is not marked.
    const q = translateSegment({ segmentId: 's3', text: 'Thank you.', from: 'en', to: 'hu' });
    await flush();
    sockets[0].say({ type: 'final', utterance: 2, text: 'Thank you.' });
    sockets[0].say({ type: 'translated', utterance: 2, text: 'Köszönöm.' });
    const r = await q;
    expect(r.status).toBe('translated');
    expect(r.checkNumbers).toBeUndefined();
    vi.unstubAllGlobals();
    setEngineLinkForTests(null);
  });
});
