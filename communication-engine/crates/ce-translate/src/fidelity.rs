//! Terminology matching, protected spans and fidelity checks.
//!
//! * **Term matching** is whole-word (a term never matches inside another
//!   word: "room" does not match "roommate"), case-insensitive unless the
//!   term says otherwise, longest match first, non-overlapping. This is the
//!   guard against harmful over-application.
//! * **Protected spans** (digit sequences and `do_not_translate` terms) are
//!   replaced by `⟦n⟧` placeholders only for adapters that declare
//!   `placeholders`; they are restored after translation. A lost
//!   placeholder is reported (`protected_span_lost`), never guessed back in.
//! * **Fidelity checks** never edit the output; they raise uncertainty
//!   flags: a source digit sequence missing from the output
//!   (`number_mismatch`), a source term whose target term is missing
//!   (`term_missing`).
//!
//! Inflection is not handled: a term matches its listed form only (an
//! inflected target form will be flagged `term_missing`; documented
//! limitation).

use ce_core::translation::{Term, TermKind};

/// A match of a term in text, in byte offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermMatch {
    /// Byte start.
    pub start: usize,
    /// Byte end.
    pub end: usize,
    /// Index into the term list.
    pub term: usize,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '\'' || c == '-'
}

fn boundary_before(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_none_or(|c| !is_word_char(c))
}

fn boundary_after(text: &str, at: usize) -> bool {
    text[at..].chars().next().is_none_or(|c| !is_word_char(c))
}

/// Find whole-word, non-overlapping term matches (longest first).
pub fn find_terms(text: &str, terms: &[Term]) -> Vec<TermMatch> {
    let lower = text.to_lowercase();
    // Lowercasing can change byte lengths for some scripts; fall back to
    // case-sensitive matching there rather than mis-mapping offsets.
    let same_len = lower.len() == text.len();
    let mut order: Vec<usize> = (0..terms.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(terms[i].source.trim().chars().count()));
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let mut out = Vec::new();
    for i in order {
        let t = &terms[i];
        let needle_raw = t.source.trim();
        if needle_raw.is_empty() {
            continue;
        }
        let (hay, needle) = if t.case_sensitive || !same_len {
            (text, needle_raw.to_string())
        } else {
            (lower.as_str(), needle_raw.to_lowercase())
        };
        let mut from = 0;
        while let Some(pos) = hay[from..].find(&needle) {
            let s = from + pos;
            let e = s + needle.len();
            from = s + needle.len().max(1);
            if !boundary_before(text, s) || !boundary_after(text, e) {
                continue;
            }
            if taken.iter().any(|(a, b)| s < *b && *a < e) {
                continue;
            }
            taken.push((s, e));
            out.push(TermMatch {
                start: s,
                end: e,
                term: i,
            });
        }
    }
    out.sort_by_key(|m| m.start);
    out
}

/// Digit sequences (with internal `.`/`,`/`:` separators) in text.
pub fn digit_runs(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let s = i;
            while i < b.len()
                && (b[i].is_ascii_digit()
                    || (matches!(b[i], b'.' | b',' | b':')
                        && i + 1 < b.len()
                        && b[i + 1].is_ascii_digit()))
            {
                i += 1;
            }
            out.push((s, i));
        } else {
            i += 1;
        }
    }
    out
}

/// The placeholder for span `n`.
pub fn placeholder(n: usize) -> String {
    format!("⟦{n}⟧")
}

/// Text with protected spans replaced by placeholders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Protected {
    /// Masked text.
    pub text: String,
    /// Original span texts, by placeholder number.
    pub spans: Vec<String>,
    /// How many were `do_not_translate` terms.
    pub terms: u32,
}

