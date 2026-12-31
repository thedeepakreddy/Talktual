// Engine Lab panel for Phase 14: CE's versioned public API, used through the
// TypeScript client, on a second connection to the same bridge. State and
// calls: ../../engineLab/useCeApi.ts.

import { useState, type ReactNode } from 'react';
import { Button, Section, Switch } from '../../components/ui';
import { finalText, useCeApi } from '../../engineLab/useCeApi';
import type { SocketLike, StreamItem } from '../../sdk';

function Stat({ label, value, hint }: { label: string; value: ReactNode; hint?: string }) {
  return (
    <div className="min-w-0 py-1.5" title={hint}>
      <dt className="text-label text-fg-subtle">{label}</dt>
      <dd className="truncate text-body font-[560] tabular-nums text-fg">{value ?? '—'}</dd>
    </div>
  );
}

function Grid({ children }: { children: ReactNode }) {
  return <dl className="grid grid-cols-2 gap-x-4 py-3 sm:grid-cols-3">{children}</dl>;
}

const words = (v: unknown) => String(v ?? '').replace(/_/g, ' ');
const short = (id: string) => (id.length > 16 ? `${id.slice(0, 12)}…` : id);
const STATUS = { idle: 'Not connected', connecting: 'Connecting…', connected: 'Connected', closed: 'Disconnected' } as const;

function describe(i: StreamItem): string {
  if (i.item === 'end') return `end · ${words(i.reason)}`;
  if (i.item === 'gap') return `gap · ${i.missed} engine event(s) lost`;
  const text = finalText(i);
  const what = `${words(i.event.topic)} · ${words(i.event.kind)}`;
  if (i.event.redacted) return `${what} · ${i.event.privacy}, withheld`;
  return text != null ? `${what} · final: “${text}”` : what;
}

