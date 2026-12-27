// Engine Lab, for a page that the engine serves itself: connect without being
// asked, one button, the words. Made for a phone; the full lab is one tap away.

import { useEffect, useRef, useState } from 'react';
import { Page } from '../../components/shell/AppShell';
import { Banner, Button, Section } from '../../components/ui';
import type { EngineLab } from '../../engineLab/useEngineLab';

/** A sleeping server takes about a minute to wake: try this often, this many times. */
const RETRY_MS = 5000;
const TRIES = 24;

export function QuickTest({ lab, notice, onShowAll }: { lab: EngineLab; notice: string; onShowAll: () => void }) {
  const s = lab.state;
  const { connect } = lab;
  const [tries, setTries] = useState(0);
  const [stopping, setStopping] = useState(false);
  /** Lines there were when the last test started; null before the first. */
  const [linesBefore, setLinesBefore] = useState<number | null>(null);
  const connected = s.connection === 'connected';
  const gaveUp = !connected && tries >= TRIES;

  // Connect at once, and again while the server wakes up. No audio is sent before Start.
  const first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      if (s.connection === 'idle') connect();
      return;
    }
    if (s.connection === 'connected') setTries(0);
    if (s.connection === 'connected' || s.connection === 'connecting' || gaveUp) return;
    const again = setTimeout(() => {
      setTries((n) => n + 1);
      connect();
    }, RETRY_MS);
    return () => clearTimeout(again);
  }, [s.connection, gaveUp, connect]);

  useEffect(() => {
    if (!s.running) setStopping(false);
  }, [s.running]);

  const now = `${s.committed} ${s.provisional}`.trim();
  const lines = s.finals.filter((f) => f.status === 'final' && f.text.trim());
  const heardNothing = linesBefore != null && !now && lines.length <= linesBefore;

  const start = () => {
    setLinesBefore(lines.length);
    void lab.start({ mode: 'push-to-talk', analysis: false, lang: 'en-US' });
  };
  const stop = () => {
    setStopping(true);
    lab.stop();
  };

  const status = gaveUp
    ? 'The engine does not answer.'
    : !connected
      ? 'Waking the engine. This can take a minute…'
      : stopping
        ? 'Working… this server is slow, please wait.'
        : s.running
          ? s.ready
            ? 'Listening… tap Stop when you have finished.'
            : 'Starting… allow the microphone if the phone asks.'
          : heardNothing && !s.error
            ? 'No words recognized. Tap Start and speak a little louder.'
            : 'Tap Start, wait for “Listening”, then say one short sentence in English.';
  return (
    <Page wide eyebrow="Communication Engine" title="Engine test" description="Speak, and see what the engine hears.">
      <Section title="Try it">
        <p className="py-3 text-body-lg text-fg" role="status">
          {status}
        </p>
        <div className="flex flex-col pb-4">
          {gaveUp ? (
            <Button
              variant="primary"
              onClick={() => {
                setTries(0);
                connect();
              }}
            >
              Try again
            </Button>
          ) : s.running ? (
            <Button variant="primary" disabled={stopping} onClick={stop}>
              Stop
            </Button>
          ) : (
            <Button variant="primary" disabled={!connected} onClick={start}>
              Start
            </Button>
          )}
        </div>
        <div className="py-3">
          <p className="t-eyebrow pb-1.5 text-fg-subtle">What the engine heard</p>
          <ul className="min-h-[5rem] space-y-1 rounded-[18px] bg-[var(--glass-top)] px-4 py-3 text-body-lg text-fg" aria-live="polite" aria-label="Words">
            {now && <li className="text-fg-muted">{now}</li>}
            {lines.slice(0, 8).map((f, i) => (
              <li key={lines.length - i}>{f.text}</li>
            ))}
          </ul>
        </div>
      </Section>
      {connected && s.error && (
        <div className="pt-5">
          <Banner tone="error">{s.error.startsWith('microphone') ? 'The microphone did not start. Allow the microphone for this page, then tap Start again.' : s.error}</Banner>
        </div>
      )}
      <div className="pt-5">
        <Banner>{notice}</Banner>
      </div>
      <div className="flex flex-col py-5">
        <Button variant="ghost" onClick={onShowAll}>
          Show everything
        </Button>
      </div>
    </Page>
  );
}
