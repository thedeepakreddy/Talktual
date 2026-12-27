// @vitest-environment jsdom
// The page that the engine serves itself: one button, for a test from a phone.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { EnginePage } from '../pages/EnginePage';
import type { PcmCapture } from '../lib/ceSpeech';

const mic = vi.hoisted(() => ({ setMicEnabled: vi.fn() }));
vi.mock('../lib/audio', () => ({ getMic: vi.fn(), setMicEnabled: mic.setMicEnabled, audioContext: vi.fn() }));
vi.mock('../lib/config', async (original) => ({ ...(await original<object>()), CE_BRIDGE_URL: 'wss://lab.example', ENGINE_SERVES_PAGE: true }));

class Sock {
  binaryType = '';
  readyState = 0;
  sent: unknown[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: (() => void) | null = null;
  send(d: unknown) {
    this.sent.push(d);
  }
  close() {
    this.readyState = 3;
  }
  open() {
    this.readyState = 1;
    act(() => this.onopen?.());
  }
  fail() {
    this.readyState = 3;
    act(() => this.onerror?.());
    act(() => this.onclose?.());
  }
  push(m: object) {
    act(() => this.onmessage?.({ data: JSON.stringify(m) }));
  }
  asked(type: string) {
    return this.sent.filter((d) => typeof d === 'string').map((d) => JSON.parse(d as string)).filter((m) => m.type === type);
  }
}

const transcript = (committed: string, status: string) => ({
  type: 'ce-event', topic: 'speech', kind: 'transcript', sequence: 1, privacy: 'content',
  data: { status, text: { committed, provisional: '' }, meta: { utterance: 0, time_range: [0, 1e9] }, final_reason: 'end_of_stream' },
});

function open(startCapture: () => Promise<PcmCapture> = async () => ({ sampleRate: 48000, stop: vi.fn() })) {
  const socks: Sock[] = [];
  const page = render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket: () => (socks.push(new Sock()), socks.at(-1) as never), startCapture }} />);
  return { socks, page };
}
const button = (name: string) => screen.getByRole('button', { name }) as HTMLButtonElement;
const says = (t: string | RegExp) => expect(document.body.textContent).toMatch(t);

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  mic.setMicEnabled.mockClear();
});

describe('the quick test', () => {
  it('connects by itself and shows the words after one tap on Start and one on Stop', async () => {
    const { socks } = open();
    expect(socks).toHaveLength(1);
    expect(button('Start').disabled).toBe(true);
    says('your voice leaves this device and goes over the internet to lab.example');
    socks[0].open();
    says(/Tap Start/);
    await act(async () => void fireEvent.click(button('Start')));
    // Only what the words need: the free server is small.
    expect(socks[0].asked('start')).toEqual([expect.objectContaining({ segmentation: 'continuous', lang: 'en-US', analysis: false, semantics: false, conversation: false })]);
    socks[0].push({ type: 'ready', adapter: 'a', model: null, segmentation: 'continuous' });
    says(/Listening/);
    socks[0].push(transcript('GOOD', 'partial'));
    says('GOOD');
    fireEvent.click(button('Stop'));
    await act(async () => void vi.advanceTimersByTime(1000));
    expect(socks[0].asked('stop')).toHaveLength(1);
    says(/Working/);
    socks[0].push(transcript('GOOD EVENING', 'final'));
    socks[0].push({ type: 'end', aborted: false });
    says('GOOD EVENING');
    expect(button('Start').disabled).toBe(false);
  });

  it('says so when it heard no words', async () => {
    const { socks } = open();
    socks[0].open();
    await act(async () => void fireEvent.click(button('Start')));
    fireEvent.click(button('Stop'));
    await act(async () => void vi.advanceTimersByTime(1000));
    socks[0].push({ type: 'end', aborted: false });
    says(/No words/);
  });

  it('keeps trying while the server wakes up, then offers to try again', () => {
    const { socks } = open();
    socks[0].fail();
    says(/Waking/);
    act(() => void vi.advanceTimersByTime(5000));
    expect(socks).toHaveLength(2);
    socks[1].open();
    says(/Tap Start/);
    for (let i = 0; i < 40; i++) {
      socks.at(-1)!.fail();
      act(() => void vi.advanceTimersByTime(5000));
    }
    const tried = socks.length;
    expect(tried).toBeLessThan(35);
    says(/does not answer/);
    fireEvent.click(button('Try again'));
    expect(socks).toHaveLength(tried + 1);
  });

  it('says what to do when the microphone is blocked', async () => {
    const { socks } = open(async () => {
      throw new DOMException('denied', 'NotAllowedError');
    });
    socks[0].open();
    await act(async () => void fireEvent.click(button('Start')));
    expect(screen.getByRole('alert').textContent).toMatch(/Allow the microphone/);
    expect(button('Start').disabled).toBe(false);
  });

  it('opens the full Engine Lab on the same connection', () => {
    const { socks } = open();
    socks[0].open();
    expect(screen.queryByRole('heading', { name: /^Phase 1 ·/ })).toBeNull();
    fireEvent.click(button('Show everything'));
    expect(screen.getByRole('heading', { name: /^Phase 1 ·/ })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Disconnect' })).toBeTruthy();
    expect(socks).toHaveLength(1);
  });
});

/** The first press makes the browser ask; answering means letting go. */
describe('letting go before the microphone is there', () => {
  const pending = () => {
    let allow!: (c: PcmCapture) => void;
    const capture = { sampleRate: 48000, stop: vi.fn() };
    const start = vi.fn(() => new Promise<PcmCapture>((r) => (allow = r)));
    return { capture, start, allow: () => act(async () => allow(capture)) };
  };

  it('does not leave the microphone on', async () => {
    const m = pending();
    const { socks } = open(m.start);
    socks[0].open();
    fireEvent.click(button('Show everything'));
    fireEvent.pointerDown(button('Hold to talk'));
    fireEvent.pointerUp(screen.getByRole('button', { name: /release to finish/ }));
    await m.allow();
    expect(m.capture.stop).toHaveBeenCalled();
    expect(mic.setMicEnabled).not.toHaveBeenCalledWith(true);
    expect(socks[0].asked('start')).toEqual([]);
    // Holding again works.
    fireEvent.pointerDown(button('Hold to talk'));
    await m.allow();
    expect(socks[0].asked('start')).toHaveLength(1);
  });

  it('does not turn it on after the page was left', async () => {
    const m = pending();
    const { socks, page } = open(m.start);
    socks[0].open();
    fireEvent.click(button('Start'));
    page.unmount();
    await m.allow();
    expect(m.capture.stop).toHaveBeenCalled();
    expect(mic.setMicEnabled).not.toHaveBeenCalledWith(true);
  });

  it('asks for it once, however often Start is pressed', async () => {
    const m = pending();
    const { socks } = open(m.start);
    socks[0].open();
    fireEvent.click(button('Show everything'));
    fireEvent.pointerDown(button('Hold to talk'));
    fireEvent.pointerDown(screen.getByRole('button', { name: /release to finish/ }));
    expect(m.start).toHaveBeenCalledTimes(1);
  });
});
