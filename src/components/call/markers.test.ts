import { describe, expect, it } from 'vitest';
import { markersFor } from './ConversationFeed';
import type { SegmentRecord } from '../../engine/events';

const seg = (over: Partial<SegmentRecord> = {}): SegmentRecord => ({
  id: 's1',
  speaker: 'peer',
  speakerName: 'Luis',
  original: 'a las 7:30',
  translated: 'at 1:30',
  sourceLang: 'es-ES',
  targetLang: 'en-US',
  translation: 'translated',
  createdAt: 1,
  ...over,
});

describe('caption markers: the number check', () => {
  it('a flagged line says to check the numbers, for either speaker', () => {
    expect(markersFor(seg({ checkNumbers: true }))).toContain('Check the numbers — the translation may have changed one');
    expect(markersFor(seg({ speaker: 'local', checkNumbers: true }))).toContain('Check the numbers — the translation may have changed one');
  });

  it('an unflagged line has no such marker', () => {
    expect(markersFor(seg()).some((m) => /numbers/i.test(m))).toBe(false);
    expect(markersFor(seg({ checkNumbers: undefined })).some((m) => /numbers/i.test(m))).toBe(false);
  });

  it('it sits alongside the other markers (unclear audio, typed)', () => {
    const m = markersFor(seg({ checkNumbers: true, uncertain: true, typed: true }));
    expect(m).toEqual(expect.arrayContaining(['Unclear audio — may be inaccurate', 'Check the numbers — the translation may have changed one', 'Typed']));
  });
});
