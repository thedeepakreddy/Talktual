//! A SentencePiece **unigram** tokenizer, read straight from a `.spm`
//! model file (no Python, no C++ library).
//!
//! It reproduces what the reference implementation does for the models
//! OPUS-MT ships:
//! * the model file is a protocol buffer: pieces with scores and types, the
//!   trainer settings (only unigram models are accepted) and the normalizer
//!   settings with its precompiled character map;
//! * normalization applies the precompiled map (a double-array trie of
//!   longest-prefix replacements), drops leading, trailing and repeated
//!   spaces, adds the dummy prefix and writes spaces as `▁`;
//! * segmentation is the Viterbi best path over the pieces' scores, an
//!   unknown character costing the lowest score minus 10;
//! * decoding joins pieces and turns `▁` back into spaces.
//!
//! User-defined symbols of the normalizer (absent in OPUS-MT models) are
//! not supported: such a model is refused, never tokenized differently.

use std::collections::HashMap;

/// The word-boundary mark.
pub const SPACE: char = '\u{2581}';
/// Penalty of an unknown character relative to the lowest piece score
/// (the reference implementation's `kUnkPenalty`).
const UNK_PENALTY: f32 = 10.0;
/// Longest text accepted, bytes (the Viterbi table grows with it).
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// Why a model file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpmError {
    /// The file is not a well-formed model.
    Malformed(&'static str),
    /// A feature this tokenizer does not implement.
    Unsupported(&'static str),
}

impl std::fmt::Display for SpmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpmError::Malformed(m) => write!(f, "malformed SentencePiece model: {m}"),
            SpmError::Unsupported(m) => write!(f, "unsupported SentencePiece model: {m}"),
        }
    }
}

impl std::error::Error for SpmError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PieceKind {
    Normal,
    Unknown,
    Control,
    UserDefined,
    Unused,
    Byte,
}

#[derive(Clone, Debug)]
struct Piece {
    text: String,
    score: f32,
    kind: PieceKind,
}

// ------------------------------------------------------------- protobuf

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

enum Field<'a> {
    Varint(u64),
    Fixed32([u8; 4]),
    Fixed64,
    Bytes(&'a [u8]),
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn varint(&mut self) -> Result<u64, SpmError> {
        let mut out = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self
                .buf
                .get(self.pos)
                .ok_or(SpmError::Malformed("truncated varint"))?;
            self.pos += 1;
            out |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(out);
            }
        }
        Err(SpmError::Malformed("varint too long"))
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], SpmError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.buf.len())
            .ok_or(SpmError::Malformed("truncated field"))?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn next(&mut self) -> Result<Option<(u64, Field<'a>)>, SpmError> {
        if self.pos >= self.buf.len() {
            return Ok(None);
        }
        let key = self.varint()?;
        let field = match key & 7 {
            0 => Field::Varint(self.varint()?),
            1 => {
                self.take(8)?;
                Field::Fixed64
            }
            2 => {
                let n = usize::try_from(self.varint()?)
                    .map_err(|_| SpmError::Malformed("field length"))?;
                Field::Bytes(self.take(n)?)
            }
            5 => {
                let b = self.take(4)?;
                Field::Fixed32([b[0], b[1], b[2], b[3]])
            }
            _ => return Err(SpmError::Malformed("unknown wire type")),
        };
        Ok(Some((key >> 3, field)))
    }
}

fn parse_piece(buf: &[u8]) -> Result<Piece, SpmError> {
    let mut r = Reader::new(buf);
    let mut piece = Piece {
        text: String::new(),
        score: 0.0,
        kind: PieceKind::Normal,
    };
    while let Some((num, f)) = r.next()? {
        match (num, f) {
            (1, Field::Bytes(b)) => {
                piece.text = String::from_utf8(b.to_vec())
                    .map_err(|_| SpmError::Malformed("piece is not UTF-8"))?;
            }
            (2, Field::Fixed32(b)) => piece.score = f32::from_le_bytes(b),
            (3, Field::Varint(v)) => {
                piece.kind = match v {
                    1 => PieceKind::Normal,
                    2 => PieceKind::Unknown,
                    3 => PieceKind::Control,
                    4 => PieceKind::UserDefined,
                    5 => PieceKind::Unused,
                    6 => PieceKind::Byte,
                    _ => return Err(SpmError::Malformed("piece type")),
                };
            }
            _ => {}
        }
    }
    Ok(piece)
}

// ------------------------------------------------------------ normalizer

/// The precompiled character map: a darts-clone double-array trie over
/// UTF-8 bytes whose values are offsets of NUL-terminated replacements.
#[derive(Clone, Debug, Default)]
struct CharsMap {
    units: Vec<u32>,
    normalized: Vec<u8>,
}

