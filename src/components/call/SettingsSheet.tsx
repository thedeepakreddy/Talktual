import { useEffect, useState } from 'react';
import type { CommunicationSession, SessionSnapshot } from '../../engine/CommunicationSession';
import type { Language } from '../../types';
import { Button, Row, Section, Segmented, Sheet, Switch } from '../ui';
import { cn } from '../../utils';

type Page = 'main' | 'memory';

interface SettingsSheetProps {
  open: boolean;
  onClose: () => void;
  session: CommunicationSession | null;
  snapshot: SessionSnapshot | null;
  roomCode: string;
  language: Language;
  onChangeLanguage: () => void;
  onShowDisclosure: () => void;
}

const KIND_LABEL: Record<string, string> = { person: 'Person', place: 'Place', name: 'Name', date: 'Date', time: 'Time', number: 'Number', term: 'Pinned' };

export function SettingsSheet({ open, onClose, session, snapshot: s, roomCode, language, onChangeLanguage, onShowDisclosure }: SettingsSheetProps) {
  const [page, setPage] = useState<Page>('main');
  useEffect(() => {
    if (open) setPage('main');
  }, [open]);
  // A sub-page starts at its top, not at the parent's scroll offset.
  useEffect(() => {
    document.querySelector('[role="dialog"] .scroll-area')?.scrollTo?.(0, 0);
  }, [page]);

  const intel = s?.intelligence;
  const prefs = intel?.prefs;
  const ctx = intel?.context;
  const connected = s?.phase === 'connected';
  const title = page === 'memory' ? 'What assistance remembers' : 'Call settings';

  return (
    <Sheet open={open} onClose={onClose} title={title} closeLabel="Close settings" onBack={page === 'main' ? undefined : () => setPage('main')}>
      {page === 'main' && (
        <>
          <Section title="Talking">
            {s?.features.continuous && (
              <div className="py-3">
                <Segmented
                  label="Listening"
                  value={s.mode}
                  onChange={(m) => session?.setListeningMode(m)}
                  options={[
                    { value: 'push-to-talk', label: 'Hold to talk' },
                    { value: 'continuous', label: 'Hands-free', disabled: !connected || s.activity === 'stopped' },
                  ]}
                />
                <p className="mt-2 text-label text-fg-muted">
                  {s.mode === 'continuous' ? 'Listening continuously; it pauses while they speak.' : 'The microphone is used only while you hold the button.'}
                </p>
              </div>
            )}
            <Row label="Your language" value={`${language.flag} ${language.native}`} onClick={onChangeLanguage} ariaLabel={`Your language: ${language.native}. Change`} />
          </Section>

          {intel?.available && prefs && (
            <Section title="Assistance">
              <Switch label="Assistance" description="Keeps names consistent and adds notes. Runs on this device; remembers this call only." checked={prefs.enabled} onChange={(v) => session?.setIntelligenceEnabled(v)} />
              {prefs.enabled && <Row label="What it remembers" value={ctx ? String(ctx.entities.length) : undefined} onClick={() => setPage('memory')} />}
            </Section>
          )}

          {s?.voice.available && (
            <Section title="Voice">
              <Switch
                label="Voice match"
                description="Their replies use a voice closer to yours. Off unless you allow it."
                checked={s.voice.sharing}
                disabled={!connected}
                onChange={() => session?.toggleVoiceMirror()}
              />
              {s.voice.peerActive && <p className="pb-3 text-label text-fg-muted">Their voice style matched</p>}
            </Section>
          )}

          <Section title="This call">
            <div className="flex min-h-12 items-center justify-between py-2.5">
              <span className="text-body-lg font-[520]">Call code</span>
              <span className="font-mono tracking-[0.12em] text-fg-muted">{roomCode}</span>
            </div>
            <div className="flex min-h-12 items-center justify-between py-2.5">
              <span className="text-body-lg font-[520]">Connection</span>
              <span className="text-fg-muted">{s?.transport === 'p2p' ? 'Direct' : s?.transport === 'relay' ? 'Relayed' : '—'}</span>
            </div>
            <Row label="How your voice is processed" onClick={onShowDisclosure} />
          </Section>
        </>
      )}

      {page === 'memory' && ctx && (
        <div className="pt-1">
          <p className="text-label text-fg-muted">Names, places and topics from this call only. Cleared when the call ends.</p>
          {ctx.entities.length ? (
            <ul className="mt-3 [&>*+*]:border-t [&>*+*]:border-[var(--glass-stroke)]" aria-label="Remembered items">
              {ctx.entities.map((e) => (
                <li key={e.id} className="flex min-h-12 items-center justify-between gap-3 py-2">
                  <span className="min-w-0">
                    <span className={cn('text-body', e.superseded && 'line-through opacity-60')}>{e.text}</span>
                    <span className="ml-2 text-label text-fg-subtle">
                      {KIND_LABEL[e.kind] ?? e.kind}
                      {e.source === 'inferred' ? ' · guessed' : ''}
                      {e.superseded ? ' · corrected' : ''}
                    </span>
                  </span>
                  <Button variant="ghost" size="sm" aria-label={`Forget ${e.text}`} onClick={() => session?.removeContextItem(e.id)}>
                    Forget
                  </Button>
                </li>
              ))}
            </ul>
          ) : (
            <p className="mt-6 text-body text-fg-muted">Nothing yet.</p>
          )}
          <Button variant="secondary" size="sm" className="mt-6" disabled={!ctx.entities.length && !ctx.turns} onClick={() => session?.resetIntelligenceContext()}>
            Reset context
          </Button>
        </div>
      )}
    </Sheet>
  );
}
