import { useCallback, useEffect, useRef, useState } from 'react';
import { Sheet } from './ui/Sheet';
import { Button } from './ui';
import { API_BASE } from '../lib/config';

/** One model, voice or library the server runs, with its licence and author. */
export interface Credit {
  kind: 'recognition' | 'translation' | 'voice' | 'library' | 'program';
  name: string;
  licence: string;
  credit: string;
}

export interface Credits {
  items: Credit[];
  /** The server could not read all of its models' credits. */
  incomplete: boolean;
}

const KINDS: readonly Credit['kind'][] = ['recognition', 'translation', 'voice', 'library', 'program'];
const HEADINGS: Record<Credit['kind'], string> = {
  recognition: 'Speech recognition',
  translation: 'Translation',
  voice: 'Voices',
  library: 'Libraries',
  program: 'Programs',
};
const MAX_ITEMS = 600;
const text = (v: unknown): v is string => typeof v === 'string' && v.trim().length > 0 && v.length <= 400;

/**
 * Reads `/api/credits`. Anything malformed makes the whole answer unusable
 * (null): a shortened list must not pass for the complete one.
 */
export function parseCredits(body: unknown): Credits | null {
  if (!body || typeof body !== 'object') return null;
  const { items, incomplete } = body as { items?: unknown; incomplete?: unknown };
  if (!Array.isArray(items) || items.length > MAX_ITEMS) return null;
  if (incomplete !== undefined && typeof incomplete !== 'boolean') return null;
  const out: Credit[] = [];
  for (const i of items) {
    if (!i || typeof i !== 'object') return null;
    const { kind, name, licence, credit } = i as Record<string, unknown>;
    if (!KINDS.includes(kind as Credit['kind']) || !text(name) || !text(licence) || !text(credit)) return null;
    out.push({ kind: kind as Credit['kind'], name, licence, credit });
  }
  return { items: out, incomplete: incomplete === true };
}

export async function fetchCredits(signal?: AbortSignal): Promise<Credits> {
  const res = await fetch(`${API_BASE}/api/credits`, { signal });
  if (!res.ok) throw new Error(`credits: HTTP ${res.status}`);
  const parsed = parseCredits(await res.json());
  if (!parsed) throw new Error('credits: unexpected answer');
  return parsed;
}

type State = { status: 'loading' } | { status: 'failed' } | { status: 'ready'; credits: Credits };

/** The models, voices and libraries behind translation and voice, with licences and authors. */
export function CreditsSheet({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [state, setState] = useState<State>({ status: 'loading' });
  const request = useRef<AbortController | null>(null);

  const load = useCallback(() => {
    request.current?.abort();
    const ac = new AbortController();
    request.current = ac;
    setState({ status: 'loading' });
    fetchCredits(ac.signal).then(
      (credits) => !ac.signal.aborted && setState({ status: 'ready', credits }),
      () => !ac.signal.aborted && setState({ status: 'failed' }),
    );
  }, []);

  useEffect(() => {
    if (!open) return;
    load();
    return () => request.current?.abort();
  }, [open, load]);

  return (
    <Sheet open={open} onClose={onClose} title="Credits and licences" tall>
      {state.status === 'loading' && <p className="py-3 text-body text-fg-muted">Loading…</p>}
      {state.status === 'failed' && (
        <div className="space-y-3 py-3" role="alert">
          <p className="text-body text-fg-muted">The credits could not be loaded.</p>
          <Button variant="secondary" size="sm" onClick={load}>
            Try again
          </Button>
        </div>
      )}
      {state.status === 'ready' && <CreditList credits={state.credits} />}
      <p className="pt-4 text-label text-fg-subtle">
        Device voices belong to your browser or phone. Text sent to a translation or voice service follows that service’s terms.
      </p>
    </Sheet>
  );
}

function CreditList({ credits }: { credits: Credits }) {
  const { items, incomplete } = credits;
  return (
    <div className="space-y-5 py-2">
      {incomplete && (
        <p className="text-body text-fg-muted" role="status" data-testid="credits-incomplete">
          Some credits could not be read on the server, so this list is incomplete.
        </p>
      )}
      {items.length === 0 && !incomplete && (
        <p className="text-body text-fg-muted">This server runs no models of its own. Translation and voice come from the services it connects to.</p>
      )}
      {KINDS.map((kind) => {
        const group = items.filter((i) => i.kind === kind);
        if (group.length === 0) return null;
        return (
          <section key={kind} aria-label={HEADINGS[kind]}>
            <h3 className="pb-1 text-label font-[560] uppercase tracking-wide text-fg-subtle">{HEADINGS[kind]}</h3>
            <ul className="glass-clear rounded-[20px] px-3 [&>*+*]:border-t [&>*+*]:border-[var(--glass-stroke)]">
              {group.map((c, n) => (
                <li key={`${c.name}-${n}`} className="py-2">
                  <p className="text-body font-[520] text-fg">{c.name}</p>
                  <p className="text-label text-fg-muted">{c.credit}</p>
                  <p className="text-label text-fg-subtle">Licence: {c.licence}</p>
                </li>
              ))}
            </ul>
          </section>
        );
      })}
    </div>
  );
}
