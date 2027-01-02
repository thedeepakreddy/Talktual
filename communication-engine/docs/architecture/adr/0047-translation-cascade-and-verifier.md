# ADR-0047 — Translation cascade and router; protected-item verifier (lean subset, L1)

Status: Accepted (lean launch, step L1) · Date: 2027-01-02 · Approval: the
owner chose the lean launch (Option B, `docs/platform/13-lean-launch.md`)
and approved the L0 shortlist and its downloads for L1/L2 testing (D-26).
Nothing here is deployed; production stays on the current path until L3
and the owner's test.

This ADR records the **L1 subset** of plan `docs/platform/03-engine-layers.md`
(L5 protection, L6 translation). What the full plan has that L1 does not
is listed under *Not done*.

## Decision

### Own translator (`talktual.own`, crate `adapters/ce-own-models`)
* **Models**: OPUS-MT (Marian) directions from Helsinki-NLP, Apache-2.0,
  fetched by `scripts/fetch-own-models.sh` at pinned revisions with
  sha256 checks (a mismatch deletes the file and stops). Licences and
  credits are written to the catalogue `own-models.json`. Models are never
  committed.
* **Runtime**: pure Rust on CPU — candle 0.9 for the network, an own
  SentencePiece (unigram) tokenizer, and a reader for the older `.pth`
  weight files. No Python, no native translation library.
* **Input as in training** (since L2): punctuation is normalized the way
  the OPUS-MT training data was (Moses): typographic quotes to `"` and
  `'`, dashes to `-`, the ellipsis to `...`, no-break and thin spaces to
  spaces. Without it a Polish sentence starting with „ came back empty and
  Dutch ‘…’ gained invented words (L2.1). Weight files that store tied
  embeddings once and name the others in their metadata (the current
  Hugging Face export, e.g. `opus-mt-fr-en`) load through those aliases.
* **Pivot**: a pair without its own direction runs through English when
  both `source → en` and `en → target` are installed (two passes; the
  English text in between is never shown).
* **Limits**: at most 2,000 characters and 32 sentences per request,
  translated one sentence at a time. A sentence over 256 tokens is an
  error, never cut short. Loaded directions sit in a bounded cache (8,
  least recently used first out); streams on one direction take turns.
* **Time** (since L2): a request never blocks past its stream's budget,
  the sooner of `deadline_ms` and the engine's `stall_timeout_ms`. It
  waits for its direction's turn, or for a first load, half of the
  budget at most; a first load runs in the background (one at a time) and
  serves later requests. No sentence starts after four fifths of the
  budget. Past those limits it answers "not in time", an error of
  category `Timeout`, which the engine reports as that phrase's
  `untranslated` (`timeout`) without counting it as a failing adapter
  (`ce-translate`, see `TranslationAdapter::translate`). Before this, a
  wait behind a busy direction or a slow first load could pass the stall
  limit: the engine then gave up on the person's translation stream, and
  the bridge said nothing (found by the L2 load measurement,
  `docs/phases/evidence/lean-l2/`).
* **A stopped stream is said** (since L2): when the engine gives up on a
  text session's translation (`TranslationEvent::Failed`), the bridge
  sends a fatal `error` with the engine's code and `end`; the app's link
  then reconnects.

### Router (`talktual.default`, bridge `src/own.rs`)
* The app asks for `talktual.default`, not for a fixed adapter.
* The own translator goes first. The server's translation
  (`talktual.services`) is an **explicit fallback**, used only for a pair
  the own models do not cover, and only when the bridge runs with
  `--services` and the session allows remote processing.
* Otherwise the phrase is reported `untranslated`. The app shows it as
  untranslated and never makes up a translation.
* In the deployment (`deploy/engine/start.sh`), `ENGINE_SERVICES=auto`
  turns the services on only when no own models are installed.

### Verifier (numbers)
* The engine's fidelity check (`ce-translate` `fidelity::numbers_missing`)
  requires every digit run of the source to appear in the translation,
  with its digits in the same order.
  * The marks between digits may follow the target's conventions: `,`
    `.` and `:` count as one mark, and spaces inside a number are ignored.
    So "25,50" → "25.50", "1500" → "1 500" and "14:35" → "14.35" pass.
  * A number grouped in thousands ("1,000,000", "1.500": 1–3 digits, then
    groups of exactly 3) may also change or lose its grouping marks
    ("1 000 000", "1500"). A decimal may not lose its mark ("3.14" →
    "314" and "1,5" → "15" fail).
  * A changed digit ("7:30" → "1:30") fails.
  * A failure sets `UncertaintyFlag::NumberMismatch`.
* The bridge forwards it on the `translated` message as
  `check: ["number_mismatch"]`; `protected_span_lost` is forwarded the
  same way.
* The app marks the caption "Check the numbers — the translation may have
  changed one" for both people (the flag travels on the peer `segment`
  message), in calls and in AIR. The words are still shown and spoken:
  the flag warns the reader and never corrects or hides the text.

### Names
* The app's communication intelligence (Phase 5, when on) replaces
  protected names with `QX<n>Q` tokens before translation and restores
  them after. A lost or duplicated token gives one context-free retry.
* OPUS-MT keeps the tokens in the en→hu and de→en samples tried in L1
  (evidence `docs/phases/evidence/lean-l1/`).

## Not done (L1)
* **Placeholders for numbers, money, dates, phone numbers, emails, URLs**,
  and their conversion to the target locale's format (plan 03 §5.1). The
  own adapter does not claim placeholders (`placeholders: false`), so the
  model sees these items as written.
* **"Exactly once"**: the check is that each number is present, not that
  it is present exactly once. It matches substrings, so a number found
  inside a longer one counts as present ("12" in "2012"), and digits
  separated by spaces in the translation merge ("1 2 3" matches "123").
* **Next tier on mismatch**: the lean launch has no second translation
  tier for covered pairs, so a mismatch is marked, not retried.
* **Numbers written in words** ("seven") and non-ASCII digits
  (Arabic-Indic, Devanagari and others) are not checked. A number the
  translation rightly writes with a word is a false alarm: OPUS-MT gave
  "1,000,000 people" as "1 millió ember", which is marked "check the
  numbers".
* **Which tier per language**: measured in L2 against today's free
  default. A language keeps its current path until its own model passes.

## Consequences
* Translation can run with no paid or remote service. Its quality per
  language is not yet measured (L2).
* A changed number no longer reaches the listener unmarked, provided the
  translation ran through the engine. The direct path (used only when the
  engine is unreachable) has no verifier.
* Making the check tolerant of number formats affects every translator the
  engine runs, including the services. Reformatted numbers are no longer
  flagged as false alarms; changed digits still are.
* Older app versions ignore the new `check` field and the new
  `checkNumbers` peer field.
