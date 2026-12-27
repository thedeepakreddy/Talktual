// Engine Lab panels for Phases 6–9, the switches that ask for them, the
// Phase 10 corrections and the engine's catalog. State and messages:
// ../../engineLab/phases6to9.ts.

import { useState, type ReactNode } from 'react';
import { Button, Section, Segmented, Switch } from '../../components/ui';
import type { LabState } from '../../engineLab/labState';
import type { PhaseControls, PhaseOptions, PhasesState, SpeechControl, TargetLanguage, TranslationLine, TranslationOptions, TranslatorId } from '../../engineLab/phases6to9';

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

const words = (v: unknown) => String(v ?? '').replace(/_/g, ' ');
const FIELD = 'mt-1 h-11 w-full rounded-full bg-[var(--glass-top)] px-4 text-body text-fg outline-none focus:ring-2 focus:ring-[var(--accent)] disabled:opacity-40';

const TARGETS: { value: TargetLanguage; label: string }[] = [
  { value: 'es', label: 'Spanish' },
  { value: 'fr', label: 'French' },
  { value: 'de', label: 'German' },
];
const TRANSLATORS: { value: TranslatorId; label: string }[] = [
  { value: 'ce.translate.memory', label: 'Phrasebook' },
  { value: 'talktual.scripted-echo', label: 'Scripted echo' },
];

/** The switches in the "Test" section. */
export function PhaseSwitches({ options, onChange, disabled }: { options: PhaseOptions; onChange: (o: PhaseOptions) => void; disabled: boolean }) {
  const { translation: t, pipeline: p } = options;
  const translate = (change: Partial<TranslationOptions>) => t && onChange({ ...options, translation: { ...t, ...change } });
  return (
    <>
      <Switch
        label="Translate the transcript (Phase 6)"
        description="Scripted test output, not a real translation: no translation model is installed. The phrasebook knows a few fixed sentences; the echo returns your words in capitals with the language in front."
        checked={t != null}
        disabled={disabled}
        onChange={(on) => onChange({ ...options, translation: on ? { adapter: 'ce.translate.memory', target: 'es', glossary: false } : undefined })}
      />
      {t && (
        <>
          <div className="grid gap-2 py-2 sm:grid-cols-2">
            <Segmented<TranslatorId> label="Test translator" value={t.adapter} onChange={(adapter) => translate({ adapter })} options={TRANSLATORS} />
            <Segmented<TargetLanguage> label="Translate into" value={t.target} onChange={(target) => translate({ target })} options={TARGETS} />
          </div>
          {t.adapter === 'talktual.scripted-echo' && t.target === 'es' && (
            <Switch
              label="Check against the glossary"
              description="Say “room service” or “check-in desk”: the engine knows the Spanish terms and flags the echo’s text because they are missing."
              checked={t.glossary}
              disabled={disabled}
              onChange={(glossary) => translate({ glossary })}
            />
          )}
        </>
      )}
      <Switch
        label="Run the stages as one pipeline (Phase 7)"
        description="The engine starts, supervises, resets and stops the stages you turned on together. If an optional one cannot run, the others go on."
        checked={p != null}
        disabled={disabled}
        onChange={(on) => onChange({ ...options, pipeline: on ? { stop: 'drain', finalDeadlineMs: null } : undefined })}
      />
      {p && (
        <div className="grid items-end gap-2 py-2 sm:grid-cols-2">
          <Segmented<'drain' | 'cancel'>
            label="Stop pipeline"
            value={p.stop}
            onChange={(stop) => onChange({ ...options, pipeline: { ...p, stop } })}
            options={[
              { value: 'drain', label: 'Finish first' },
              { value: 'cancel', label: 'Cancel' },
            ]}
          />
          <label className="min-w-0">
            <span className="text-label text-fg-subtle">Deadline for a final transcript (ms)</span>
            <input
              type="number"
              min={1}
              step={1}
              value={p.finalDeadlineMs ?? ''}
              disabled={disabled}
              onChange={(e) => onChange({ ...options, pipeline: { ...p, finalDeadlineMs: Math.floor(Number(e.target.value)) > 0 ? Math.floor(Number(e.target.value)) : null } })}
              placeholder="not set"
              className={FIELD}
              aria-label="Deadline for a final transcript (ms)"
            />
          </label>
        </div>
      )}
    </>
  );
}

