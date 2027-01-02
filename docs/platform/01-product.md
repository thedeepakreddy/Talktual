# 01 · Product

## 1. Who it is for

| Segment | Example moment | What matters most |
|---|---|---|
| Travellers | Taxi, hotel, pharmacy, restaurant in Budapest | Start in seconds, works on weak data, prices and addresses exact |
| Residents and immigrants | Doctor, school, landlord, government office | Accuracy, politeness level, trust, privacy |
| People talking at a distance | Family abroad, friends, dating | Natural voice that sounds like the person, low delay |
| Deaf and hard-of-hearing people | Any conversation | Fast, large, accurate captions |
| Businesses | Customer service, sales calls, clinics, hotels | Reliability, glossaries, integrations, invoices |
| Events | Conferences, churches, universities, tours | One speaker, thousands of listeners, each in their own language |
| Developers | Apps, devices, call centres | Stable API, SDKs, clear pricing, latency guarantees |

Design targets that follow from "8 billion people":
- works on a 4-year-old mid-range Android phone and on 3G-quality networks;
- usable without reading much (icons, voice, large text); usable by the
  elderly and by first-time smartphone users;
- the other person never needs an account or an install to take part.

## 2. Modes

| Mode | What happens | Core or secondary |
|---|---|---|
| **Talk** (remote, device to device) | Each person speaks their language on their own phone; the other hears the translation in a voice shaped like the speaker's, plus captions | **Core** (O-07) |
| **Face to face** (same device) | One phone on the table, split screen facing both people; the app detects who is speaking by language and translates both ways; optional speaker output | Core for travel (O-08) |
| **Nearby** (two phones, same place) | Like Talk, but started by scanning a QR code or tapping phones; each person listens on their own phone or earbuds | Core for travel |
| **AIR** | Your phone listens to the room; every language around you becomes yours, each speaker with a different voice | Core (O-13) |
| **Lens** | Camera on a sign, menu or form; translated text overlays it in place | Secondary (O-12) |
| **Conference** | One speaker (or a panel), any number of listeners joining by QR; each hears or reads their own language | Business (O-11) |
| **Type** | Typed messages, translated, inside any conversation | Secondary |
| **Phrasebook and offline** | Essential phrases and basic translation with no connection | Safety net |

## 3. The experience, step by step

### 3.1 First run (target: under 60 seconds, skippable)

1. Open the app. One screen: "Talk to anyone in their language." Button:
   **Start**.
2. Sign in with Apple, Google, a passkey or an email link. No password
   to invent. (Guests can skip and do everything except keep a voice.)
3. **Your language** is pre-filled from the phone's settings and shown as a
   sentence in that language: "You speak Hungarian. Right?" Tap to confirm
   or change. Additional languages optional.
4. **Your voice (20 seconds).** "Read this sentence so people hear a voice
   like yours." One random sentence in the user's language, read live. The
   app measures voice type (pitch, range, pace, voice size, brightness) on
   the device and keeps **only those numbers**. Plain consent text, one tap.
   Skippable: a default voice is used until they do it.
5. Done. The home screen has one big button.

### 3.2 Starting a conversation (target: under 5 seconds to first words)

- **Remote:** tap a contact or share a link (WhatsApp, SMS, email). The
  other person taps the link; it opens in the browser instantly (no
  install, no account), asks for the microphone once, and they are in.
  Their language comes from their browser or phone settings and is
  confirmed by what they say.
- **Nearby:** tap **Talk**; a QR code appears. The other person points
  their camera at it. Same instant-join page. NFC tap on phones that support
  it.
- **Face to face:** tap **Face to face**; the screen splits. Nobody selects a
  language: the first words decide, and each side can correct with one tap.

Never needed before talking: choosing your language (account), choosing
theirs (detected), pressing a mode button for direction (detected), reading
instructions.

### 3.3 During a conversation

- **Hands-free by default** with earbuds or in quiet places; press-to-talk
  suggested automatically when the room is loud (the engine measures noise).
- The speaker sees their own words appear as they talk (instant feedback
  that the app hears them), then a small tick when the other side received
  the translation.
- The listener hears the translation about a second after each sentence and
  sees it as captions. Captions are large, high-contrast, and scroll calmly.
- **Numbers, prices, times and addresses** are highlighted in both
  languages ("€25.50 · 25,50 €") so both people can check them at a glance.
- **Fix in one tap:** tap a misheard word to correct it (the fix is
  re-translated and sent with a small "corrected" mark); tap a caption to
  replay it; shake or tap "Say again" to ask the other side to repeat.
- **Confidence:** when the engine is unsure (noisy audio, rare words, a
  possible mistake in a number), the caption shows a gentle "check this"
  mark instead of pretending. In medical mode this becomes a confirm step.
