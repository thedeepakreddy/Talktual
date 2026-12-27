import { expect, it, vi } from 'vitest';
import { startMicPcm, WORKLET } from './ceSpeech';

const calls = vi.hoisted(() => [] as string[]);
vi.mock('./audio', () => ({
  getMic: async () => (calls.push('mic'), {}),
  setMicEnabled: vi.fn(),
  audioContext: () => ({ state: 'suspended', resume: async () => void calls.push('resume'), createMediaStreamSource: () => ({ connect() {} }), createGain: () => ({ gain: {}, connect() {} }), createScriptProcessor: () => ({ connect() {} }), sampleRate: 48000 }),
}));

it('sends the microphone in pieces of about 20 ms and loses no sample', () => {
  let Tap!: new () => { port: { postMessage: (b: Float32Array) => void }; process(i: Float32Array[][]): boolean };
  class Processor {
    port = { postMessage: (b: Float32Array) => void got.push(b) };
  }
  const got: Float32Array[] = [];
  new Function('AudioWorkletProcessor', 'registerProcessor', WORKLET)(Processor, (_: string, c: typeof Tap) => (Tap = c));
  const tap = new Tap();
  // 128 samples at a time, as browsers call it (the buffer is reused).
  const block = new Float32Array(128);
  for (let n = 0; n < 24; n++) {
    block.forEach((_, i) => (block[i] = n * 128 + i));
    expect(tap.process([[block]])).toBe(true);
  }
  expect(got.map((b) => b.length)).toEqual([1024, 1024, 1024]);
  expect(got.flatMap((b) => [...b])).toEqual(Array.from({ length: 3072 }, (_, i) => i));
  expect(tap.process([[]])).toBe(true);
});

it('starts the audio within the tap, before it waits for the microphone', async () => {
  await startMicPcm(() => undefined);
  expect(calls[0]).toBe('resume');
  expect(calls).toContain('mic');
});