function Phase6({ s, controls }: { s: LabState; controls: PhaseControls }) {
  const t = s.phases.translation;
  const st = t?.status;
  const c = st?.counters ?? {};
  const live = s.running && t != null && t.ended == null;
  // Finals of earlier tests are still listed, and every test counts from 0:
  // only a final translation has its (newest) final for sure.
  const source = (l: TranslationLine) => (l.state === 'final' ? s.finals.find((f) => f.utterance === l.utterance)?.text : undefined);
  return (
    <Section title="Phase 6 · Translation (test output)">
      <p className="py-3 text-label text-fg-muted">
        Scripted test output, not a real translation. A real translation model needs the owner’s approval to download. What you test here is the engine around it: which transcript revision a translation belongs to, how it settles, and that a sentence without a translation says so.
      </p>
      {!t ? (
        <p className="pb-3 text-body text-fg-subtle">Turn on “Translate the transcript” and start a test. With the phrasebook, say “good evening” or “is the pool open today”.</p>
      ) : (
        <ol className="space-y-2 py-3" aria-label="Test translations">
          {t.lines.slice(0, 10).map((l) => (
            <li key={l.utterance} className="text-body">
              {source(l) && <span className="block text-label text-fg-subtle">{source(l)}</span>}
              {l.missing ? <span className="text-fg-muted">no translation ({words(l.missing)})</span> : <span className={l.state === 'final' ? 'text-fg' : 'text-fg-muted'}>{l.text}</span>}
              <span className="block text-label text-fg-muted">
                #{l.utterance} rev {l.revision} · {l.state} · {l.adapter}
                {l.flags.length > 0 && ` · flagged: ${l.flags.map(words).join(', ')}`}
              </span>
            </li>
          ))}
        </ol>
      )}
      <Grid>
        <Stat label="Adapter" value={st?.capabilities ? `${st.capabilities.adapter} ${st.capabilities.version}` : null} />
        <Stat label="Into" value={st?.target} />
        <Stat label="State" value={t ? (t.ended ? `ended (${words(t.ended)})` : 'running') : null} />
        <Stat label="Results / final" value={c.results != null ? `${c.results} / ${c.finals}` : null} />
        <Stat label="No translation / withdrawn" value={c.unavailable != null ? `${c.unavailable} / ${c.withdrawals}` : null} />
        <Stat label="Flagged" value={c.flagged} />
        <Stat label="Glossary" value={st ? (st.terminology?.id ?? 'none') : null} />
        <Stat label="Time in the adapter p50" value={c.adapter_ms?.count ? `${c.adapter_ms.p50.toFixed(2)} ms` : null} />
        <Stat label="Config" value={st?.config_fingerprint} />
      </Grid>
      <div className="flex flex-wrap gap-2 pb-4">
        <Button size="md" disabled={!live} onClick={controls.resetTranslation}>
          Reset translation
        </Button>
        <Button size="md" variant="ghost" disabled={!live} onClick={controls.stopTranslation}>
          Stop translation
        </Button>
      </div>
    </Section>
  );
}