impl CharsMap {
    fn parse(blob: &[u8]) -> Result<Self, SpmError> {
        if blob.is_empty() {
            return Ok(Self::default());
        }
        if blob.len() < 4 {
            return Err(SpmError::Malformed("charsmap header"));
        }
        let trie_len = u32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
        let rest = &blob[4..];
        if trie_len > rest.len() || !trie_len.is_multiple_of(4) {
            return Err(SpmError::Malformed("charsmap trie size"));
        }
        let units = rest[..trie_len]
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        Ok(Self {
            units,
            normalized: rest[trie_len..].to_vec(),
        })
    }

    fn unit(&self, i: usize) -> Option<u32> {
        self.units.get(i).copied()
    }

    /// Longest prefix of `key` in the map: (replacement, bytes consumed).
    fn longest(&self, key: &[u8]) -> Option<(&[u8], usize)> {
        let offset = |u: u32| ((u >> 10) << ((u & (1 << 9)) >> 6)) as usize;
        let label = |u: u32| u & ((1 << 31) | 0xff);
        let has_leaf = |u: u32| (u >> 8) & 1 == 1;
        let value = |u: u32| (u & ((1 << 31) - 1)) as usize;
        let mut node = offset(self.unit(0)?);
        let mut best = None;
        for (i, &b) in key.iter().enumerate() {
            node ^= usize::from(b);
            let u = self.unit(node)?;
            if label(u) != u32::from(b) {
                break;
            }
            node ^= offset(u);
            if has_leaf(u) {
                let v = value(self.unit(node)?);
                let tail = self.normalized.get(v..)?;
                let end = tail.iter().position(|&c| c == 0).unwrap_or(tail.len());
                best = Some((&tail[..end], i + 1));
            }
        }
        best
    }
}

#[derive(Clone, Debug)]
struct Normalizer {
    map: CharsMap,
    add_dummy_prefix: bool,
    remove_extra_whitespaces: bool,
    escape_whitespaces: bool,
}

impl Normalizer {
    fn parse(buf: &[u8]) -> Result<Self, SpmError> {
        let mut n = Normalizer {
            map: CharsMap::default(),
            add_dummy_prefix: true,
            remove_extra_whitespaces: true,
            escape_whitespaces: true,
        };
        let mut r = Reader::new(buf);
        while let Some((num, f)) = r.next()? {
            match (num, f) {
                (2, Field::Bytes(b)) => n.map = CharsMap::parse(b)?,
                (3, Field::Varint(v)) => n.add_dummy_prefix = v != 0,
                (4, Field::Varint(v)) => n.remove_extra_whitespaces = v != 0,
                (5, Field::Varint(v)) => n.escape_whitespaces = v != 0,
                (6, Field::Bytes(b)) if !b.is_empty() => {
                    return Err(SpmError::Unsupported("normalization rule TSV"));
                }
                _ => {}
            }
        }
        Ok(n)
    }

    /// One normalized step at the start of `input`: (output, bytes used).
    fn prefix<'a>(&'a self, input: &'a str) -> (&'a [u8], usize) {
        if let Some((rep, used)) = self.map.longest(input.as_bytes()) {
            return (rep, used);
        }
        let c = input.chars().next().map_or(1, char::len_utf8);
        (&input.as_bytes()[..c], c)
    }

    fn normalize(&self, text: &str) -> String {
        let mut input = text;
        if self.remove_extra_whitespaces {
            while !input.is_empty() {
                let (out, used) = self.prefix(input);
                if out != b" " {
                    break;
                }
                input = &input[used..];
            }
        }
        let mut out: Vec<u8> = Vec::with_capacity(input.len() + 8);
        if input.is_empty() {
            return String::new();
        }
        let space: &[u8] = if self.escape_whitespaces {
            "\u{2581}".as_bytes()
        } else {
            b" "
        };
        if self.add_dummy_prefix {
            out.extend_from_slice(space);
        }
        let mut prev_space = self.remove_extra_whitespaces;
        while !input.is_empty() {
            let (mut sp, used) = self.prefix(input);
            while prev_space && sp.first() == Some(&b' ') {
                sp = &sp[1..];
            }
            if !sp.is_empty() {
                for &b in sp {
                    if b == b' ' {
                        out.extend_from_slice(space);
                    } else {
                        out.push(b);
                    }
                }
                prev_space = sp.last() == Some(&b' ');
            }
            input = &input[used..];
            prev_space = prev_space && self.remove_extra_whitespaces;
        }
        if self.remove_extra_whitespaces {
            while out.ends_with(space) {
                out.truncate(out.len() - space.len());
            }
        }
        // Replacements come from the model; invalid UTF-8 there is replaced.
        String::from_utf8(out)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }
}