- **Politeness** follows the situation (strangers and shops: formal; friends:
  informal) and can be switched with one tap. Hungarian "Ön/te", German
  "Sie/du", Japanese politeness levels, etc.
- **Mixed languages:** if someone switches language mid-conversation, or
  mixes two in one sentence, the engine follows per sentence.

### 3.4 After a conversation

- Nothing is kept by default. If the user turned on **history**, a
  transcript stays **on their device** (encrypted), searchable, deletable.
- Optional one-tap feedback ("was this translation good?") that feeds the
  quality programme only with explicit opt-in.

### 3.5 AIR

1. Tap **AIR**. First time: a short notice that it listens to people near
   you, does not record, and that you should respect their privacy.
2. Everything said around you appears in your language, grouped by speaker,
   each speaker with a colour and (if voice output is on) a distinct voice.
3. Languages are detected per sentence; several at once is normal.
4. With earbuds, translations play privately; without them, captions only
   by default (so the phone does not talk over people).

### 3.6 Lens

1. Tap **Lens**, point the camera. Text is read on the device where
   possible; the translation is drawn over the original in place, keeping
   layout (menus, signs, forms).
2. Tap any line to hear it, copy it, or ask "what is this dish?" (the
   meaning layer explains, not only translates).
3. Works offline for supported scripts with downloaded language packs.

### 3.7 Conference (listener side)

Scan the QR code on the screen or badge; choose nothing (your language is
detected from your phone); listen through earbuds or read captions. Joining
takes one scan.

## 4. Accounts and identity

- **Account** holds: languages (primary, others, proficiency), voice type
  numbers (optional), preferences (politeness default, voice output on/off,
  caption size), devices, subscription, and, for business users, the
  organisation.
- **Guests** can join any conversation with no account. Their language
  comes from the device; their voice uses a default voice of their language
  shaped by a quick on-the-fly estimate of their voice type (numbers not
  stored).
- **Several devices:** the account syncs settings and voice type numbers
  across devices.
- **Children:** minimum age follows the law of the user's country (16 by
  default in the EU unless a member state sets lower; 13 in the US with
  COPPA rules). Under that age: no account, guest use only, no voice
  profile (decision D-17).

## 5. Accessibility (designed in, not added later)

- Captions-only mode for deaf and hard-of-hearing users, with speaker
  colours and large type; vibration cues for new messages.
- Full screen-reader support (VoiceOver, TalkBack, web ARIA), all actions
  reachable without sight; spoken confirmations.
- Simple mode: one button, larger text, fewer words, for elderly users and
  first-time smartphone users.
- Dynamic type, high contrast, reduced motion, colour-blind-safe palette.
- Meets WCAG 2.2 AA and the European Accessibility Act (applies to consumer
  apps and e-commerce in the EU since June 2025).

## 6. Localisation of the app itself

- Every screen, message and help page is translated into every supported
  language, reviewed by native speakers, right-to-left layouts for Arabic,
  Hebrew and Persian.
- Strings live in one catalogue (ICU MessageFormat), shared by web and
  native apps through the Rust core.
- Numbers, currencies, dates and units are formatted per locale everywhere.

## 7. Languages

| Tier | Languages | Target |
|---|---|---|
| Tier 1 | Today's 31: en es de fa hu fr it pt hi te ta ja ko zh ar ru nl pl tr uk he id vi th sv da no fi cs el ro | Full quality: voice, captions, Lens, offline pack |
| Tier 2 | The next ~70 by speaker population and traveller demand (for example bn ur pa mr gu kn ml sw am ha yo ig zu ms fil my km lo ne si hr sr bg sk sl lt lv et ca eu gl is ga cy sq mk bs az kk uz ky tg mn ka hy ps ku) | Captions and voice where a voice exists; quality measured per language before launch |
| Tier 3 | The long tail (hundreds) | Text translation and captions first; voices added as data allows |

Coverage per language and per layer is measured, published in the app
("Voice: yes · Offline: no"), and never claimed before it passes the quality
gate in [10 §6](10-engineering-operations.md).

## 8. Business products (summary; detail in 09)

- **Talktual for Business:** team accounts, admin console, shared
  glossaries, single sign-on, invoices, data residency, service levels.
- **Talktual Live:** conferences and events (one to many).
- **Talktual Voice for contact centres:** phone lines and support chat.
- **Talktual Meetings:** Zoom, Microsoft Teams and Google Meet.
- **Talktual API and SDKs:** streaming speech translation, text
  translation, captions, Lens, for developers.

## 9. What the product will not do

- Clone or imitate a specific person's voice (decided; O-03).
- Identify who someone is by their voice. AIR tells speakers apart only
  within one session, forgets it when AIR stops, and only if the owner
  approves that feature (D-09).
- Store conversations by default.
- Claim a translation is certain when it is not.