/// Replace digit runs and `do_not_translate` term matches by placeholders.
pub fn protect(text: &str, terms: &[Term]) -> Protected {
    let mut ranges: Vec<(usize, usize, bool)> = find_terms(text, terms)
        .into_iter()
        .filter(|m| terms[m.term].kind == TermKind::DoNotTranslate)
        .map(|m| (m.start, m.end, true))
        .collect();
    for (s, e) in digit_runs(text) {
        if !ranges.iter().any(|(a, b, _)| s < *b && *a < e) {
            ranges.push((s, e, false));
        }
    }
    ranges.sort_by_key(|r| r.0);
    let mut out = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let mut last = 0;
    let mut n_terms = 0;
    for (s, e, is_term) in ranges {
        out.push_str(&text[last..s]);
        out.push_str(&placeholder(spans.len()));
        spans.push(text[s..e].to_string());
        n_terms += u32::from(is_term);
        last = e;
    }
    out.push_str(&text[last..]);
    Protected {
        text: out,
        spans,
        terms: n_terms,
    }
}

/// Result of restoring placeholders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    /// Text with placeholders restored.
    pub text: String,
    /// Some placeholder was missing or duplicated.
    pub lost: bool,
    /// The output contains a placeholder that was never issued (malformed).
    pub foreign: bool,
}

/// Restore placeholders. Each must appear exactly once.
pub fn restore(output: &str, spans: &[String]) -> Restored {
    let mut text = output.to_string();
    let mut lost = false;
    for (n, s) in spans.iter().enumerate() {
        let p = placeholder(n);
        let count = text.matches(&p).count();
        if count != 1 {
            lost = true;
        }
        text = text.replace(&p, s);
    }
    let foreign = text.contains('⟦') || text.contains('⟧');
    Restored {
        text,
        lost,
        foreign,
    }
}

/// Source digit runs missing from the output. The digits must stay in
/// order; the marks between them may follow the target's conventions:
/// `,` `.` and `:` count as one mark ("25,50" → "25.50", "14:35" →
/// "14.35") and spaces inside a number are ignored ("1500" → "1 500").
/// A source number grouped in thousands ("1,000,000", "1.500") may also
/// lose or change its grouping marks ("1 000 000", "1500"). A number
/// found inside a longer one counts as present (substring match).
pub fn numbers_missing(source: &str, output: &str) -> bool {
    let marked = number_form(output, true);
    let bare = number_form(output, false);
    digit_runs(source).into_iter().any(|(s, e)| {
        let n = &source[s..e];
        !(marked.contains(&number_form(n, true))
            || (thousands_grouped(n) && bare.contains(&number_form(n, false))))
    })
}

/// `text` with the marks between digits (`,` `.` `:`) written `.` (or
/// dropped, without `keep_marks`), and spaces between digits (including
/// no-break and thin spaces) dropped.
fn number_form(text: &str, keep_marks: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut last_digit = false;
    for (i, &c) in chars.iter().enumerate() {
        let next_digit = chars.get(i + 1).is_some_and(char::is_ascii_digit);
        let between = last_digit && next_digit;
        if between && matches!(c, ',' | '.' | ':') {
            if keep_marks {
                out.push('.');
            }
            continue;
        }
        if between && matches!(c, ' ' | '\u{a0}' | '\u{2009}' | '\u{202f}') {
            continue;
        }
        out.push(c);
        last_digit = c.is_ascii_digit();
    }
    out
}

/// A digit run that reads as thousands grouping: one kind of mark (`,` or
/// `.`), 1–3 digits before the first, exactly 3 after each.
fn thousands_grouped(run: &str) -> bool {
    let Some(i) = run.find([',', '.']) else {
        return false;
    };
    let mark = char::from(run.as_bytes()[i]);
    let mut groups = run.split(mark);
    let first = groups.next().unwrap_or("");
    (1..=3).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_digit())
        && groups.all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
}