// ------------------------------------------------------------- tokenizer

/// A loaded unigram model.
#[derive(Clone, Debug)]
pub struct Spm {
    pieces: Vec<Piece>,
    by_text: HashMap<String, usize>,
    max_piece_bytes: usize,
    unk: usize,
    unk_score: f32,
    normalizer: Normalizer,
}

impl Spm {
    /// Parse a `.spm` model file.
    pub fn from_bytes(buf: &[u8]) -> Result<Self, SpmError> {
        let mut pieces = Vec::new();
        let mut normalizer = None;
        let mut r = Reader::new(buf);
        while let Some((num, f)) = r.next()? {
            match (num, f) {
                (1, Field::Bytes(b)) => pieces.push(parse_piece(b)?),
                (2, Field::Bytes(b)) => {
                    let mut t = Reader::new(b);
                    while let Some((n, f)) = t.next()? {
                        if let (3, Field::Varint(kind)) = (n, f)
                            && kind != 1
                        {
                            return Err(SpmError::Unsupported("not a unigram model"));
                        }
                    }
                }
                (3, Field::Bytes(b)) => normalizer = Some(Normalizer::parse(b)?),
                _ => {}
            }
        }
        if pieces.is_empty() {
            return Err(SpmError::Malformed("no pieces"));
        }
        if pieces
            .iter()
            .any(|p| matches!(p.kind, PieceKind::UserDefined | PieceKind::Byte))
        {
            return Err(SpmError::Unsupported("user-defined or byte pieces"));
        }
        let unk = pieces
            .iter()
            .position(|p| p.kind == PieceKind::Unknown)
            .ok_or(SpmError::Malformed("no unknown piece"))?;
        let min_score = pieces
            .iter()
            .filter(|p| p.kind == PieceKind::Normal)
            .map(|p| p.score)
            .fold(f32::INFINITY, f32::min);
        let mut by_text = HashMap::with_capacity(pieces.len());
        let mut max_piece_bytes = 1;
        for (i, p) in pieces.iter().enumerate() {
            if p.kind == PieceKind::Normal {
                by_text.insert(p.text.clone(), i);
                max_piece_bytes = max_piece_bytes.max(p.text.len());
            }
        }
        Ok(Self {
            pieces,
            by_text,
            max_piece_bytes,
            unk,
            unk_score: min_score - UNK_PENALTY,
            normalizer: normalizer.unwrap_or(Normalizer {
                map: CharsMap::default(),
                add_dummy_prefix: true,
                remove_extra_whitespaces: true,
                escape_whitespaces: true,
            }),
        })
    }

    /// Read a `.spm` model file from disk.
    pub fn open(path: &std::path::Path) -> Result<Self, SpmError> {
        let bytes = std::fs::read(path).map_err(|_| SpmError::Malformed("unreadable file"))?;
        Self::from_bytes(&bytes)
    }

    /// The text of the unknown piece (e.g. `<unk>`).
    pub fn unk_piece(&self) -> &str {
        &self.pieces[self.unk].text
    }

    /// Normalized form of `text` (spaces as `▁`).
    pub fn normalize(&self, text: &str) -> String {
        self.normalizer.normalize(text)
    }

