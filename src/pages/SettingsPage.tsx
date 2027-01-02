import { useEffect, useRef, useState } from 'react';
import { Play, Square } from '../components/icons';
import type { Language } from '../types';
import { Page } from '../components/shell/AppShell';
import { Button, Row, Section, Segmented, Switch } from '../components/ui';
import { LanguagePicker } from '../components/LanguagePicker';
import { ConsentSheet } from '../components/ConsentSheet';
import { CreditsSheet } from '../components/CreditsSheet';
import { getThemePref, setThemePref, type ThemePref } from '../theme';
import { getModePref, getVoicePrefs, setModePref, setVoicePrefs, type VoicePrefs } from '../app/prefs';
import { ambientConsentKey, ambientDisclosure } from '../ambient/disclosure';
import { clearTranslationCache, getCapabilities } from '../lib/translate';
import { playbackController } from '../lib/textToSpeech';
import { micPermission, unlockAudio } from '../lib/audio';
import { ASR_ENGINE } from '../lib/config';
import { engineLink, type EngineState } from '../lib/engineLink';
import type { Disclosure } from '../engine/privacy';

/** Microphone permissions given on this device: AIR's and the call recognizers'. */
/** What the Communication Engine on the server is doing for this page. */
const ENGINE_STATUS: Record<EngineState, string> = {
  off: 'Translation and voice go through the Communication Engine on the server when cloud processing is on.',
  connecting: 'Connecting to the Communication Engine…',
  connected: 'Translation and voice run through the Communication Engine on the server.',
  unavailable: 'The Communication Engine is not reachable right now: translation and voice use the server directly.',
};

const PERMISSION_KEYS = [ambientConsentKey('browser-speech'), 'talktual.consent.v1.browser-speech', 'talktual.consent.v1.server-stt', 'talktual.consent.v1.ce-local'];
const read = (k: string) => {
  try {
    return localStorage.getItem(k) === 'granted';
  } catch {
    return false;
  }
};
const forget = (keys: string[]) => {
  try {
    keys.forEach((k) => localStorage.removeItem(k));
  } catch {
    /* nothing stored */
  }
};

const VOLUMES = { quiet: 0.4, medium: 0.7, full: 1 } as const;
type VolumeKey = keyof typeof VOLUMES;
const volumeKey = (v: number): VolumeKey => (v <= 0.5 ? 'quiet' : v < 0.9 ? 'medium' : 'full');

const SAMPLE: Record<string, string> = {
  en: 'This is how translations will sound.',
  es: 'Así sonarán las traducciones.',
  fr: 'Voici comment les traductions sonneront.',
  de: 'So werden Übersetzungen klingen.',
  it: 'Ecco come suoneranno le traduzioni.',
  pt: 'É assim que as traduções vão soar.',
  hu: 'Így fognak hangzani a fordítások.',
  nl: 'Zo zullen vertalingen klinken.',
  pl: 'Tak będą brzmieć tłumaczenia.',
  ru: 'Так будут звучать переводы.',
  uk: 'Так звучатимуть переклади.',
  tr: 'Çeviriler böyle duyulacak.',
  ar: 'هكذا ستبدو الترجمات عند سماعها.',
  fa: 'ترجمه‌ها این‌گونه شنیده می‌شوند.',
  he: 'כך יישמעו התרגומים.',
  hi: 'अनुवाद ऐसे सुनाई देंगे।',
  te: 'అనువాదాలు ఇలా వినిపిస్తాయి.',
  ta: 'மொழிபெயர்ப்புகள் இப்படித்தான் ஒலிக்கும்.',
  ja: '翻訳はこのように聞こえます。',
  ko: '번역은 이렇게 들립니다.',
  zh: '翻译听起来会是这样的。',
  id: 'Beginilah terjemahan akan terdengar.',
  vi: 'Bản dịch sẽ nghe như thế này.',
  th: 'คำแปลจะฟังดูแบบนี้',
  sv: 'Så här kommer översättningarna att låta.',
  da: 'Sådan kommer oversættelserne til at lyde.',
  no: 'Slik vil oversettelsene høres ut.',
  fi: 'Tältä käännökset kuulostavat.',
  cs: 'Takto budou překlady znít.',
  el: 'Έτσι θα ακούγονται οι μεταφράσεις.',
  ro: 'Așa vor suna traducerile.',
};