/// Source `translate` terms whose target term is absent from the output
/// (case-insensitive, whole word).
pub fn terms_missing(source: &str, output: &str, terms: &[Term]) -> (u32, bool) {
    let found = find_terms(source, terms);
    let mut applied = 0;
    let mut missing = false;
    for m in &found {
        let t = &terms[m.term];
        if t.kind != TermKind::Translate {
            continue;
        }
        applied += 1;
        let target = Term {
            source: t.target.clone(),
            target: String::new(),
            kind: TermKind::Translate,
            case_sensitive: false,
        };
        if find_terms(output, std::slice::from_ref(&target)).is_empty() {
            missing = true;
        }
    }
    (applied, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(s: &str, t: &str, kind: TermKind) -> Term {
        Term {
            source: s.into(),
            target: t.into(),
            kind,
            case_sensitive: false,
        }
    }

    #[test]
    fn whole_word_longest_first_matching_never_overapplies() {
        let terms = vec![
            term("room", "habitación", TermKind::Translate),
            term(
                "room service",
                "servicio de habitaciones",
                TermKind::Translate,
            ),
        ];
        let m = find_terms("Room service for my roommate's room, please", &terms);
        let words: Vec<_> = m.iter().map(|x| (x.term, x.start)).collect();
        assert_eq!(
            words,
            vec![(1, 0), (0, 31)],
            "'roommate' is not 'room'; the longer term wins"
        );
        let cs = vec![Term {
            case_sensitive: true,
            ..term("Bill", "Bill", TermKind::DoNotTranslate)
        }];
        assert!(find_terms("please bring the bill", &cs).is_empty());
        assert_eq!(find_terms("Bill is here", &cs).len(), 1);
    }

    #[test]
    fn protection_round_trips_and_detects_loss() {
        let terms = vec![term("Talktual", "", TermKind::DoNotTranslate)];
        let p = protect("Talktual room 12, at 7:30 or 3.5", &terms);
        assert_eq!(p.text, "⟦0⟧ room ⟦1⟧, at ⟦2⟧ or ⟦3⟧");
        assert_eq!((p.spans.len(), p.terms), (4, 1));
        let ok = restore("⟦0⟧ habitación ⟦1⟧, a las ⟦2⟧ o ⟦3⟧", &p.spans);
        assert_eq!(ok.text, "Talktual habitación 12, a las 7:30 o 3.5");
        assert!(!ok.lost && !ok.foreign);
        let lost = restore("habitación ⟦1⟧ ⟦1⟧ ⟦2⟧ ⟦3⟧", &p.spans);
        assert!(lost.lost);
        assert!(restore("x ⟦9⟧", &[]).foreign);
    }

    #[test]
    fn number_check_unusual_cases() {
        // Nothing to check.
        assert!(!numbers_missing("", ""));
        assert!(!numbers_missing("no numbers here", ""));
        assert!(!numbers_missing("no numbers", "van 12 szám"));
        // Thousands and decimals in other conventions.
        assert!(!numbers_missing("1,000,000 people", "1 000 000 ember"));
        assert!(!numbers_missing("1,000,000 people", "1.000.000 Menschen"));
        assert!(!numbers_missing("1\u{202f}500 €", "1500 euro"));
        assert!(!numbers_missing("0.5 l", "0,5 l"));
        assert!(!numbers_missing("3.14", "3,14"));
        // A number at the end of a sentence, or glued to letters or signs.
        assert!(!numbers_missing("Gate 7.", "Kapu 7."));
        assert!(!numbers_missing("A4 paper", "A4-es papír"));
        assert!(!numbers_missing("-5 °C", "mínusz 5 °C"));
        assert!(!numbers_missing("50%", "50 %"));
        assert!(!numbers_missing("room 212", "212-es szoba"));
        // Numbers reordered in the sentence are still present.
        assert!(!numbers_missing("from 9 to 17", "17 és 9 között"));
        // A repeated number needs to be there only once (not "exactly once").
        assert!(!numbers_missing("7 and 7", "7"));
        // Changed digits, dropped or added marks that merge numbers.
        assert!(numbers_missing("3.14", "314"));
        assert!(numbers_missing("1,5 kg", "15 kg"));
        assert!(numbers_missing(
            "call 06 30 123 4567",
            "call 06 30 123 4576"
        ));
        assert!(numbers_missing("room 12", "szoba"));
        assert!(numbers_missing("room 12", "room twelve"));
        // Grouping is accepted only where it reads as thousands.
        assert!(!numbers_missing("1.500 Ft", "1500 Ft"));
        assert!(numbers_missing("25,50 €", "2550 €"));
        assert!(numbers_missing("14:35", "1435"));
        assert!(numbers_missing("1,5000", "15000"));
        assert!(numbers_missing("1,000.5", "10005"));
        // Known limits of a substring check (ADR-0047): a number inside a
        // longer one counts as present, and spaced digits merge.
        assert!(!numbers_missing("on the 12th", "2012-ben"));
        assert!(!numbers_missing("1 2 3", "123 and more"));
        assert!(!numbers_missing("12", "1 2 és még"));
        // Non-ASCII digits are not read as numbers (documented, ADR-0047).
        assert!(!numbers_missing("٧:٣٠", "1:30"));
    }

    /// Real OPUS-MT outputs from the L1 samples
    /// (`docs/phases/evidence/lean-l1/own-real-samples.txt`).
    #[test]
    fn number_check_on_real_model_outputs() {
        let kept = [
            (
                "The train to Vienna leaves at 14:35 from platform 7.",
                "A Bécsbe tartó vonat 14:35-kor indul a 7-es vágányról.",
            ),
            (
                "How much does this cost? It costs 1500 forints.",
                "Mennyibe kerül ez? 1500 forintba kerül.",
            ),
            ("The ticket is 25.50 euros.", "A jegy 25.50 euró."),
            (
                "My phone number is 06 30 123 4567.",
                "A telefonszámom 06 30 123 4567.",
            ),
            ("Room 212, second floor.", "212-es szoba, második emelet."),
            ("Das kostet 25,50 Euro.", "That's 25.50 euros."),
            ("Der Zug fährt um 7:45 Uhr ab.", "The train leaves at 7:45."),
            ("A jegy 2500 forintba kerül.", "Das Ticket kostet 2500 HUF."),
            (
                "Das Zimmer kostet 80 Euro pro Nacht.",
                "A szoba 80 euróba kerül éjszakánként.",
            ),
        ];
        for (source, output) in kept {
            assert!(!numbers_missing(source, output), "{source} => {output}");
        }
        // A false alarm (ADR-0047): the number is right but written with a
        // word ("1 millió"), so the caption is marked "check the numbers".
        assert!(numbers_missing(
            "About 1,000,000 people live here.",
            "Körülbelül 1 millió ember él itt."
        ));
    }

    #[test]
    fn fidelity_checks_flag_but_never_edit() {
        assert!(numbers_missing(
            "room 12 at 7:30",
            "habitación 21 a las 7:30"
        ));
        assert!(!numbers_missing("room 12", "habitación 12"));
        // Marks and spaces may follow the target's conventions…
        assert!(!numbers_missing(
            "Das kostet 25,50 Euro.",
            "That's 25.50 euros."
        ));
        assert!(!numbers_missing("1500 forint", "1 500 forint"));
        assert!(!numbers_missing("1500 forint", "1\u{a0}500 forint"));
        assert!(!numbers_missing("at 14:35", "klo 14.35"));
        assert!(!numbers_missing(
            "call 06 30 123 4567",
            "hívd: 06 30 123 4567"
        ));
        // …the digits may not.
        assert!(numbers_missing("1.5 litres", "15 litres"));
        assert!(numbers_missing("at 7:30", "7:20-kor"));
        assert!(numbers_missing("25,50 Euro", "25 euros 50"));
        let terms = vec![term("check-in", "registro", TermKind::Translate)];
        assert_eq!(
            terms_missing("Where is check-in?", "¿Dónde está el registro?", &terms),
            (1, false)
        );
        assert_eq!(
            terms_missing("Where is check-in?", "¿Dónde está la recepción?", &terms),
            (1, true)
        );
        assert_eq!(terms_missing("no term here", "nada", &terms), (0, false));
    }
}