function Phase7({ s, controls }: { s: LabState; controls: PhaseControls }) {
  const p = s.phases.pipeline;
  const st = p?.status;
  const c = st?.counters ?? {};
  const live = s.running && p != null && p.stages.some((x) => x.state === 'running');
  const about = (kind: string): Json => st?.stages?.find((x: Json) => x.kind === kind);
  return (
    <Section title="Phase 7 · Realtime pipeline">
      <p className="py-3 text-label text-fg-muted">
        One supervisor runs the stages in order and stops them in order. A reset forgets the current speech and keeps the pipeline; a restart ends this run and starts the next one (a new epoch) without reopening the microphone; the conversation starts afresh, so say again who is speaking. Use Hands-free, so that your hands are free for these buttons.
      </p>
      {!p ? (
        <p className="pb-3 text-body text-fg-subtle">Turn on “Run the stages as one pipeline” and start a test.</p>
      ) : (
        <>
          <table className="w-full py-2 text-left text-label text-fg-muted" aria-label="Pipeline stages">
            <thead className="text-fg-subtle">
              <tr>
                <th className="py-1 pr-3 font-[560]">Stage</th>
                <th className="py-1 pr-3 font-[560]">Needed</th>
                <th className="py-1 pr-3 font-[560]">State</th>
                <th className="py-1 font-[560]">Detail</th>
              </tr>
            </thead>
            <tbody>
              {p.stages.map((x) => (
                <tr key={x.kind}>
                  <td className="py-1 pr-3 text-fg">{x.kind}</td>
                  <td className="py-1 pr-3">{about(x.kind)?.requirement ?? '—'}</td>
                  <td className="py-1 pr-3">{x.state}</td>
                  <td className="py-1">{words(x.detail)}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {p.failed && <p className="pb-2 text-label text-fg-muted">Failed: {p.failed}</p>}
          {p.notes.length > 0 && <p className="pb-2 text-label text-fg-muted">Notes: {p.notes.map(words).join(', ')}</p>}
          {p.stops.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Pipeline ends">
              {p.stops.slice(0, 6).map((x) => (
                <li key={x.epoch}>
                  Epoch {x.epoch} ended ({words(x.reason)}): {x.outcomes.map(([kind, how]) => `${kind} ${words(how)}`).join(', ')}
                </li>
              ))}
            </ul>
          )}
          {p.misses.length > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Missed deadlines">
              {p.misses.slice(0, 6).map((x, i) => (
                <li key={p.misses.length - i}>
                  {x.stage}, utterance {x.utterance}: {x.latencyMs} ms, allowed {x.budgetMs} ms
                </li>
              ))}
            </ul>
          )}
          {(st?.latency?.length ?? 0) > 0 && (
            <ul className="py-2 text-label text-fg-muted" aria-label="Pipeline latency">
              {st.latency.map((x: Json) => (
                <li key={x.metric}>
                  {words(x.metric)}: {x.p50_ms.toFixed(2)} / {x.p95_ms.toFixed(2)} ms (p50 / p95 of {x.count})
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      <Grid>
        <Stat label="Epoch / resets" value={p ? `${p.epoch} / ${p.resetEpoch}` : null} />
        <Stat label="State" value={p?.stops.find((x) => x.epoch === p.epoch) ? 'ended' : words(st?.state) || null} />
        <Stat label="On stop" value={st ? (st.stop_mode === 'drain' ? 'finish first' : 'cancel') : null} />
        <Stat label="Transcript revisions" value={c.transcript_revisions} />
        <Stat label="Outputs from them" value={c.derived_outputs} hint="Semantic and translation results linked to a transcript revision" />
        <Stat label="Late / stale" value={st ? `${c.deadline_misses} / ${c.stale_outputs_rejected}` : null} />
      </Grid>
      <div className="flex flex-wrap gap-2 pb-4">
        <Button size="md" disabled={!live} onClick={controls.resetPipeline}>
          Reset pipeline
        </Button>
        <Button size="md" disabled={!live} onClick={controls.restartPipeline}>
          Restart pipeline
        </Button>
        <Button size="md" variant="danger" disabled={!live} onClick={controls.stopPipeline}>
          Stop pipeline
        </Button>
      </div>
    </Section>
  );
}

function Phase8() {
  return (
    <Section title="Phase 8 · Voice">
      <p className="py-3 text-label text-fg-muted">
        Not connected, so there is nothing to test here. The engine’s voice library is not reachable from its runtime yet, and voice features wait for the owner’s decisions on consent and biometrics. The test tones below use a fixed preset that belongs to nobody.
      </p>
    </Section>
  );
}

const SPEECH_BUTTONS: [string, SpeechControl][] = [
  ['Pause', 'pause'],
  ['Resume', 'resume'],
  ['Skip', 'skip'],
  ['Silence now', 'interrupt'],
  ['Cancel all', 'cancel_all'],
];

function Phase9({ s, connected, controls }: { s: LabState; connected: boolean; controls: PhaseControls }) {
  const v = s.phases.speech;
  const open = connected && v != null && v.ended == null;
  const st = v?.status;
  const c = st?.counters ?? {};
  const [text, setText] = useState('Hello from the engine');
  // What was said last: a correction is a higher revision of the same key.
  const [last, setLast] = useState({ line: 0, revision: 0 });
  const say = (line: number, revision: number, interrupt = false) => {
    setLast({ line, revision });
    controls.say({ text: text.trim(), interrupt, utterance: { key: `line-${line}`, revision } });
  };
  const sayable = open && text.trim().length > 0;
  return (
    <Section title="Phase 9 · Speech output (test tones)">
      <p className="py-3 text-label text-fg-muted">
        You hear test tones, not speech: one short tone per letter, silence for spaces. No speech model is installed. What you test is the delivery: queue, pause, correction, interruption, and sound that travels from the engine to this browser. It needs no microphone and goes on when a test ends. Wear headphones if you use the microphone at the same time, or it will hear the tones.
      </p>
      <div className="flex flex-wrap gap-2 py-3">
        {open ? (
          <Button size="md" onClick={controls.closeSpeech}>
            Close test loudspeaker
          </Button>
        ) : (
          <Button size="md" variant="primary" disabled={!connected} onClick={controls.openSpeech}>
            Open test loudspeaker
          </Button>
        )}
      </div>
      <div className="py-3">
        <label className="block min-w-0">
          <span className="text-label text-fg-subtle">Text to play</span>
          <input value={text} onChange={(e) => setText(e.target.value)} maxLength={500} className={FIELD} aria-label="Text to play" />
        </label>
        <div className="flex flex-wrap gap-2 pt-3">
          <Button size="md" variant="primary" disabled={!sayable} onClick={() => say(last.line + 1, 1)}>
            Speak
          </Button>
          <Button size="md" disabled={!sayable} onClick={() => say(last.line + 1, 1, true)}>
            Interrupt with this
          </Button>
          <Button size="md" disabled={!sayable || last.line === 0} onClick={() => say(last.line, last.revision + 1)}>
            Correct the last text
          </Button>
        </div>
      </div>
      <div className="flex flex-wrap gap-2 py-3">
        {SPEECH_BUTTONS.map(([name, control]) => (
          <Button key={control} size="sm" variant="ghost" disabled={!open} onClick={() => controls.controlSpeech(control)}>
            {name}
          </Button>
        ))}
      </div>
      {v && v.deliveries.length > 0 && (
        <ol className="space-y-1 py-2 text-label text-fg-muted" aria-label="Deliveries">
          {v.deliveries.slice(0, 8).map((d) => (
            <li key={d.id}>
              <span className="font-[600] text-fg">Text {d.n}</span>
              {d.key && ` · ${d.key} rev ${d.revision}`} · {words(d.state)} · {d.playedMs} ms{d.totalMs != null && ` of ${d.totalMs} ms`} played
            </li>
          ))}
        </ol>
      )}
      {v?.rejected && <p className="pb-2 text-label text-fg-muted">Refused: {v.rejected}</p>}
      <Grid>
        <Stat label="Synthesizer" value={v ? `${v.synthesizer}${v.scripted ? ' (tones)' : ''}` : null} />
        <Stat label="State" value={v ? (v.ended ? `closed (${words(v.ended)})` : 'open') : null} />
        <Stat label="Format" value={st?.format ? `${st.format.sample_rate} Hz · ${st.format.channels} ch` : null} />
        <Stat label="Waiting" value={st?.queued?.length} />
        <Stat label="Played to the end" value={c.completed} />
        <Stat label="Interrupted / replaced" value={st ? `${c.interrupted} / ${c.superseded}` : null} />
        <Stat label="Skipped / cancelled" value={st ? `${c.skipped} / ${c.cancelled}` : null} />
        <Stat label="Frames played" value={c.frames_played} hint="Handed to this browser; its own buffer comes on top" />
        <Stat label="Ran dry" value={c.starved_ticks} />
      </Grid>
    </Section>
  );
}

function Catalog({ phases, target, connected, onList }: { phases: PhasesState; target: TargetLanguage; connected: boolean; onList: () => void }) {
  const c = phases.catalog;
  const adapters: [string, Json[]][] = c
    ? [
        ['Phase 5 · meaning', c.semantics],
        ['Phase 6 · translation', c.translators],
        ['Phase 9 · speech', c.synthesizers],
      ]
    : [];
  const phrases: Json[] = (c?.phrases ?? []).filter((p: Json) => p.source === 'en' && p.target === target);
  return (
    <Section title="Devices and adapters (Phases 2, 5, 6, 9)">
      <div className="flex flex-wrap gap-2 py-3">
        <Button size="md" variant="ghost" disabled={!connected} onClick={onList}>
          List devices and adapters
        </Button>
      </div>
      {c && (
        <>
          <ul className="py-3 text-label text-fg-muted" aria-label="Devices and adapters">
            {(c.devices?.devices ?? []).map((d: Json) => (
              <li key={d.id}>
                Phase 2 · {d.supports_input ? 'input' : 'output'}: {d.name}
              </li>
            ))}
            {adapters.flatMap(([phase, list]) =>
              (list ?? []).map((a) => (
                <li key={a.adapter}>
                  {phase}: {a.adapter} {a.version}
                  {a.implementation && ` (${words(a.implementation)})`}
                </li>
              ))
            )}
          </ul>
          <div className="py-3">
            <p className="text-label text-fg-subtle">The phrasebook knows these English sentences in {TARGETS.find((t) => t.value === target)!.label}:</p>
            <ul className="text-label text-fg-muted" aria-label="Phrasebook sentences">
              {phrases.map((p) => (
                <li key={p.text}>{p.text}</li>
              ))}
            </ul>
          </div>
        </>
      )}
    </Section>
  );
}

/** The panels, in phase order. */
export function Phases6to9({ s, options, connected, controls }: { s: LabState; options: PhaseOptions; connected: boolean; controls: PhaseControls }) {
  return (
    <>
      <Phase9 s={s} connected={connected} controls={controls} />
      <Phase8 />
      <Phase7 s={s} controls={controls} />
      <Phase6 s={s} controls={controls} />
      <Catalog phases={s.phases} target={options.translation?.target ?? 'es'} connected={connected} onList={controls.listCatalog} />
    </>
  );
}

function Pick({ label, value, onChange, options, disabled }: { label: string; value: number | null; onChange: (v: number) => void; options: [number, string][]; disabled: boolean }) {
  return (
    <label className="min-w-0">
      <span className="text-label text-fg-subtle">{label}</span>
      <select aria-label={label} value={value ?? ''} disabled={disabled} onChange={(e) => onChange(Number(e.target.value))} className={FIELD}>
        {options.map(([v, name]) => (
          <option key={v} value={v}>
            {name}
          </option>
        ))}
      </select>
    </label>
  );
}

/** Phase 10: correct who said what. Labels are names the user types, not identities. */
export function ConversationCorrections({ s, controls }: { s: LabState; controls: PhaseControls }) {
  const c = s.conversation;
  const live = s.running && c != null && c.ended == null;
  const [name, setName] = useState('');
  const [segmentPick, setSegment] = useState<number | null>(null);
  const [speakerPick, setSpeaker] = useState<number | null>(null);
  const [intoPick, setInto] = useState<number | null>(null);
  const nameOf = (id: number | null) => (id == null ? 'unknown' : (c?.speakers.find((x) => x.id === id)?.label ?? `spk-${id}`));
  const segments = c?.segments ?? [];
  const speakers = (c?.speakers ?? []).filter((x) => x.status === 'active');
  // A pick that is gone falls back to the first one, as the browser shows it.
  const segment = segments.find((x) => x.id === segmentPick) ?? segments[0];
  const speaker = speakers.find((x) => x.id === speakerPick) ?? speakers[0];
  const others = speakers.filter((x) => x !== speaker);
  const into = others.find((x) => x.id === intoPick) ?? others[0];
  const label = name.trim();
  const named = label.length > 0 && [...label].length <= 64;
  const correct = controls.correctConversation;
  const speakerOptions = (list: typeof speakers) => list.map((x): [number, string] => [x.id, nameOf(x.id)]);
  return (
    <Section title="Corrections (Phase 10)">
      <p className="py-3 text-label text-fg-muted">Fix who said what while a test runs. The engine keeps each correction as a new revision. Names are what you type, not identities.</p>
      <div className="grid gap-2 py-3 sm:grid-cols-2">
        <Pick label="Segment" value={segment?.id ?? null} onChange={setSegment} disabled={!live} options={segments.map((g) => [g.id, `#${g.utterance}.${g.part} · ${nameOf(g.speaker)}`])} />
        <label className="min-w-0">
          <span className="text-label text-fg-subtle">Corrected name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} maxLength={64} placeholder="e.g. Carol" className={FIELD} aria-label="Corrected name" />
        </label>
      </div>
      <div className="flex flex-wrap gap-2 py-3">
        <Button size="sm" disabled={!live || !segment || !named} onClick={() => correct({ kind: 'reassign', segment: segment.id, speaker: { kind: 'label', value: label } })}>
          Reassign segment
        </Button>
        <Button size="sm" variant="ghost" disabled={!live || !segment} onClick={() => correct({ kind: 'reassign', segment: segment.id, speaker: { kind: 'unknown' } })}>
          Segment speaker unknown
        </Button>
        <Button size="sm" variant="ghost" disabled={!live || segment?.speaker == null} onClick={() => correct({ kind: 'split', speaker: segment.speaker, segments: [segment.id], label: named ? label : null })}>
          Split segment off
        </Button>
      </div>
      <div className="grid gap-2 py-3 sm:grid-cols-2">
        <Pick label="Speaker" value={speaker?.id ?? null} onChange={setSpeaker} disabled={!live} options={speakerOptions(speakers)} />
        <Pick label="Merge into" value={into?.id ?? null} onChange={setInto} disabled={!live} options={speakerOptions(others)} />
      </div>
      <div className="flex flex-wrap gap-2 py-3">
        <Button size="sm" disabled={!live || !speaker || !named} onClick={() => correct({ kind: 'relabel', speaker: speaker.id, label })}>
          Rename speaker
        </Button>
        <Button size="sm" disabled={!live || !speaker || !into} onClick={() => correct({ kind: 'merge', from: speaker.id, into: into.id })}>
          Merge speakers
        </Button>
        <Button size="sm" variant="ghost" disabled={!live || !speaker} onClick={() => correct({ kind: 'retire', speaker: speaker.id })}>
          Retire speaker
        </Button>
        <Button size="sm" variant="danger" disabled={!live} onClick={controls.resetConversation}>
          Start the conversation afresh
        </Button>
      </div>
    </Section>
  );
}