    /// Pieces of `text`, as strings (an unknown character is returned as
    /// itself, like the reference implementation's string output).
    /// `None` when the text is longer than [`MAX_INPUT_BYTES`].
    pub fn encode(&self, text: &str) -> Option<Vec<String>> {
        if text.len() > MAX_INPUT_BYTES {
            return None;
        }
        let norm = self.normalize(text);
        if norm.is_empty() {
            return Some(Vec::new());
        }
        // Character boundaries of the normalized text.
        let bounds: Vec<usize> = norm
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(norm.len()))
            .collect();
        let n = bounds.len() - 1;
        // best[k]: (score, start char index, piece or unknown) ending at k.
        let mut best: Vec<(f32, usize, Option<usize>)> = vec![(f32::NEG_INFINITY, 0, None); n + 1];
        best[0].0 = 0.0;
        for start in 0..n {
            let base = best[start].0;
            if base == f32::NEG_INFINITY {
                continue;
            }
            let mut single = false;
            let from = bounds[start];
            for end in start + 1..=n {
                let to = bounds[end];
                if to - from > self.max_piece_bytes {
                    break;
                }
                if let Some(&id) = self.by_text.get(&norm[from..to]) {
                    if end == start + 1 {
                        single = true;
                    }
                    let s = base + self.pieces[id].score;
                    if s > best[end].0 {
                        best[end] = (s, start, Some(id));
                    }
                }
            }
            if !single {
                let s = base + self.unk_score;
                if s > best[start + 1].0 {
                    best[start + 1] = (s, start, None);
                }
            }
        }
        // Back to front; a run of unknown characters becomes one piece, as
        // in the reference implementation.
        let mut out: Vec<String> = Vec::new();
        let mut end = n;
        let mut prev_unknown = false;
        while end > 0 {
            let (_, start, id) = best[end];
            let text = &norm[bounds[start]..bounds[end]];
            match (id, prev_unknown, out.last_mut()) {
                (None, true, Some(last)) => last.insert_str(0, text),
                _ => out.push(text.to_owned()),
            }
            prev_unknown = id.is_none();
            end = start;
        }
        out.reverse();
        Some(out)
    }

    /// Text of decoded pieces: joined, `▁` as spaces, no leading space.
    pub fn decode(pieces: &[String]) -> String {
        let joined: String = pieces.concat();
        let text = joined.replace(SPACE, " ");
        text.strip_prefix(' ').unwrap_or(&text).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }

    fn bytes_field(num: u64, data: &[u8], out: &mut Vec<u8>) {
        varint((num << 3) | 2, out);
        varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    fn piece(text: &str, score: f32, kind: u64) -> Vec<u8> {
        let mut p = Vec::new();
        bytes_field(1, text.as_bytes(), &mut p);
        varint((2 << 3) | 5, &mut p);
        p.extend_from_slice(&score.to_le_bytes());
        varint(3 << 3, &mut p);
        varint(kind, &mut p);
        p
    }

    /// A small model: no character map (identity normalization).
    fn model(extra_trainer: Option<u64>) -> Vec<u8> {
        let mut m = Vec::new();
        for (t, s, k) in [
            ("<unk>", 0.0, 2),
            ("<s>", 0.0, 3),
            ("</s>", 0.0, 3),
            ("\u{2581}", -2.0, 1),
            ("\u{2581}hello", -3.0, 1),
            ("\u{2581}he", -4.0, 1),
            ("llo", -4.0, 1),
            ("\u{2581}world", -3.5, 1),
            ("h", -6.0, 1),
            ("e", -6.0, 1),
            ("l", -6.0, 1),
            ("o", -6.0, 1),
            ("w", -6.0, 1),
            ("r", -6.0, 1),
            ("d", -6.0, 1),
        ] {
            bytes_field(1, &piece(t, s, k), &mut m);
        }
        if let Some(kind) = extra_trainer {
            let mut t = Vec::new();
            varint(3 << 3, &mut t);
            varint(kind, &mut t);
            bytes_field(2, &t, &mut m);
        }
        m
    }

    #[test]
    fn best_path_and_spaces() {
        let spm = Spm::from_bytes(&model(Some(1))).unwrap();
        assert_eq!(
            spm.normalize("  hello   world "),
            "\u{2581}hello\u{2581}world"
        );
        assert_eq!(
            spm.encode("hello world").unwrap(),
            vec!["\u{2581}hello", "\u{2581}world"]
        );
        // "▁he"+"llo" scores -8, "▁hello" -3: the single piece wins.
        assert_eq!(spm.encode("hello").unwrap(), vec!["\u{2581}hello"]);
        assert_eq!(
            Spm::decode(&spm.encode("hello world").unwrap()),
            "hello world"
        );
    }

    #[test]
    fn unknown_characters_are_single_pieces() {
        let spm = Spm::from_bytes(&model(None)).unwrap();
        assert_eq!(
            spm.encode("hello 7").unwrap(),
            vec!["\u{2581}hello", "\u{2581}", "7"]
        );
        // A run of unknown characters is one piece; known ones split it.
        assert_eq!(
            spm.encode("hello 78h9").unwrap(),
            vec!["\u{2581}hello", "\u{2581}", "78", "h", "9"]
        );
        assert_eq!(spm.unk_piece(), "<unk>");
    }

    #[test]
    fn refuses_other_model_types_and_garbage() {
        assert_eq!(
            Spm::from_bytes(&model(Some(2))).unwrap_err(),
            SpmError::Unsupported("not a unigram model")
        );
        assert!(Spm::from_bytes(&[0xff, 0xff]).is_err());
        assert!(Spm::from_bytes(&[]).is_err());
    }

    #[test]
    fn long_input_is_refused() {
        let spm = Spm::from_bytes(&model(None)).unwrap();
        assert!(spm.encode(&"a".repeat(MAX_INPUT_BYTES + 1)).is_none());
        assert_eq!(spm.encode("   ").unwrap(), Vec::<String>::new());
    }
}