/** Settings, organized by task. Every status shown is read live, not assumed. */
export function SettingsPage({ language, onLanguageChange }: { language: Language; onLanguageChange: (l: Language) => void }) {
  const [theme, setTheme] = useState<ThemePref>(() => getThemePref());
  const [onDevice, setOnDevice] = useState(() => getModePref() === 'local-only');
  const [voice, setVoice] = useState<VoicePrefs>(() => getVoicePrefs());
  const [picker, setPicker] = useState(false);
  const [credits, setCredits] = useState(false);
  const [permission, setPermission] = useState(() => PERMISSION_KEYS.some(read));
  const [mic, setMic] = useState<string>('…');
  const [disclosure, setDisclosure] = useState<Disclosure | null>(null);
  const [cleared, setCleared] = useState(false);
  const [translator, setTranslator] = useState<string | null>(null);
  const [serverTts, setServerTts] = useState(false);
  const [engineOffered, setEngineOffered] = useState(false);
  const [engine, setEngine] = useState<EngineState>(() => engineLink().current);
  const [sample, setSample] = useState<'idle' | 'playing'>('idle');
  const sampleId = useRef<string | null>(null);

  useEffect(() => {
    micPermission()
      .then((p) => setMic(p === 'granted' ? 'Allowed' : p === 'denied' ? 'Blocked — change it in your browser’s site settings' : p === 'prompt' ? 'Asked when you first listen' : 'Unknown in this browser'))
      .catch(() => setMic('Unknown in this browser'));
    getCapabilities()
      .then((c) => {
        setTranslator(c.translator);
        setServerTts(c.tts);
        setEngineOffered(c.engine === true);
      })
      .catch(() => {});
    const offEngine = engineLink().onState(setEngine);
    const pc = playbackController();
    const off = pc.onStatus((id, status) => {
      if (id !== sampleId.current) return;
      if (status === 'started') setSample('playing');
      else if (status === 'ended' || status === 'cancelled' || status === 'dropped' || status === 'failed') setSample('idle');
    });
    return () => {
      off();
      offEngine();
      if (sampleId.current) pc.cancelAll();
    };
  }, []);

  const updateVoice = (p: VoicePrefs) => {
    setVoice(p);
    setVoicePrefs(p);
  };

  const playSample = () => {
    const pc = playbackController();
    if (sample === 'playing') {
      pc.cancelAll();
      return;
    }
    void unlockAudio();
    const id = `voice-sample-${Date.now()}`;
    sampleId.current = id;
    setSample('playing');
    pc.enqueue({
      segmentId: id,
      text: SAMPLE[language.code] ?? SAMPLE.en,
      lang: SAMPLE[language.code] ? language.bcp47 : 'en-US',
      volume: voice.volume,
      ttsRoute: () => (onDevice ? 'device-only' : 'cloud-first'),
    });
  };

  return (
    <Page eyebrow="Preferences" title="Settings" description="Your language, how translations sound, and your privacy.">
      <Section title="Language">
        <Row label="Your language" value={`${language.flag} ${language.native}`} onClick={() => setPicker(true)} ariaLabel={`Your language: ${language.native}. Change`} />
      </Section>

      <Section title="Spoken translations">
        <Switch label="Speak AIR translations" description="Off: AIR shows translations on screen only." checked={voice.speak} onChange={(v) => updateVoice({ ...voice, speak: v })} />
        <div className="py-3">
          <Segmented<VolumeKey>
            label="Volume"
            value={volumeKey(voice.volume)}
            onChange={(k) => updateVoice({ ...voice, volume: VOLUMES[k] })}
            options={[
              { value: 'quiet', label: 'Quiet' },
              { value: 'medium', label: 'Medium' },
              { value: 'full', label: 'Full' },
            ]}
          />
        </div>
        <div className="flex min-h-12 items-center justify-between gap-4 py-2.5">
          <span className="text-body-lg font-[520]">Hear a sample</span>
          <Button size="sm" variant="tertiary" onClick={playSample} icon={sample === 'playing' ? <Square className="h-4 w-4" /> : <Play className="h-4 w-4" />}>
            {sample === 'playing' ? 'Stop' : 'Play'}
          </Button>
        </div>
      </Section>

      <Section title="Appearance">
        <div className="py-3">
          <Segmented<ThemePref>
            label="Theme"
            value={theme}
            onChange={(t) => {
              setTheme(t);
              setThemePref(t);
            }}
            options={[
              { value: 'system', label: 'System' },
              { value: 'light', label: 'Light' },
              { value: 'dark', label: 'Dark' },
            ]}
          />
        </div>
      </Section>

      <Section title="Privacy">
        <div className="flex min-h-12 items-center justify-between gap-4 py-2.5">
          <span className="text-body-lg font-[520]">Microphone</span>
          <span className="text-right text-label text-fg-muted" data-testid="mic-permission">
            {mic}
          </span>
        </div>
        <Switch
          label="On-device only"
          description={
            onDevice
              ? 'Nothing is sent to recognition, translation or voice services. What this device can’t do on its own is unavailable — never silently sent to the cloud.'
              : 'Speech and text go to recognition, translation and voice services while you use them.'
          }
          checked={onDevice}
          onChange={(v) => {
            setOnDevice(v);
            setModePref(v ? 'local-only' : 'cloud');
            clearTranslationCache();
          }}
        />
        {permission && (
          <div className="flex min-h-12 items-center justify-between gap-4 py-2.5">
            <div>
              <p className="text-body-lg font-[520]">Listening permission</p>
              <p className="text-label text-fg-muted">Given on this device</p>
            </div>
            <Button
              size="sm"
              variant="tertiary"
              onClick={() => {
                forget(PERMISSION_KEYS);
                setPermission(false);
              }}
            >
              Forget
            </Button>
          </div>
        )}
        <Row label="What AIR captures and where it goes" onClick={() => setDisclosure(ambientDisclosure(translator, onDevice ? 'local-only' : 'cloud', serverTts))} />
        <div className="py-3">
          <p className="text-body-lg font-[520]">What Talktual keeps</p>
          <p className="mt-1 text-label text-fg-muted">
            No audio, ever. Text stays on screen until you clear it or leave and is never saved. The server holds translated text for about two minutes to avoid repeat requests, then drops it.
          </p>
          <Button
            size="sm"
            variant="ghost"
            className="-ml-3 mt-2 text-danger"
            onClick={() => {
              clearTranslationCache();
              setCleared(true);
            }}
          >
            {cleared ? 'Cleared from this device' : 'Clear cached translations'}
          </Button>
        </div>
      </Section>

      {ASR_ENGINE === 'ce' && (
        <Section title="Communication Engine">
          <Row
            label="Engine Lab"
            value="Speech by the engine on this computer"
            onClick={() => {
              window.location.hash = '#/engine';
            }}
            ariaLabel="Open the Communication Engine lab"
          />
        </Section>
      )}

      <Section title="About">
        {engineOffered && (
          <p className="py-3 text-label text-fg-muted" data-testid="engine-status">
            {ENGINE_STATUS[engine]}
          </p>
        )}
        <Row label="Credits and licences" onClick={() => setCredits(true)} ariaLabel="Show the credits and licences of the models and voices" />
        <p className="py-3 text-label text-fg-muted">Talktual by AskDeepakAI. AIR listens to people near you: use it where listening is appropriate.</p>
      </Section>

      <CreditsSheet open={credits} onClose={() => setCredits(false)} />
      <LanguagePicker open={picker} title="Your language" selected={language} onSelect={onLanguageChange} onClose={() => setPicker(false)} />
      <ConsentSheet open={disclosure !== null} disclosure={disclosure} granted onAllow={() => setDisclosure(null)} onDecline={() => setDisclosure(null)} />
    </Page>
  );
}
