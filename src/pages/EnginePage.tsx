// Engine Lab: test the Communication Engine phases (1–13) from the browser.
// Talks to the local Talktual ↔ CE bridge; the microphone is used only between
// Start/hold and Stop/release, after the user has read what happens to it.

import { useMemo, useState, type ReactNode } from 'react';
import { Page } from '../components/shell/AppShell';
import { Banner, Button, Section, Segmented, Switch } from '../components/ui';
import { CE_BRIDGE_URL, ENGINE_SERVES_PAGE } from '../lib/config';
import { LAB_CAMERA, useEngineLab, type LabDeps, type LabMode, type MemoryControls, type MemoryOptions, type ModalityControls, type ModalityPolicyInput, type RevisionPolicy, type RoutePolicyInput, type SpeakerChoice } from '../engineLab/useEngineLab';
import type { ConversationSlice, LabState, MemorySlice } from '../engineLab/labState';
import { bridgeAddress, remoteHost } from '../engineLab/bridgeAddress';
import type { PhaseOptions } from '../engineLab/phases6to9';
import { ConversationCorrections, Phases6to9, PhaseSwitches } from './engineLab/Phases6to9';
import { QuickTest } from './engineLab/QuickTest';

/* eslint-disable @typescript-eslint/no-explicit-any */
type Json = any;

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

function Chip({ on, children }: { on?: boolean; children: ReactNode }) {
  return (
    <span className={`inline-flex items-center rounded-full px-2.5 py-0.5 text-label ${on ? 'bg-[color-mix(in_oklab,var(--accent)_22%,transparent)] text-fg' : 'bg-[var(--glass-top)] text-fg-muted'}`}>{children}</span>
  );
}

const fmtMs = (v: number) => (v < 10 ? v.toFixed(2) : String(Math.round(v)));
const ms = (p: Json) => (p && p.count ? `${fmtMs(p.p50)} / ${fmtMs(p.p95)} ms` : '—');
const yes = (b: boolean | undefined) => (b ? 'yes' : 'no');
const db = (v: number | null | undefined) => (typeof v === 'number' ? `${v.toFixed(1)} dB` : '—');

function lang(obs: Json): string {
  const d = obs?.decision;
  if (!d) return '—';
  return d.decision === 'identified' ? `${d.language} (${obs.source?.source ?? ''}, evidence ${obs.evidence})` : `abstained: ${d.reason}`;
}

function Phase1({ s }: { s: LabState }) {
  const h = s.health;
  const m = s.metrics ?? {};
  return (
    <Section title="Phase 1 · Runtime, sessions, health">
      <Grid>
        <Stat label="Runtime" value={h?.state} />
        <Stat label="Overall health" value={h?.overall ? String(h.overall.status ?? '') + (h.overall.reason ? ` (${h.overall.reason})` : '') : null} />
        <Stat label="Open sessions" value={h?.open_sessions} />
        <Stat label="This session" value={s.sessionState} />
        <Stat label="Events dispatched" value={m.events_dispatched} />
        <Stat label="Commands accepted / rejected" value={m.commands_accepted != null ? `${m.commands_accepted} / ${m.commands_rejected}` : null} />
        <Stat label="Audio streams opened" value={m.audio_streams_opened} />
        <Stat label="Analyses started / failed" value={m.analyses_started != null ? `${m.analyses_started} / ${m.analysis_failures}` : null} />
        <Stat label="Recognitions started / failed" value={m.recognitions_started != null ? `${m.recognitions_started} / ${m.recognition_failures}` : null} />
      </Grid>
    </Section>
  );
}

function Phase2({ s }: { s: LabState }) {
  const c = s.audio?.counters ?? {};
  const f = s.format ?? s.audio?.info?.format;
  return (
    <Section title="Phase 2 · Audio capture">
      <Grid>
        <Stat label="Stream state" value={s.streamState ?? s.audio?.state} />
        <Stat label="Device format" value={f?.device ? `${f.device.sample_rate} Hz · ${f.device.channels} ch · ${f.device.sample_format}` : null} />
        <Stat label="Delivered" value={f?.delivered ? `${f.delivered.sample_rate} Hz · ${f.delivered.sample_format}` : null} />
        <Stat label="Frames / blocks" value={c.frames != null ? `${c.frames} / ${c.blocks}` : null} />
        <Stat label="Ring overflow frames" value={c.ring_overflow_frames} hint="Audio lost because the capture ring was full" />
        <Stat label="Discontinuities" value={c.discontinuities} />
        <Stat label="Max ring fill" value={c.max_ring_fill_permille != null ? `${(c.max_ring_fill_permille / 10).toFixed(1)} %` : null} />
        <Stat label="Queue-dropped blocks" value={c.queue_dropped_blocks} />
        <Stat label="Device" value={s.audio?.info ? 'Talktual browser mic (network)' : null} />
      </Grid>
    </Section>
  );
}

