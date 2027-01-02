import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, within } from '@testing-library/react';
import { CreditsSheet, parseCredits } from './CreditsSheet';

const anna = { kind: 'voice', name: 'hu_HU-anna-medium (hu)', licence: 'CC0-1.0 AND CC-BY-4.0', credit: 'Piper voice hu_HU-anna-medium' };
const enHu = { kind: 'translation', name: 'en → hu', licence: 'Apache-2.0', credit: 'OPUS-MT en-hu, Helsinki-NLP' };
const espeak = { kind: 'program', name: 'eSpeak NG', licence: 'GPL-3.0-or-later', credit: 'eSpeak NG contributors' };

function answer(body: unknown, status = 200) {
  return vi.fn(async (_url: string, _init?: RequestInit) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } }));
}

afterEach(() => vi.unstubAllGlobals());

describe('parseCredits', () => {
  it('accepts the server answer', () => {
    expect(parseCredits({ items: [anna, enHu] })).toEqual({ items: [anna, enHu], incomplete: false });
    expect(parseCredits({ items: [], incomplete: true })).toEqual({ items: [], incomplete: true });
  });

  it('refuses the whole answer when anything is malformed (never a silently shorter list)', () => {
    const bad: unknown[] = [
      null,
      'text',
      {},
      { items: 'x' },
      { items: [anna], incomplete: 'yes' },
      { items: [null] },
      { items: [{ ...anna, kind: 'other' }] },
      { items: [{ ...anna, licence: '' }] },
      { items: [{ ...anna, licence: '   ' }] },
      { items: [{ ...anna, credit: 7 }] },
      { items: [{ ...anna, name: 'x'.repeat(401) }] },
      { items: [anna, { ...enHu, credit: undefined }] },
      { items: Array.from({ length: 601 }, () => anna) },
    ];
    for (const b of bad) expect(parseCredits(b), JSON.stringify(b)?.slice(0, 80)).toBeNull();
  });
});

describe('CreditsSheet', () => {
  it('lists each model and voice under its heading with licence and author', async () => {
    const f = answer({ items: [anna, enHu, espeak] });
    vi.stubGlobal('fetch', f);
    render(<CreditsSheet open onClose={() => {}} />);
    const voices = await screen.findByRole('region', { name: 'Voices' });
    expect(within(voices).getByText('hu_HU-anna-medium (hu)')).toBeTruthy();
    expect(within(voices).getByText('Licence: CC0-1.0 AND CC-BY-4.0')).toBeTruthy();
    expect(within(screen.getByRole('region', { name: 'Translation' })).getByText('OPUS-MT en-hu, Helsinki-NLP')).toBeTruthy();
    expect(within(screen.getByRole('region', { name: 'Programs' })).getByText('Licence: GPL-3.0-or-later')).toBeTruthy();
    expect(screen.queryByRole('region', { name: 'Libraries' })).toBeNull();
    expect(screen.queryByTestId('credits-incomplete')).toBeNull();
    expect(String(f.mock.calls[0][0])).toMatch(/\/api\/credits$/);
  });

  it('says when the server could not read all credits', async () => {
    vi.stubGlobal('fetch', answer({ items: [], incomplete: true }));
    render(<CreditsSheet open onClose={() => {}} />);
    expect(await screen.findByTestId('credits-incomplete')).toBeTruthy();
    expect(screen.queryByText(/runs no models of its own/)).toBeNull();
  });

  it('says so when the server runs no models', async () => {
    vi.stubGlobal('fetch', answer({ items: [] }));
    render(<CreditsSheet open onClose={() => {}} />);
    expect(await screen.findByText(/runs no models of its own/)).toBeTruthy();
  });

  it('a failed or malformed answer shows an error with retry, then the list', async () => {
    for (const first of [answer({ error: 'x' }, 500), answer({ items: [{ ...anna, licence: '' }] }), vi.fn(async () => Promise.reject(new TypeError('offline')))]) {
      const f = vi.fn().mockImplementationOnce(first).mockImplementation(answer({ items: [anna] }));
      vi.stubGlobal('fetch', f);
      const { unmount } = render(<CreditsSheet open onClose={() => {}} />);
      expect(await screen.findByText('The credits could not be loaded.')).toBeTruthy();
      expect(screen.queryByText('hu_HU-anna-medium (hu)')).toBeNull();
      fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
      expect(await screen.findByText('hu_HU-anna-medium (hu)')).toBeTruthy();
      expect(f).toHaveBeenCalledTimes(2);
      unmount();
    }
  });

  it('does not fetch while closed, and fetches again on each open', async () => {
    const f = answer({ items: [anna] });
    vi.stubGlobal('fetch', f);
    const { rerender } = render(<CreditsSheet open={false} onClose={() => {}} />);
    expect(f).not.toHaveBeenCalled();
    rerender(<CreditsSheet open onClose={() => {}} />);
    await screen.findByText('hu_HU-anna-medium (hu)');
    rerender(<CreditsSheet open={false} onClose={() => {}} />);
    rerender(<CreditsSheet open onClose={() => {}} />);
    await waitFor(() => expect(f).toHaveBeenCalledTimes(2));
  });

  it('an answer that arrives after closing is ignored', async () => {
    let release: (r: Response) => void = () => {};
    const f = vi.fn((_url: string, init?: RequestInit) => new Promise<Response>((resolve, reject) => {
      release = resolve;
      init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
    }));
    vi.stubGlobal('fetch', f);
    const { rerender } = render(<CreditsSheet open onClose={() => {}} />);
    rerender(<CreditsSheet open={false} onClose={() => {}} />);
    expect((f.mock.calls[0][1] as RequestInit).signal?.aborted).toBe(true);
    release(new Response(JSON.stringify({ items: [anna] })));
    await Promise.resolve();
    expect(screen.queryByText('hu_HU-anna-medium (hu)')).toBeNull();
  });
});