export function Phase14Api({ url, openSocket }: { url: string; openSocket?: (url: string) => SocketLike }) {
  const api = useCeApi(url, openSocket);
  const s = api.state;
  const [content, setContent] = useState(true);
  const on = s.status === 'connected';
  const totals = s.usage?.totals;
  const f = s.followed;
  return (
    <Section title="Phase 14 · Public API & SDK">
      <p className="py-3 text-label text-fg-muted">
        A second connection to the same bridge, through CE’s versioned API (<code>/api/v1</code>) and the TypeScript client in <code>src/sdk</code>, as another application would use it. On this computer the bridge treats you as the local principal of project “local”. API keys are off: no hashing library is approved. No quota is set and nothing is priced.
      </p>
      <div className="flex flex-wrap gap-2 pb-3">
        {on ? (
          <Button size="md" onClick={api.disconnect}>
            Disconnect the API
          </Button>
        ) : (
          <Button size="md" variant="primary" disabled={s.status === 'connecting'} onClick={() => void api.connect()}>
            Connect to the API
          </Button>
        )}
        <Button size="md" variant="ghost" disabled={!on} onClick={() => void api.refresh()}>
          Refresh
        </Button>
      </div>
      <Grid>
        <Stat label="API" value={STATUS[s.status]} />
        <Stat label="Version" value={s.info ? `v${s.info.api_version} (${s.info.revision})` : null} />
        <Stat label="Operations" value={s.info?.catalog?.length} />
        <Stat label="Local principal" value={s.info ? (s.info.auth?.local ? 'yes' : 'no') : null} />
        <Stat label="API keys" value={s.info ? (s.info.auth?.api_keys ? 'available' : 'unavailable') : null} hint="Needs an approved hashing library (A-5)" />
        <Stat label="Quotas" value={s.info ? (s.info.quotas_configured ? 'configured' : 'none configured') : null} />
        <Stat label="Engine" value={s.health ? `${words(s.health.state)} · ${s.health.ready ? 'ready' : 'not ready'}` : null} />
        <Stat label="Open sessions (project)" value={s.health?.project?.open_sessions} />
        <Stat label="Requests / sessions / items" value={totals ? `${totals.requests} / ${totals.sessions_created} / ${totals.stream_items_delivered}` : null} hint="Usage as metered; not a bill" />
        <Stat label="Usage reconciles" value={s.reconcile ? (s.reconcile.matches ? 'yes' : 'no') : null} />
      </Grid>
      {s.error && (
        <p className="pb-3 text-label text-fg-muted" role="alert">
          {words(s.error.category)} · {s.error.code}: {s.error.message}
          {s.error.correlationId ? ` (${s.error.correlationId})` : ''}
        </p>
      )}

      <h3 className="pt-2 text-label font-[560] text-fg">Sessions in project “local”</h3>
      {s.sessions.length === 0 ? (
        <p className="py-2 text-body text-fg-subtle">{on ? 'None yet. Start listening above, or create one here.' : 'Connect to see them.'}</p>
      ) : (
        <ul className="py-2">
          {s.sessions.map((x) => (
            <li key={x.session} className="flex flex-wrap items-center gap-2 py-1 text-body text-fg">
              <span className="tabular-nums">{short(x.session)}</span>
              <span className="text-label text-fg-muted">
                {x.origin === 'host' ? 'Lab recognition, read-only' : 'API session'} · {x.state}
              </span>
              <Button size="md" variant="ghost" disabled={!on || x.state === 'closed' || x.state === 'failed'} onClick={() => void api.follow(x.session, content)}>
                Follow {short(x.session)}
              </Button>
            </li>
          ))}
        </ul>
      )}
      <Switch label="Include transcripts" description="Content-class events (transcript text) are withheld from a stream unless asked for." checked={content} disabled={!on} onChange={setContent} />
      <div className="flex flex-wrap gap-2 py-3">
        <Button size="md" disabled={!on} onClick={() => void api.createSession()}>
          Create a session
        </Button>
        <Button size="md" disabled={!on || !s.created} onClick={() => void api.createSession(true)}>
          Send again with the same key
        </Button>
        <Button size="md" disabled={!on || !s.created || s.created.state === 'closed'} onClick={() => void api.closeSession()}>
          Close it
        </Button>
      </div>
      {s.created && (
        <p className="pb-3 text-label text-fg-muted" role="status">
          Session {short(s.created.session)} · {s.created.state} · key {short(s.created.key)} · {s.created.replayed ? 'replayed: the server returned the stored result, nothing ran twice' : 'ran once'}
        </p>
      )}

      {f && (
        <>
          <h3 className="pt-2 text-label font-[560] text-fg">Stream of {short(f.session)}</h3>
          <Grid>
            <Stat label="Stream" value={f.stream ? short(f.stream) : 'opening…'} />
            <Stat label="Items" value={f.received} />
            <Stat label="State" value={f.ended ? `ended · ${words(f.endReason)}` : 'open'} />
          </Grid>
          {f.finals.length > 0 && <p className="pb-2 text-body text-fg">Heard: {f.finals.map((t) => `“${t}”`).join(' ')}</p>}
          <ol className="max-h-56 overflow-auto pb-3 text-label text-fg-muted" aria-label="Stream items">
            {f.items.map((i) => (
              <li key={i.seq} className="tabular-nums">
                #{i.seq} {describe(i)}
                {i.skipped ? ` (after skipping ${i.skipped.from}–${i.skipped.to})` : ''}
              </li>
            ))}
          </ol>
          <Button size="md" variant="ghost" disabled={!on || f.ended || !f.stream} onClick={() => void api.stopFollowing()}>
            Stop the stream
          </Button>
        </>
      )}

      {s.audit.length > 0 && (
        <>
          <h3 className="pt-4 text-label font-[560] text-fg">Recent requests</h3>
          <ol className="pb-3 text-label text-fg-muted">
            {s.audit.map((r, n) => (
              <li key={n} className="tabular-nums">
                {r.op ?? 'unparsed'} · {r.outcome}
                {r.replayed ? ' · replayed' : ''}
              </li>
            ))}
          </ol>
        </>
      )}
    </Section>
  );
}