function Phase3({ s }: { s: LabState }) {
  const a = s.analysis;
  const q = a?.quality;
  return (
    <Section title="Phase 3 · Audio intelligence">
      <div className="flex items-center gap-3 pt-3">
        <span
          aria-hidden="true"
          className={`h-3.5 w-3.5 rounded-full ${s.activity ? 'bg-[var(--accent)] shadow-[0_0_12px_var(--accent)]' : 'bg-[var(--glass-stroke)]'}`}
        />
        <span className="text-body font-[560]" role="status" aria-live="polite">
          {a ? (s.activity ? 'Voice activity' : 'No activity') : 'Analysis not running'}
        </span>
      </div>
      <Grid>
        <Stat label="Detector" value={a?.algorithm?.vad} />
        <Stat label="Mode" value={s.degraded ?? a?.mode} />
        <Stat label="Hops analysed" value={a?.counters?.hops} />
        <Stat label="Level" value={q ? `${q.level_dbfs.toFixed(1)} dBFS` : null} />
        <Stat label="SNR (estimate)" value={db(q?.snr_db)} />
        <Stat label="Noise floor" value={q?.noise_floor_dbfs != null ? `${q.noise_floor_dbfs.toFixed(1)} dBFS` : null} />
        <Stat label="Usability" value={q ? `${q.usability}${q.reasons?.length ? ` (${q.reasons.join(', ')})` : ''}` : null} />
        <Stat label="Segments closed" value={a?.counters?.segments} />
        <Stat label="Clipping" value={q ? `${(q.clipping_ratio * 100).toFixed(2)} %` : null} />
      </Grid>
      <div className="flex flex-wrap gap-1.5 pb-3">
        {(a?.capabilities?.conditions ?? []).map((c: string) => (
          <Chip key={c} on={s.conditions.includes(c)}>
            {c.replace(/_/g, ' ')}
          </Chip>
        ))}
      </div>
      {s.segments.length > 0 && (
        <ul className="py-2 text-label text-fg-muted" aria-label="Recent segments">
          {s.segments.slice(0, 6).map((g, i) => (
            <li key={s.segments.length - i}>
              Segment {g.segment}: {g.durationMs} ms, closed by {g.reason.replace(/_/g, ' ')}
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

function Phase4({ s }: { s: LabState }) {
  const r = s.recognition;
  const c = r?.counters ?? {};
  const caps = r?.capabilities?.recognizer ?? s.info?.recognizers?.[0];
  return (
    <Section title="Phase 4 · Speech recognition & language">
      <div className="py-3">
        <p className="t-eyebrow pb-1.5 text-fg-subtle">Live transcript (model output)</p>
        <p className="min-h-[3.5rem] rounded-[18px] bg-[var(--glass-top)] px-4 py-3 text-body-lg" aria-live="polite">
          <span className="font-[600] text-fg">{s.committed}</span> <span className="text-fg-muted">{s.provisional}</span>
          {!s.committed && !s.provisional && <span className="text-fg-subtle">{s.running ? 'Listening…' : 'Start a test to see partial and committed text.'}</span>}
        </p>
      </div>
      {s.finals.length > 0 && (
        <ol className="space-y-2 py-3" aria-label="Final utterances">
          {s.finals.slice(0, 8).map((f, i) => (
            <li key={s.finals.length - i} className="text-body">
              <span className={f.status === 'final' ? 'text-fg' : 'text-fg-subtle line-through'}>{f.text || '(empty)'}</span>
              <span className="block text-label text-fg-muted">
                #{f.utterance} · {f.status} ({f.reason.replace(/_/g, ' ')}) · {f.revisions} revisions · {f.durationMs} ms audio · language {f.language ?? '—'}
                {f.amended ? ' · amended committed text' : ''}
              </span>
            </li>
          ))}
        </ol>
      )}
      <Grid>
        <Stat label="Recognizer" value={s.ready?.adapter ?? caps?.adapter} />
        <Stat label="Model" value={s.ready?.model ?? caps?.model?.id ?? null} />
        <Stat label="Delimitation" value={r?.hints ?? s.ready?.segmentation} />
        <Stat label="Utterances / finals" value={c.utterances != null ? `${c.utterances} / ${c.finals}` : null} />
        <Stat label="Revisions" value={c.revisions ?? s.revisions} />
        <Stat label="First partial p50 / p95" value={ms(c.first_partial_ms)} hint="Audio time from utterance start" />
        <Stat label="Final delay p50 / p95" value={ms(c.final_delay_ms)} hint="Audio time after the end of speech" />
        <Stat label="Processing per block" value={ms(c.processing_ms)} />
        <Stat label="Model load" value={c.load_ms != null ? `${c.load_ms} ms` : null} />
        <Stat label="Mode" value={r?.mode} />
        <Stat label="Dropped / discontinuities" value={c.tap_dropped_blocks != null ? `${c.tap_dropped_blocks} / ${c.discontinuities}` : null} />
        <Stat label="Stream language" value={lang(s.streamLanguage ?? r?.stream_language)} />
      </Grid>
      {caps && (
        <div className="flex flex-wrap gap-1.5 pb-3" aria-label="Recognizer capabilities">
          <Chip on={caps.streaming}>streaming</Chip>
          <Chip on={caps.partial_results}>partials</Chip>
          <Chip on={caps.endpointing}>endpointing</Chip>
          <Chip on={caps.punctuation}>punctuation: {yes(caps.punctuation)}</Chip>
          <Chip on={caps.casing}>casing: {yes(caps.casing)}</Chip>
          <Chip on={caps.word_timestamps}>word timings: {yes(caps.word_timestamps)}</Chip>
          <Chip on={Boolean(caps.score_semantics)}>scores: {caps.score_semantics ?? 'none'}</Chip>
          <Chip>code-switching: {yes(r?.capabilities?.code_switching)}</Chip>
        </div>
      )}
    </Section>
  );
}

function Phase5({ s, onConfirm, onResetContext }: { s: LabState; onConfirm: (id: string) => void; onResetContext: () => void }) {
  const st = s.semantic;
  const c = st?.counters ?? {};
  const current = s.observations.filter((o) => o.status !== 'retracted');
  const retracted = s.observations.filter((o) => o.status === 'retracted');
  return (
    <Section title="Phase 5 · Semantic & contextual interpretation">
      <p className="py-3 text-label text-fg-muted">
        Interpretations are hypotheses from deterministic English rules running in the bridge, linked to the transcript revision they came from. They are not facts until you confirm one. Context lives only for this test session.
      </p>
      {s.observations.length === 0 ? (
        <p className="pb-3 text-body text-fg-subtle">{st ? 'No observations yet. Try “set a timer for twenty five minutes” or “the total is forty dollars … can you split it”.' : 'Turn on “Interpret meaning” and start a test.'}</p>
      ) : (
        <ol className="space-y-2 py-3" aria-label="Semantic observations">
          {[...current, ...retracted].slice(0, 20).map((o) => (
            <li key={o.id} className="flex items-start justify-between gap-3 text-body">
              <span className={o.status === 'retracted' ? 'text-fg-subtle line-through' : 'text-fg'}>
                <span className="font-[600]">{o.label}</span>
                {o.mention && <> · “{o.mention}”</>}
                {o.value && <> · {o.value}</>}
                <span className="block text-label text-fg-muted">
                  #{o.utterance} rev {o.revision} · {o.status} · {o.epistemic.replace(/_/g, ' ')} · certainty {o.certainty} · v{o.version} ({o.change})
                </span>
              </span>
              {o.kind === 'entity' && o.status !== 'retracted' && o.epistemic !== 'user_confirmed_fact' && (
                <Button size="sm" variant="ghost" onClick={() => onConfirm(o.id)} aria-label={`Confirm ${o.label}`}>
                  Confirm
                </Button>
              )}
            </li>
          ))}
        </ol>
      )}
      <Grid>
        <Stat label="Adapter" value={st ? `${st.capabilities?.adapter} ${st.capabilities?.version}` : null} />
        <Stat label="Runs" value={st?.capabilities?.locality?.replace(/_/g, ' ')} hint="Where transcript text is processed" />
        <Stat label="Context items" value={st?.context ? `${st.context.items} (${st.context.bytes} B)` : s.contextItems || null} />
        <Stat label="Inputs / processed / coalesced" value={c.inputs != null ? `${c.inputs} / ${c.processed} / ${c.coalesced}` : null} />
        <Stat label="New / updated / retracted" value={c.observations_new != null ? `${c.observations_new} / ${c.updated} / ${c.retracted}` : null} />
        <Stat label="Stale rejected" value={c.stale_rejected} />
        <Stat label="Processing per revision" value={ms(c.processing_ms)} />
        <Stat label="First observation" value={ms(c.first_observation_ms)} hint="Audio time from utterance start" />
        <Stat label="Config" value={st?.config_fingerprint} />
      </Grid>
      <div className="flex flex-wrap gap-2 pb-4">
        <Button size="md" disabled={!s.running || !st} onClick={onResetContext}>
          Clear context
        </Button>
      </div>
    </Section>
  );
}

/** Display name of a speaker hypothesis: the user's label, else its opaque id. */
function speakerName(c: ConversationSlice, id: number | null): string {
  if (id == null) return 'Unknown';
  return c.speakers.find((x) => x.id === id)?.label ?? `spk-${id}`;
}

/** Seconds since the first thing the conversation saw (engine clock). */
function secs(c: ConversationSlice, t: number | null): string {
  if (t == null) return '…';
  return `${((t - (c.origin ?? t)) / 1e9).toFixed(1)} s`;
}

const label = (v: string) => v.replace(/_/g, ' ');
const validLabel = (v: string) => v.trim().length > 0 && [...v.trim()].length <= 64;

function Phase10({ s, name, setName, onAssert }: { s: LabState; name: string; setName: (v: string) => void; onAssert: (c: SpeakerChoice) => void }) {
  const c = s.conversation;
  const st = s.conversationStatus;
  const live = s.running && c != null && c.ended == null;
  const counters = st?.counters ?? c?.counters ?? {};
  const assertions = c ? c.speakers.filter((x) => x.label) : [];
  return (
    <Section title="Phase 10 · Conversation: speakers, turns, overlaps">
      <p className="py-3 text-label text-fg-muted">
        Who spoke when, never what was said. One microphone gives the engine no way to tell voices apart, and it does not analyse voices: until you say who is speaking, segments are unknown. Names are what you type, not identities, and they live only for this test session.
      </p>
      <div className="flex flex-col gap-2 pb-3 sm:flex-row sm:items-end">
        <label className="min-w-0 flex-1">
          <span className="text-label text-fg-subtle">Who is speaking</span>
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            maxLength={64}
            placeholder="A name you choose, e.g. Alice"
            className="mt-1 h-11 w-full rounded-full bg-[var(--glass-top)] px-4 text-body text-fg outline-none focus:ring-2 focus:ring-[var(--accent)]"
            aria-label="Who is speaking"
          />
        </label>
        <Button size="md" disabled={!live || !validLabel(name)} onClick={() => onAssert({ label: name.trim() })}>
          Speaking now
        </Button>
        <Button size="md" variant="ghost" disabled={!live} onClick={() => onAssert({ unknown: true })}>
          Nobody known
        </Button>
        <Button size="md" variant="ghost" disabled={!live} onClick={() => onAssert({ clear: true })}>
          Clear
        </Button>
      </div>
      {assertions.length > 0 && (
        <div className="flex flex-wrap gap-1.5 pb-3" aria-label="Speakers">
          {assertions.map((x) => (
            <Button key={x.id} size="sm" variant="ghost" disabled={!live || x.status !== 'active'} onClick={() => onAssert({ label: x.label! })} aria-label={`Now ${x.label} speaks`}>
              {x.label} · {label(x.status)}
            </Button>
          ))}
        </div>
      )}
      {!c ? (
        <p className="pb-3 text-body text-fg-subtle">Turn on “Assemble the conversation” and start a test. Type a name before you start, then switch names when someone else takes the microphone.</p>
      ) : (
        <>
          {c.turns.length > 0 && (
            <ol className="space-y-1.5 py-2" aria-label="Turns">
              {c.turns.slice(0, 12).map((t) => (
                <li key={t.id} className="text-body">
                  <span className={t.status === 'cancelled' ? 'text-fg-subtle line-through' : 'font-[600] text-fg'}>{speakerName(c, t.speaker)}</span>
                  <span className="text-fg-muted">
                    {' '}
                    · {secs(c, t.start)} – {secs(c, t.end)} · {label(t.kind)} · {t.status} ({t.boundary}) · {t.segments} segment(s)
                  </span>
                </li>
              ))}
            </ol>
          )}
          {c.overlaps.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Overlaps">
              {c.overlaps.slice(0, 6).map((o) => (
                <li key={o.id}>
                  Overlap {o.id}: {o.speakers.map((x) => speakerName(c, x)).join(' + ')} · {secs(c, o.start)} – {secs(c, o.end)} · {o.status}
                </li>
              ))}
            </ul>
          )}
          {c.segments.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Speaker segments">
              {c.segments.slice(0, 10).map((g) => (
                <li key={g.id}>
                  #{g.utterance}.{g.part} {secs(c, g.start)} – {secs(c, g.end)} · {speakerName(c, g.speaker)}
                  {g.speaker != null ? ` by ${label(g.source ?? '')}` : ` (${label(g.unknown ?? '')})`} · {g.status} · rev {g.revision}
                </li>
              ))}
            </ul>
          )}
          {c.limits.length > 0 && <p className="pb-2 text-label text-fg-muted">Limits reached: {c.limits.map(label).join(', ')}</p>}
        </>
      )}
      <Grid>
        <Stat label="Generation" value={st?.generation ?? c?.generation} />
        <Stat label="State" value={c ? (c.ended ? `ended (${label(c.ended)})` : 'running') : null} />
        <Stat label="Speakers" value={c?.speakers.length} />
        <Stat label="Segments / unknown" value={counters.segments != null ? `${counters.segments} / ${counters.unknown_segments}` : null} />
        <Stat label="Turns / overlaps" value={counters.turns != null ? `${counters.turns} / ${counters.overlaps}` : null} />
        <Stat label="Corrections" value={counters.corrections ?? c?.corrections} />
        <Stat label="Assertions" value={counters.assertions} />
        <Stat label="Revisions applied / stale" value={counters.revisions_applied != null ? `${counters.revisions_applied} / ${counters.revisions_stale}` : null} />
        <Stat label="Config" value={st?.config_fingerprint} />
      </Grid>
    </Section>
  );
}

/** Seconds since the start of what memory covered (engine clock). */
function at(m: MemorySlice, t: number | null | undefined): string {
  if (t == null) return '…';
  return `${((t - (m.origin ?? t)) / 1e9).toFixed(2)} s`;
}

const MEMORY_STATE: Record<MemorySlice['state'], string> = {
  starting: 'starting',
  recording: 'recording',
  stopped: 'stopped, kept',
  erased: 'erased',
  revoked: 'consent withdrawn, erased',
  closed: 'session closed, erased',
};

const STEPS = [
  { value: '250', label: '¼ s' },
  { value: '1000', label: '1 s' },
  { value: '5000', label: '5 s' },
] as const;
type StepMs = (typeof STEPS)[number]['value'];

function retentionText(r: Json): string | null {
  if (!r) return null;
  return r.kind === 'bounded' ? `${Math.round(r.max_ms / 1000)} s after recording` : r.kind === 'session' ? 'until the session ends' : r.kind;
}

function Phase11({ s, connected, controls }: { s: LabState; connected: boolean; controls: MemoryControls }) {
  const m = s.memory;
  const st = m?.status;
  const c = st?.counters ?? {};
  const [revisions, setRevisions] = useState<RevisionPolicy>('as_recorded');
  const [stepMs, setStepMs] = useState<StepMs>('250');
  const kept = connected && m != null && (m.state === 'recording' || m.state === 'stopped');
  const cursor = m?.cursor && m.cursor.state !== 'closed' ? m.cursor : null;
  const speakers = s.conversation;
  const coverage = st?.coverage ?? m?.timeline?.coverage;
  return (
    <Section title="Phase 11 · Memory, REWIND & sync">
      <p className="py-3 text-label text-fg-muted">
        Only with your opt-in: the engine keeps this session’s transcripts, speakers and lifecycle events in the bridge’s process memory so you can rewind them. Nothing is written to disk and audio is never kept. It is erased when you erase it, withdraw consent, start a new test or disconnect. Records are sealed with a checksum (fnv1a64) that detects accidental corruption, not tampering.
      </p>
      {!m ? (
        <p className="pb-3 text-body text-fg-subtle">Turn on “Keep this session’s memory” and start a test. When the test ends, the session stays open so you can rewind it.</p>
      ) : (
        <>
          <Grid>
            <Stat label="State" value={MEMORY_STATE[m.state]} />
            <Stat label="Because" value={m.reason && m.state !== 'recording' ? label(m.reason) : null} />
            <Stat label="Generation" value={st?.generation ?? m.generation} />
            <Stat label="Records" value={st ? `${st.records} / ${st.policy?.limits?.max_records}` : null} />
            <Stat label="Size" value={st ? `${st.record_bytes} B` : null} />
            <Stat label="Utterances / media refs" value={st ? `${st.utterances} / ${st.media_refs}` : null} hint="Media references describe audio that was not kept" />
            <Stat label="Coverage" value={coverage ? `${at(m, coverage.from)} – ${at(m, coverage.to)}${coverage.recording ? ' (recording)' : ''}` : null} />
            <Stat label="Kept" value={retentionText(st?.policy?.retention)} />
            <Stat label="When full" value={st?.policy?.on_full ? label(st.policy.on_full) : null} />
            <Stat label="Consent granted" value={st?.consent?.granted_at ? 'yes, at start' : null} />
            <Stat label="Cursors / gaps" value={st ? `${st.cursors} / ${st.gaps}` : null} />
            <Stat label="Skipped: class / privacy / size" value={st ? `${c.skipped_class} / ${c.skipped_privacy} / ${c.skipped_oversize}` : null} />
            <Stat label="Released / expired / quarantined" value={st ? `${c.released} / ${c.expired} / ${c.quarantined}` : m.expired || m.quarantined ? `— / ${m.expired} / ${m.quarantined}` : null} />
            <Stat label="Policy" value={st?.policy_fingerprint} />
          </Grid>
          {m.limits.length > 0 && <p className="pb-2 text-label text-fg-muted">Limits reached: {m.limits.map(label).join(', ')}</p>}
          {m.erasure && (
            <p className="pb-2 text-label text-fg-muted" role="status">
              Erased {m.erasure.records} record(s), {m.erasure.transcript_revisions} transcript revision(s), {m.erasure.segment_links} speaker link(s), {m.erasure.media_refs} media reference(s), {m.erasure.sync_segments} clock segment(s) · {m.erasure.verified && !m.erasure.remaining ? 'verified empty' : `${m.erasure.remaining} remaining, not verified`}
            </p>
          )}
          <div className="flex flex-wrap gap-2 pb-4">
            <Button size="md" disabled={!kept} onClick={controls.status}>
              Refresh status
            </Button>
            <Button size="md" disabled={!kept || m.state !== 'recording'} onClick={controls.stop}>
              Stop recording
            </Button>
            <Button size="md" variant="danger" disabled={!kept} onClick={controls.erase}>
              Erase memory
            </Button>
            <Button size="md" variant="ghost" disabled={!kept} onClick={controls.revoke}>
              Withdraw consent
            </Button>
          </div>

          <p className="t-eyebrow pt-2 text-fg-subtle">Timeline</p>
          <div className="flex flex-wrap gap-2 py-2">
            <Button size="md" disabled={!kept} onClick={() => controls.timeline()}>
              Load timeline
            </Button>
            {m.timeline?.next && (
              <Button size="md" variant="ghost" disabled={!kept} onClick={() => controls.timeline(m.timeline!.next)}>
                Load more
              </Button>
            )}
          </div>
          {m.timeline && (
            <>
              <ol className="max-h-[16rem] overflow-y-auto py-2 font-mono text-[0.78rem] leading-5" aria-label="Timeline">
                {m.timeline.rows.length === 0 && <li className="text-fg-subtle">Nothing recorded.</li>}
                {m.timeline.rows.map((r) => (
                  <li key={r.seq} className="flex flex-wrap gap-x-2 pb-1 text-fg-muted sm:flex-nowrap sm:pb-0">
                    <span className="w-16 shrink-0 text-right tabular-nums text-fg-subtle">{at(m, r.time)}</span>
                    <span className="min-w-0 break-all text-fg sm:w-52 sm:shrink-0 sm:break-normal">{r.kind}</span>
                    <span className="pl-[4.5rem] sm:w-24 sm:shrink-0 sm:pl-0">{r.cls}</span>
                    <span className={`sm:w-24 sm:shrink-0 ${r.dataClass === 'content' ? 'text-accent-text' : ''}`}>[{r.dataClass}]</span>
                    <span className="min-w-0 truncate">
                      {r.utterance != null ? `u${r.utterance}${r.revision != null ? ` rev ${r.revision}` : ''} · ` : ''}#{r.seq}
                    </span>
                  </li>
                ))}
              </ol>
              {m.timeline.gaps.length > 0 && (
                <ul className="pb-2 text-label text-fg-muted" aria-label="Gaps">
                  {m.timeline.gaps.map((g: Json, i: number) => (
                    <li key={i}>
                      Gap {m.origin != null && g.from < m.origin ? 'before memory started' : at(m, g.from)} – {g.to == null ? 'now' : at(m, g.to)}: {label(g.reason)}
                    </li>
                  ))}
                </ul>
              )}
            </>
          )}

          <p className="t-eyebrow pt-3 text-fg-subtle">REWIND</p>
          <div className="grid gap-2 py-2 sm:grid-cols-2">
            <Segmented<RevisionPolicy>
              label="Replay"
              value={revisions}
              onChange={setRevisions}
              options={[
                { value: 'as_recorded', label: 'As it happened' },
                { value: 'latest', label: 'Final text' },
              ]}
            />
            <Segmented<StepMs> label="Step" value={stepMs} onChange={setStepMs} options={STEPS.map((x) => ({ value: x.value, label: x.label }))} />
          </div>
          <div className="flex flex-wrap gap-2 pb-2">
            <Button size="md" disabled={!kept} onClick={() => controls.open(revisions)}>
              {cursor ? 'Open another cursor' : 'Open cursor'}
            </Button>
            <Button size="md" variant="primary" disabled={!kept || !cursor || cursor.state === 'ended'} onClick={() => controls.step(cursor.id, Number(stepMs))}>
              Step
            </Button>
            <Button size="md" variant="ghost" disabled={!kept || !cursor || m.origin == null} onClick={() => controls.seek(cursor.id, coverage?.from ?? m.origin!)}>
              Back to start
            </Button>
            <Button size="md" variant="ghost" disabled={!kept || !cursor} onClick={() => controls.close(cursor.id)}>
              Close cursor
            </Button>
          </div>
          {m.cursor && (
            <p className="pb-2 text-label text-fg-muted" role="status">
              Cursor {m.cursor.id} · {m.cursor.revisions === 'latest' ? 'final text' : 'as it happened'} · {m.cursor.state} · at {at(m, m.cursor.position)} · {m.cursor.steps} step(s)
              {m.window && (
                <>
                  {' '}
                  · window {at(m, m.window.start)} – {at(m, m.window.end)}, {m.window.records} record(s){m.window.truncated ? ', cut at the record limit' : ''}
                </>
              )}
            </p>
          )}
          {m.replayed.length > 0 && (
            <ol className="space-y-1.5 py-2" aria-label="Rewound transcript">
              {m.replayed.map((t) => (
                <li key={t.utterance} className="text-body">
                  {t.speakers.length > 0 && speakers && <span className="font-[600] text-fg">{t.speakers.map((x) => speakerName(speakers, x)).join(', ')}: </span>}
                  <span className={t.status === 'final' ? 'text-fg' : t.status === 'cancelled' ? 'text-fg-subtle line-through' : 'text-fg-muted'}>{t.text || '(empty)'}</span>
                  <span className="block text-label text-fg-muted">
                    #{t.utterance} · {t.status} rev {t.revision} · {t.chain} revision(s) recorded · from {at(m, t.start)}
                  </span>
                </li>
              ))}
            </ol>
          )}
          {m.window && m.window.media.length > 0 && (
            <ul className="py-1 text-label text-fg-muted" aria-label="Media references">
              {m.window.media.map((x: Json) => (
                <li key={x.id}>
                  Audio of #{x.utterance}: frames {x.frame_range?.[0]}–{x.frame_range?.[1]}
                  {x.format ? ` at ${x.format.sample_rate} Hz` : ''} · {x.availability?.state === 'unavailable' ? `unavailable (${label(x.availability.reason)})` : x.availability?.state}
                </li>
              ))}
            </ul>
          )}
          {(st?.sync?.length ?? 0) > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Clock maps">
              {st.sync.map((x: Json) => (
                <li key={x.stream}>
                  Stream {String(x.stream).slice(0, 8)} · {x.sample_rate ?? '?'} Hz · {x.segments?.length ?? 0} segment(s), max residual{' '}
                  {x.segments?.length ? `${Math.max(...x.segments.map((g: Json) => g.max_residual_ns ?? 0))} ns` : '—'} · {x.discontinuities?.length ?? 0} discontinuit{x.discontinuities?.length === 1 ? 'y' : 'ies'} · absolute time {x.absolute?.kind ?? 'unknown'}
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </Section>
  );
}

/** Circuit numbers as typed; empty until the user, who is the host here, gives them. */
interface CircuitInput {
  failures: string;
  cooldown: string;
  probes: string;
}

/** A policy with the circuit only when all of its numbers were given. */
function routePolicy(c: CircuitInput): RoutePolicyInput {
  const [failure_threshold, cooldown_ms, half_open_probes] = [c.failures, c.cooldown, c.probes].map(Number);
  const given = [failure_threshold, cooldown_ms, half_open_probes].every((n) => Number.isInteger(n) && n > 0);
  return given ? { circuit: { failure_threshold, cooldown_ms, half_open_probes } } : {};
}

function Phase12({ s, circuit, setCircuit, onRefresh }: { s: LabState; circuit: CircuitInput; setCircuit: (c: CircuitInput) => void; onRefresh: () => void }) {
  const r = s.routes;
  const latest = r?.decisions[0];
  const n = r?.counters ?? {};
  const speech = r?.status?.governor?.domains?.find((d: Json) => d.domain === 'recognition');
  const fields: [keyof CircuitInput, string][] = [
    ['failures', 'Failures that open a circuit'],
    ['cooldown', 'Cooldown (ms)'],
    ['probes', 'Half-open probes'],
  ];
  return (
    <Section title="Phase 12 · Routing: decisions, circuits, fallback">
      <p className="py-3 text-label text-fg-muted">
        Which recognizer the engine chose and why. Privacy and consent come before any preference. After repeated failures an adapter’s circuit opens: it is left out until a cooldown has passed, then tried again. The circuit numbers come from the host (here: what you type), not from the engine; without them there is no circuit. This bridge registers one recognizer, so there is nothing to fall back to.
      </p>
      <div className="grid gap-2 pb-3 sm:grid-cols-3">
        {fields.map(([key, name]) => (
          <label key={key} className="min-w-0">
            <span className="text-label text-fg-subtle">{name}</span>
            <input
              type="number"
              min={1}
              step={1}
              value={circuit[key]}
              disabled={s.running}
              onChange={(e) => setCircuit({ ...circuit, [key]: e.target.value })}
              placeholder="not set"
              className="mt-1 h-11 w-full rounded-full bg-[var(--glass-top)] px-4 text-body text-fg outline-none focus:ring-2 focus:ring-[var(--accent)] disabled:opacity-40"
              aria-label={name}
            />
          </label>
        ))}
      </div>
      {!r ? (
        <p className="pb-3 text-body text-fg-subtle">Turn on “Choose the recognizer by policy” and start a test. Fill in all three numbers to use a circuit.</p>
      ) : (
        <>
          {latest && (
            <div className="py-2">
              <p className="text-body text-fg">
                <span className="font-[600]">{latest.selected ?? 'No route'}</span>
                <span className="text-fg-muted">
                  {' '}
                  · {latest.domain}, decision {latest.id}.{latest.revision} · fallback: {latest.fallbackChain.length ? latest.fallbackChain.join(', ') : 'none'} · telemetry{' '}
                  {latest.telemetryUnknown ? 'unknown or stale' : latest.snapshotAgeMs != null ? `${latest.snapshotAgeMs} ms old` : 'none'}
                </span>
              </p>
              <ul className="pt-1 text-label text-fg-muted" aria-label="Latest decision">
                {latest.candidates.map((c) => (
                  <li key={c.adapter}>
                    {c.adapter}: {c.eligible ? 'eligible' : 'left out'} ({c.reasons.map(label).join(', ')})
                  </li>
                ))}
              </ul>
            </div>
          )}
          {r.circuits.length > 0 && (
            <table className="w-full py-2 text-left text-label text-fg-muted" aria-label="Circuits">
              <thead className="text-fg-subtle">
                <tr>
                  <th className="py-1 pr-3 font-[560]">Adapter</th>
                  <th className="py-1 pr-3 font-[560]">Circuit</th>
                  <th className="py-1 font-[560]">Detail</th>
                </tr>
              </thead>
              <tbody>
                {r.circuits.map((c) => (
                  <tr key={`${c.domain}-${c.adapter}`}>
                    <td className="py-1 pr-3 text-fg">
                      {c.adapter} ({c.domain})
                    </td>
                    <td className="py-1 pr-3">{c.state}</td>
                    <td className="py-1">{c.detail}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          {r.fallbacks.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Fallbacks">
              {r.fallbacks.slice(0, 6).map((f, i) => (
                <li key={`${r.fallbacks.length - i}`}>
                  {f.from} → {f.to} ({f.domain}, {label(f.reason)})
                </li>
              ))}
            </ul>
          )}
          {r.outcomes.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Route outcomes">
              {r.outcomes.slice(0, 6).map((o) => (
                <li key={o.id}>
                  Decision {o.id}: {label(o.result)}
                  {o.failure ? ` (${label(o.failure)})` : ''} · {o.attempts} attempt(s) · {o.history.join(' → ')}
                </li>
              ))}
            </ul>
          )}
          {r.limits.length > 0 && <p className="pb-2 text-label text-fg-muted">Limits reached: {r.limits.join(', ')}</p>}
        </>
      )}
      <Grid>
        <Stat label="Decided / refused" value={r ? `${n.decided ?? 0} / ${n.rejected ?? 0}` : null} />
        <Stat label="Fallbacks" value={r ? (n.fallbacks ?? 0) : null} />
        <Stat label="Circuits opened / recovered" value={r ? `${n.circuits_opened ?? 0} / ${n.recovered ?? 0}` : null} />
        <Stat label="Succeeded / partial / failed" value={r ? `${n.succeeded ?? 0} / ${n.partial ?? 0} / ${n.failed ?? 0}` : null} />
        <Stat label="Cancelled / past deadline" value={r ? `${n.cancelled ?? 0} / ${n.deadline_exceeded ?? 0}` : null} />
        <Stat label="Recognizer workers / limit" value={speech ? `${speech.workers} / ${speech.worker_limit}` : null} />
      </Grid>
      <div className="flex flex-wrap gap-2 pb-4">
        <Button size="md" variant="ghost" disabled={!s.running} onClick={onRefresh}>
          Refresh routing
        </Button>
      </div>
    </Section>
  );
}

const MODALITY_NAMES: Record<string, string> = { audio: 'Audio', visual_frame: 'Visual frames', ocr: 'Text reading (OCR)', captions: 'Captions' };
const modalityName = (k: string) => MODALITY_NAMES[k] ?? label(k);
const pct = (v: number) => `${Math.round(v * 100)}%`;

/** Phase 13: the modalities of a session that asked for them. */
function modalityPolicy(partials: boolean, conversation: boolean): ModalityPolicyInput {
  return { enabled: ['audio', 'visual_frame', 'ocr', 'captions'], captions: { partials, speakers: conversation } };
}

function Phase13({ s, connected, controls }: { s: LabState; connected: boolean; controls: ModalityControls }) {
  const m = s.modality;
  // Sequences of what this page described in this generation (the panel is keyed by it).
  const [frameSeq, setFrameSeq] = useState(0);
  const [ocrSeq, setOcrSeq] = useState(0);
  const [text, setText] = useState('EXIT');
  const camera = m?.sources.find((x) => x.modality === 'visual_frame');
  const reader = m?.sources.find((x) => x.modality === 'ocr');
  const mic = m?.devices.find((d) => d.modality === 'audio');
  const live = connected && Boolean(m) && !m?.stopped && (m?.generation ?? 0) > 0;
  const lastFrame = camera && frameSeq > 0 ? { source: camera.id, item: frameSeq - 1 } : null;
  const nf = m?.negotiated;
  return (
    <Section title="Phase 13 · Modalities: devices, permissions, captions, frames">
      <p className="py-3 text-label text-fg-muted">
        What each modality is doing, as the engine sees it. Captions come from this session’s own transcript. No camera or text reader ships with the engine: the camera here is simulated, its frames are described (size, format, time) and never sent, and the “read” text is what you type, standing in for a reader. Devices are shown by a session id, never by name. The audio permission comes from your consent and the browser’s, so it cannot be set here.
      </p>
      {!m ? (
        <p className="pb-3 text-body text-fg-subtle">Turn on “Run modalities” and start a test.</p>
      ) : (
        <>
          <p className="py-2 text-body text-fg" role="status" aria-label="Capture indicator">
            {m.stopped
              ? `Modalities stopped (${m.stopped}): the engine no longer reports what is capturing.`
              : m.capturing.length
                ? `Capturing now: ${m.capturing.map(modalityName).join(', ')}`
                : 'Nothing is capturing.'}
          </p>
          <table className="w-full py-2 text-left text-label text-fg-muted" aria-label="Modalities">
            <thead className="text-fg-subtle">
              <tr>
                <th className="py-1 pr-3 font-[560]">Modality</th>
                <th className="py-1 pr-3 font-[560]">{m.stopped ? 'Health (last reported)' : 'Health'}</th>
                <th className="py-1 font-[560]">Permission (you / platform)</th>
              </tr>
            </thead>
            <tbody>
              {m.enabled.map((k) => (
                <tr key={k}>
                  <td className="py-1 pr-3 text-fg">{modalityName(k)}</td>
                  <td className="py-1 pr-3">{m.health[k] ?? '—'}</td>
                  <td className="py-1">{m.permissions[k] ? `${label(m.permissions[k].user)} / ${label(m.permissions[k].platform)}` : 'not needed'}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {m.devices.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Devices">
              {m.devices.map((d) => (
                <li key={d.id}>
                  Device {d.id} · {modalityName(d.modality)} · {d.lifecycle} · id {d.stability}
                  {d.backend ? ` · backend ${d.backend}` : ''} · {d.formats}
                </li>
              ))}
            </ul>
          )}
          {m.sources.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Sources">
              {m.sources.map((x) => (
                <li key={x.id}>
                  Source {x.id} · {x.modality ? modalityName(x.modality) : 'source'} · {x.state}
                  {x.modality === 'visual_frame' ? ` · ${x.framesHeld} frame(s) held` : ''}
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      <div className="flex flex-wrap gap-2 py-2">
        <Button size="md" disabled={!live || Boolean(camera)} onClick={controls.addCamera}>
          Describe a camera
        </Button>
        <Button size="md" disabled={!live || !camera} onClick={() => controls.permission('user', 'granted')}>
          You allow the camera
        </Button>
        <Button size="md" disabled={!live || !camera} onClick={() => controls.permission('platform', 'granted')}>
          Platform allows it
        </Button>
        <Button size="md" disabled={!live || !camera} onClick={() => controls.permission('user', 'denied')}>
          You deny it
        </Button>
      </div>
      <div className="flex flex-wrap gap-2 py-2">
        <Button
          size="md"
          disabled={!live || !camera}
          onClick={() => {
            if (!camera) return;
            controls.frame(camera.id, frameSeq);
            setFrameSeq(frameSeq + 1);
          }}
        >
          Describe frame {frameSeq}
        </Button>
        <Button size="md" disabled={!live || !lastFrame} onClick={() => camera && controls.frame(camera.id, frameSeq - 1)}>
          Send it again
        </Button>
        <Button size="md" disabled={!live || !camera} onClick={() => camera && controls.sourceState(camera.id, 'disconnected')}>
          Unplug the camera
        </Button>
        <Button size="md" disabled={!live || !camera} onClick={() => camera && controls.sourceState(camera.id, { failed: 'camera_busy' })}>
          Camera fails
        </Button>
        <Button size="md" disabled={!live || !camera} onClick={() => camera && controls.sourceState(camera.id, 'connected')}>
          Reconnect the camera
        </Button>
      </div>
      <div className="flex flex-col gap-2 py-2 sm:flex-row sm:items-end">
        <Button size="md" disabled={!live || Boolean(reader)} onClick={controls.addReader}>
          Add a text reader
        </Button>
        <label className="min-w-0 flex-1">
          <span className="text-label text-fg-subtle">Text the reader “saw”</span>
          <input
            value={text}
            maxLength={200}
            onChange={(e) => setText(e.target.value)}
            className="mt-1 h-11 w-full rounded-full bg-[var(--glass-top)] px-4 text-body text-fg outline-none focus:ring-2 focus:ring-[var(--accent)]"
            aria-label="Text the reader saw"
          />
        </label>
        <Button
          size="md"
          disabled={!live || !reader || !lastFrame || text.trim().length === 0}
          onClick={() => {
            if (!reader || !lastFrame) return;
            controls.ocr(reader.id, ocrSeq, lastFrame, text.trim());
            setOcrSeq(ocrSeq + 1);
          }}
        >
          Read the last frame
        </Button>
      </div>
      <div className="flex flex-wrap gap-2 py-2">
        <Button size="md" variant="ghost" disabled={!live || !mic} onClick={() => mic && controls.negotiate(mic.id, 16000)}>
          Ask for 16 kHz mono
        </Button>
        <Button size="md" variant="ghost" disabled={!connected || !m || (m.generation ?? 0) === 0} onClick={controls.status}>
          Refresh modalities
        </Button>
        <Button size="md" variant="ghost" disabled={!live} onClick={controls.stop}>
          Stop modalities
        </Button>
      </div>
      {m && (
        <>
          {(m.lastSubmit || m.duplicates > 0) && (
            <p className="py-1 text-label text-fg-muted">
              Last submission: {m.lastSubmit ?? '—'} · repeats ignored: {m.duplicates}
            </p>
          )}
          {m.refusals.length > 0 && <p className="py-1 text-label text-fg-muted">Refused: {m.refusals.map(label).join(', ')}</p>}
          {nf && (
            <p className="py-1 text-label text-fg-muted">
              Device {mic?.id} would deliver {nf.delivered?.sample_rate} Hz, {nf.delivered?.channels} ch, {nf.delivered?.sample_format} (device side: {nf.device?.sample_rate} Hz {nf.device?.sample_format})
              {nf.adjustments?.length ? `, adjusted: ${nf.adjustments.map((a: Json) => label(String(a?.field ?? ''))).join(', ')}` : ''}
            </p>
          )}
          {m.frames.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Frames">
              {m.frames.slice(0, 6).map((f) => (
                <li key={`${f.source}-${f.item}`}>
                  Frame {f.item} of source {f.source}: {f.width}×{f.height} {f.format}, integrity {f.integrity} (a reference, no pixels)
                </li>
              ))}
            </ul>
          )}
          {m.ocr.length > 0 && (
            <ul className="py-2 text-body text-fg" aria-label="Text read">
              {m.ocr.slice(0, 6).map((o) => (
                <li key={`${o.source}-${o.item}`}>
                  {o.regions.length === 0
                    ? `Reader ${o.source} found no text on frame ${o.frame.source}:${o.frame.item}`
                    : o.regions.map((r, i) => (
                        <span key={i}>
                          “{r.text}”{' '}
                          <span className="text-label text-fg-muted">
                            · frame {o.frame.source}:{o.frame.item} at {pct(r.x)}, {pct(r.y)} ({pct(r.width)} × {pct(r.height)}) · {r.confidence == null ? 'no confidence given' : `confidence ${r.confidence.toFixed(2)}`}
                          </span>
                        </span>
                      ))}
                </li>
              ))}
            </ul>
          )}
          {m.captions.length > 0 && (
            <ul className="py-2 text-body text-fg" aria-label="Captions">
              {m.captions.slice(0, 8).map((c) => (
                <li key={`${c.stream}-${c.utterance}`}>
                  {c.speaker != null && s.conversation ? <span className="font-[600]">{speakerName(s.conversation, c.speaker)}: </span> : null}
                  {c.text || '…'} <span className="text-label text-fg-muted">({c.status})</span>
                </li>
              ))}
            </ul>
          )}
          {m.gaps.length > 0 && <p className="py-1 text-label text-fg-muted">Missing inputs: {m.gaps.slice(0, 4).join('; ')}</p>}
          <Grid>
            <Stat label="Generation" value={m.generation || null} />
            <Stat label="Captions received" value={m.captions.length} hint="Utterances captioned in this session (one line each, latest revision)" />
            <Stat label="Text results" value={m.ocr.length} />
            <Stat label="Sources / limit" value={m.limits ? `${m.sources.length} / ${m.limits.max_sources}` : null} />
            <Stat label="Frames held limit" value={m.limits?.max_frames ?? null} />
            <Stat label="Camera frame" value={`${LAB_CAMERA.width}×${LAB_CAMERA.height} ${LAB_CAMERA.format}`} hint={`The simulated camera's description: a frame every ${LAB_CAMERA.frameMs} ms`} />
          </Grid>
        </>
      )}
    </Section>
  );
}

const TOPICS = ['all', 'session', 'audio', 'analysis', 'speech', 'semantic', 'translation', 'orchestration', 'delivery', 'conversation', 'memory', 'route', 'modality'] as const;
type Topic = (typeof TOPICS)[number];

function EventLog({ s }: { s: LabState }) {
  const [topic, setTopic] = useState<Topic>('all');
  const shown = useMemo(
    () => s.events.filter((e) => topic === 'all' || (topic === 'session' ? e.topic.startsWith('session') : e.topic === topic)),
    [s.events, topic]
  );
  return (
    <Section title="CE event log (this session, newest first)">
      {/* Thirteen topics do not fit a phone: the filter scrolls sideways there. */}
      <div className="-mx-1 overflow-x-auto px-1 py-3">
        <div className="min-w-[72rem]">
          <Segmented<Topic> label="Event topic" value={topic} onChange={setTopic} options={TOPICS.map((t) => ({ value: t, label: t[0].toUpperCase() + t.slice(1) }))} />
        </div>
      </div>
      <ol className="max-h-[22rem] overflow-y-auto py-2 font-mono text-[0.78rem] leading-5" aria-label="Events">
        {shown.length === 0 && <li className="text-fg-subtle">No events yet.</li>}
        {shown.map((e) => (
          <li key={e.sequence} className="flex flex-wrap gap-x-2 text-fg-muted sm:flex-nowrap">
            <span className="w-10 shrink-0 text-right tabular-nums text-fg-subtle">{e.sequence}</span>
            <span className="shrink-0 text-fg sm:w-28">{e.topic}</span>
            <span className="shrink-0 sm:w-40">{e.kind}</span>
            <span className={`shrink-0 ${e.privacy === 'content' ? 'text-accent-text' : ''}`}>[{e.privacy}]</span>
            <span className="min-w-0 basis-full break-words pl-12 sm:basis-auto sm:truncate sm:pl-0">{e.summary}</span>
          </li>
        ))}
      </ol>
    </Section>
  );
}

/** The Engine Lab page. `deps` lets tests inject a fake bridge and microphone. */
export function EnginePage({ language, deps }: { language: { code: string; bcp47: string }; deps?: LabDeps }) {
  const lab = useEngineLab(deps);
  const s = lab.state;
  const [url, setUrl] = useState(CE_BRIDGE_URL);
  const [quick, setQuick] = useState(ENGINE_SERVES_PAGE);
  const [mode, setMode] = useState<LabMode>('push-to-talk');
  const [analysis, setAnalysis] = useState(true);
  const [semantics, setSemantics] = useState(true);
  const [conversation, setConversation] = useState(true);
  const [speaker, setSpeaker] = useState('');
  const [keepMemory, setKeepMemory] = useState(false);
  const [onFull, setOnFull] = useState<MemoryOptions['onFull']>('stop');
  const [keepFor, setKeepFor] = useState<'session' | '60000'>('session');
  const [routing, setRouting] = useState(false);
  const [circuit, setCircuit] = useState<CircuitInput>({ failures: '', cooldown: '', probes: '' });
  const [phaseOptions, setPhaseOptions] = useState<PhaseOptions>({});
  const [modalities, setModalities] = useState(false);
  const [partials, setPartials] = useState(false);
  const connected = s.connection === 'connected';
  // Where the voice goes, unless the bridge is on this computer.
  const remote = remoteHost(connected ? lab.url : bridgeAddress(url));
  const notice = `This engine is not on this device: your voice leaves this device and goes over the internet to ${remote}. There is no sign-in: anyone with the address can use that engine.`;
  const english = language.code.toLowerCase().startsWith('en');
  const startOpts = {
    mode,
    analysis: mode === 'hands-free' || analysis,
    lang: english ? language.bcp47 : 'en-US',
    semantics,
    conversation,
    speaker: conversation && validLabel(speaker) ? speaker.trim() : undefined,
    memory: keepMemory ? { onFull, boundedMs: keepFor === 'session' ? null : Number(keepFor) } : undefined,
    routes: routing ? routePolicy(circuit) : undefined,
    ...phaseOptions,
    modalities: modalities ? modalityPolicy(partials, conversation) : undefined,
  };

  if (quick) return <QuickTest lab={lab} notice={notice} onShowAll={() => setQuick(false)} />;

  return (
    <Page wide eyebrow="Communication Engine" title="Engine Lab" description={`Test the engine${remote ? '' : ' on this computer'}: runtime, audio capture, audio intelligence, speech recognition and language, semantic interpretation, translation and speech output (test output only), pipelines, conversation assembly, memory with rewind, routing, and modalities with captions.`}>
      <Section title="Bridge">
        <div className="flex flex-col gap-3 py-3 sm:flex-row sm:items-end">
          <label className="min-w-0 flex-1">
            <span className="text-label text-fg-subtle">Bridge address</span>
            <input
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              className="mt-1 h-11 w-full rounded-full bg-[var(--glass-top)] px-4 text-body text-fg outline-none focus:ring-2 focus:ring-[var(--accent)]"
              spellCheck={false}
              aria-label="Bridge address"
            />
          </label>
          {connected ? (
            <Button size="sm" onClick={lab.disconnect}>
              Disconnect
            </Button>
          ) : (
            <Button size="sm" variant="primary" onClick={() => lab.connect(url)} disabled={s.connection === 'connecting'}>
              {s.connection === 'connecting' ? 'Connecting…' : 'Connect'}
            </Button>
          )}
        </div>
        <p className="pb-3 text-label text-fg-muted" role="status">
          {connected ? `Connected · ${s.info?.recognizers?.length ?? 0} recognizer(s) registered` : s.connection === 'connecting' ? 'Connecting…' : 'Not connected'}
        </p>
      </Section>

      {s.error && (
        <div className="pt-5">
          <Banner tone="error">{s.error}</Banner>
        </div>
      )}
      {remote && (
        <div className="pt-5">
          <Banner>{notice}</Banner>
        </div>
      )}
      {!english && (
        <div className="pt-5">
          <Banner>The speech model is English only, so the lab tests in English (en-US) whatever your Talktual language is.</Banner>
        </div>
      )}

      <Section title="Test">
        <div className="py-3">
          <Segmented<LabMode>
            label="How to listen"
            value={mode}
            onChange={setMode}
            options={[
              { value: 'push-to-talk', label: 'Push to talk' },
              { value: 'hands-free', label: 'Hands-free' },
            ]}
          />
        </div>
        <Switch
          label="Run audio intelligence (Phase 3)"
          description={mode === 'hands-free' ? 'Always on in hands-free mode: it finds where phrases start and end.' : 'Activity, segments, quality and conditions while you talk.'}
          checked={mode === 'hands-free' || analysis}
          disabled={mode === 'hands-free' || s.running}
          onChange={setAnalysis}
        />
        <Switch
          label="Interpret meaning (Phase 5)"
          description="Numbers, times, dates, amounts, references like “it” and the kind of utterance, on the bridge with on-device rules."
          checked={semantics}
          disabled={s.running}
          onChange={setSemantics}
        />
        <Switch
          label="Assemble the conversation (Phase 10)"
          description="Who spoke when, turns and overlaps, from the names you give below. No voice analysis."
          checked={conversation}
          disabled={s.running}
          onChange={setConversation}
        />
        <Switch
          label="Keep this session’s memory (Phase 11)"
          description="Opt-in for this test only: the engine keeps its transcripts, speakers and lifecycle events in memory so you can rewind them after the test. Erased when you erase it, withdraw consent, start again or disconnect."
          checked={keepMemory}
          disabled={s.running}
          onChange={setKeepMemory}
        />
        {keepMemory && (
          <div className="grid gap-2 py-2 sm:grid-cols-2">
            <Segmented<MemoryOptions['onFull']>
              label="When memory is full"
              value={onFull}
              onChange={setOnFull}
              options={[
                { value: 'stop', label: 'Stop recording' },
                { value: 'drop_oldest', label: 'Drop the oldest' },
              ]}
            />
            <Segmented<'session' | '60000'>
              label="Keep records"
              value={keepFor}
              onChange={setKeepFor}
              options={[
                { value: 'session', label: 'For the session' },
                { value: '60000', label: '1 minute' },
              ]}
            />
          </div>
        )}
        <Switch
          label="Choose the recognizer by policy (Phase 12)"
          description="Shows each routing decision, circuits and outcomes. Off: the engine takes the first registered recognizer, as before."
          checked={routing}
          disabled={s.running}
          onChange={setRouting}
        />
        <PhaseSwitches options={phaseOptions} onChange={setPhaseOptions} disabled={s.running} />
        <Switch
          label="Run modalities (Phase 13)"
          description="Health per modality, the capture indicator, devices, permissions and captions from the transcript, plus a simulated camera and text reader. Captions show speakers when the conversation runs."
          checked={modalities}
          disabled={s.running}
          onChange={setModalities}
        />
        {modalities && (
          <Switch label="Show captions while they change" description="Off: a caption appears when its utterance is final." checked={partials} disabled={s.running} onChange={setPartials} />
        )}
        <p className="py-3 text-label text-fg-muted">
          Your microphone is used only while you hold the button (or between Start and Stop). {remote ? `Audio goes over the internet to the engine at ${remote}, which transcribes it there with an English model.` : 'Audio goes to the bridge on this computer, which transcribes it with an on-device English model.'} Nothing is stored unless you keep this session’s memory (in the bridge’s memory, erased with the session) or the bridge was started with <code>--log-finals</code>.
        </p>
        <div className="flex flex-wrap gap-2 pb-4">
          {mode === 'push-to-talk' ? (
            <Button
              variant="primary"
              disabled={!connected}
              className="touch-none"
              onPointerDown={() => void lab.start(startOpts)}
              onPointerUp={lab.stop}
              onPointerLeave={() => s.running && lab.stop()}
              onKeyDown={(e) => (e.key === ' ' || e.key === 'Enter') && !e.repeat && void lab.start(startOpts)}
              onKeyUp={(e) => (e.key === ' ' || e.key === 'Enter') && lab.stop()}
            >
              {s.running ? 'Listening… release to finish' : 'Hold to talk'}
            </Button>
          ) : s.running ? (
            <Button variant="primary" onClick={lab.stop}>
              Stop listening
            </Button>
          ) : (
            <Button variant="primary" disabled={!connected} onClick={() => void lab.start(startOpts)}>
              Start listening
            </Button>
          )}
          <Button size="md" disabled={!s.running} onClick={lab.reset}>
            Reset recognizer
          </Button>
          <Button size="md" variant="danger" disabled={!s.running} onClick={lab.abort}>
            Abort
          </Button>
          <Button size="md" variant="ghost" disabled={!connected} onClick={lab.refreshHealth}>
            Refresh health
          </Button>
        </div>
        {s.warnings.length > 0 && <p className="pb-3 text-label text-fg-muted">Warnings: {s.warnings.join(', ')}</p>}
      </Section>

      <Phase13 key={s.modality?.generation ?? 0} s={s} connected={connected} controls={lab.modality} />
      <Phase11 s={s} connected={connected} controls={lab.memory} />
      <Phase10 s={s} name={speaker} setName={setSpeaker} onAssert={lab.assertSpeaker} />
      <ConversationCorrections s={s} controls={lab.phases} />
      <Phase12 s={s} circuit={circuit} setCircuit={setCircuit} onRefresh={lab.requestRoutes} />
      <Phases6to9 s={s} options={phaseOptions} connected={connected} controls={lab.phases} />
      <Phase5 s={s} onConfirm={lab.confirm} onResetContext={lab.resetContext} />
      <Phase4 s={s} />
      <Phase3 s={s} />
      <Phase2 s={s} />
      <Phase1 s={s} />
      <EventLog s={s} />
    </Page>
  );
}
