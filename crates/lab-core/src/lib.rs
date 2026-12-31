//! Shared translation domain types. UI, adapters, and agent exports use these
//! records so character voice guidance travels with a project and its pack.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One stable-keyed line in a game's localization table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationEntry {
    pub key: String,
    pub source: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslationIssue {
    EmptyKey,
    KeyChanged { expected: String, actual: String },
    EmptyTarget,
    ProtectedTokensChanged,
}

/// Checks a translated row against its source row. Keys and all detected
/// placeholders/markup must be preserved exactly, including multiplicity.
pub fn validate_translation(
    source: &TranslationEntry,
    translated: &TranslationEntry,
) -> Vec<TranslationIssue> {
    let mut issues = Vec::new();
    if source.key.trim().is_empty() {
        issues.push(TranslationIssue::EmptyKey);
    }
    if source.key != translated.key {
        issues.push(TranslationIssue::KeyChanged {
            expected: source.key.clone(),
            actual: translated.key.clone(),
        });
    }
    if translated.target.trim().is_empty() {
        issues.push(TranslationIssue::EmptyTarget);
    }
    let (before, after) = (protected_tokens(&source.source), protected_tokens(&translated.target));
    // Whether `[Name]` is a label or a variable depends on where it stands, and Arabic
    // word order moves it, so bracket tokens are counted as plain text.
    let changed = before.keys().chain(after.keys()).any(|token| {
        if token.starts_with('[') {
            source.source.matches(token.as_str()).count() != translated.target.matches(token.as_str()).count()
        } else {
            before.get(token) != after.get(token)
        }
    });
    if changed {
        issues.push(TranslationIssue::ProtectedTokensChanged);
    }
    issues
}

/// Small bounded retry budget for model-assisted operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    max_attempts: u8,
}
impl RetryPolicy {
    pub const MAX_ATTEMPTS: u8 = 3;
    pub fn new(max_attempts: u8) -> Self {
        Self {
            max_attempts: max_attempts.clamp(1, Self::MAX_ATTEMPTS),
        }
    }
    pub fn max_attempts(self) -> u8 {
        self.max_attempts
    }
}
impl Default for RetryPolicy {
    fn default() -> Self {
        Self::new(3)
    }
}

fn protected_tokens(text: &str) -> BTreeMap<String, usize> {
    let mut tokens = BTreeMap::new();
    for (start, end) in protected_spans(text) {
        *tokens.entry(text[start..end].to_owned()).or_insert(0) += 1;
    }
    tokens
}

/// True when the text has letters outside its placeholders and markup.
pub fn has_translatable_text(text: &str) -> bool {
    let mut rest = text;
    let mut outside = String::new();
    while let Some((start, end)) = protected_spans(rest).first().copied() {
        outside.push_str(&rest[..start]);
        rest = &rest[end..];
    }
    outside.push_str(rest);
    let path_like = !outside.trim().contains(char::is_whitespace)
        && outside.contains(['/', '\\', '_', '@']);
    outside.chars().any(char::is_alphabetic) && !path_like
}

fn is_arabic(c: char) -> bool {
    matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}')
}

/// Join Arabic letters and put them in display order, for renderers without
/// bidirectional text support. Lines without Arabic are returned unchanged.
pub fn visual_text(text: &str) -> String {
    text.split('\n').map(visual_line).collect::<Vec<_>>().join("\n")
}

fn visual_line(line: &str) -> String {
    if !line.contains(is_arabic) {
        return line.to_owned();
    }
    let shaped = arabic_reshaper::arabic_reshape(line);
    let info = unicode_bidi::BidiInfo::new(&shaped, Some(unicode_bidi::Level::rtl()));
    let Some(paragraph) = info.paragraphs.first() else {
        return shaped.clone();
    };
    let (levels, runs) = info.visual_runs(paragraph, paragraph.range.clone());
    let mut out = String::with_capacity(shaped.len());
    for run in runs {
        if levels[run.start].is_rtl() {
            out.extend(shaped[run].chars().rev().map(mirror));
        } else {
            out.push_str(&shaped[run]);
        }
    }
    out
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')', ')' => '(', '[' => ']', ']' => '[',
        '{' => '}', '}' => '{', '«' => '»', '»' => '«',
        other => other,
    }
}

/// Display-ordered text for games without right-to-left support. Lines are
/// wrapped first, because such games would wrap reversed text bottom-up.
/// Markup keeps valid open/close order and placeholders stay intact.
pub fn game_text(text: &str, width: usize) -> String {
    if !text.contains(is_arabic) {
        return text.to_owned();
    }
    let mut out = String::new();
    push_game_segment(&mut out, text, width);
    out
}

fn tag_name(tag: &str) -> Option<(bool, &str)> {
    let inner = tag.strip_prefix('<')?.strip_suffix('>')?.trim();
    if inner.is_empty() || inner.ends_with('/') {
        return None;
    }
    if let Some(rest) = inner.strip_prefix('/') {
        let name = rest.split(|c: char| c.is_whitespace() || c == '=').next()?;
        (!name.is_empty()).then_some((true, name))
    } else {
        let name = inner.split(|c: char| c.is_whitespace() || c == '=').next()?;
        (!name.is_empty()).then_some((false, name))
    }
}

fn push_game_segment(out: &mut String, segment: &str, width: usize) {
    // Each placeholder or markup tag becomes one private-use character so
    // BiDi reordering keeps it atomic and never breaks Arabic sentence order.
    // Markup tags are wrapped in RLM (U+200F) so they stay bound to the RTL
    // flow instead of merging with adjacent LTR placeholders, then stripped.
    const FIRST: u32 = 0xE000;
    const RLM: char = '\u{200F}';
    let spans = protected_spans(segment);
    let mut plain = String::new();
    let mut copied = 0;
    for (index, (start, end)) in spans.iter().enumerate().take(6400) {
        plain.push_str(&segment[copied..*start]);
        let is_tag = segment[*start..*end].starts_with('<');
        if is_tag {
            plain.push(RLM);
        }
        plain.extend(char::from_u32(FIRST + index as u32));
        if is_tag {
            plain.push(RLM);
        }
        copied = *end;
    }
    plain.push_str(&segment[copied..]);
    let visible_len = |word: &str| {
        word.chars()
            .filter(|&c| {
                c != RLM
                    && (c as u32)
                        .checked_sub(FIRST)
                        .and_then(|i| spans.get(i as usize))
                        .is_none_or(|(s, e)| !segment[*s..*e].starts_with('<'))
            })
            .count()
    };
    let mut lines = Vec::new();
    for line in plain.split('\n') {
        let mut current = String::new();
        let mut current_len = 0usize;
        for word in line.split(' ') {
            let word_len = visible_len(word);
            if !current.trim().is_empty()
                && width > 0
                && current_len + 1 + word_len > width
            {
                lines.push(std::mem::take(&mut current));
                current_len = 0;
            } else if !current.is_empty() {
                current.push(' ');
                current_len += 1;
            }
            current.push_str(word);
            current_len += word_len;
        }
        lines.push(current);
    }
    let visual = lines.iter().map(|l| visual_line(l)).collect::<Vec<_>>().join("\n");
    let mut tokens: Vec<String> = visual
        .chars()
        .filter(|&c| c != RLM)
        .map(|c| match (c as u32).checked_sub(FIRST).and_then(|i| spans.get(i as usize)) {
            Some((start, end)) => segment[*start..*end].to_owned(),
            None => c.to_string(),
        })
        .collect();
    // When an RTL run reverses `<tag>...</tag>` into `</tag>...<tag>`, swap the
    // pair back so rich-text engines receive valid open-then-close markup.
    let mut pending_close: Vec<(String, usize)> = Vec::new();
    for i in 0..tokens.len() {
        let Some((is_close, name)) = tag_name(&tokens[i]) else { continue };
        let name_lower = name.to_ascii_lowercase();
        if is_close {
            pending_close.push((name_lower, i));
        } else if let Some(pos) = pending_close.iter().rposition(|(n, _)| *n == name_lower) {
            let (_, close_idx) = pending_close.remove(pos);
            tokens.swap(close_idx, i);
        }
    }
    for token in tokens {
        out.push_str(&token);
    }
}

fn protected_spans(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let double = bytes.get(i + 1) == Some(&b'{');
            let open = if double { i + 2 } else { i + 1 };
            let close = if double {
                b"}}".as_slice()
            } else {
                b"}".as_slice()
            };
            if let Some(relative) = text[open..].find(std::str::from_utf8(close).unwrap()) {
                let end = open + relative + close.len();
                let candidate = &text[i..end];
                if candidate.len() > if double { 4 } else { 2 } {
                    tokens.push((i, end));
                    i = end;
                    continue;
                }
            }
        }
        if bytes[i] == b'<' && i + 1 < bytes.len() {
            let mut j = i + 1;
            if bytes[j] == b'/' {
                j += 1;
            }
            if j < bytes.len() && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'!') {
                if let Some(relative) = text[j..].find('>') {
                    let end = j + relative + 1;
                    tokens.push((i, end));
                    i = end;
                    continue;
                }
            }
        }
        if bytes[i] == b'%' {
            if let Some(end) = printf_placeholder_end(bytes, i) {
                tokens.push((i, end));
                i = end;
                continue;
            }
        }
        if let Some(end) = escape_end(bytes, i).or_else(|| variable_end(text, i)) {
            tokens.push((i, end));
            i = end;
            continue;
        }
        i += text[i..].chars().next().unwrap().len_utf8();
    }
    tokens
}

/// Engine codes: RPG Maker `\N[1]` `\C[2]` `\.` `\!`, and a literal `\n`.
fn escape_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes[start] != b'\\' {
        return None;
    }
    let letters = bytes[start + 1..].iter().take_while(|b| b.is_ascii_alphabetic()).count();
    let after = start + 1 + letters;
    if letters > 0 && bytes.get(after) == Some(&b'[') {
        return bytes[after..].iter().position(|&b| b == b']').map(|at| after + at + 1);
    }
    bytes
        .get(start + 1)
        .filter(|b| b.is_ascii_alphabetic() || b".|!<>^{}$\\".contains(b))
        .map(|_| start + 2)
}

/// Sound cues written like variables; they are translated.
// shortcut: a fixed list, extend it when a game's cue stays in English.
const CUES: &str = " sighs sigh laughs laugh laughter gasps gasp groans grunts screams crying chuckles coughs whispers yells pants music applause silence static inaudible ";

/// Ren'Py style `[player]`, `[hp_max]`, `[who.name!t]`. A capitalized word that
/// opens a line (`[Lena] Hi`) is a speaker label and stays translatable.
fn variable_end(text: &str, start: usize) -> Option<usize> {
    if text.as_bytes()[start] != b'[' {
        return None;
    }
    let mut depth = 0;
    let end = start + text[start..].bytes().position(|b| {
        depth += match b {
            b'[' => 1,
            b']' => -1,
            _ => 0,
        };
        depth == 0
    })? + 1;
    let inner = &text[start + 1..end - 1];
    let identifier = inner.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && inner.chars().all(|c| c.is_ascii_alphanumeric() || "_.!:[]'\"".contains(c));
    if !identifier || CUES.contains(&format!(" {inner} ")) {
        return None;
    }
    let mut letters = inner.chars();
    let capitalized = letters.next().is_some_and(|c| c.is_ascii_uppercase()) && letters.all(|c| c.is_ascii_lowercase());
    let before = text[..start].rsplit('\n').next().unwrap_or_default().trim();
    let opens_line = before.is_empty() || before == "-" || before.ends_with("CC:") || before.ends_with('>');
    (!(capitalized && opens_line)).then_some(end)
}

fn printf_placeholder_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let positional_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > positional_start && bytes.get(i) == Some(&b'$') {
        i += 1;
    } else {
        i = positional_start;
    }
    // No space flag: it would read "50% off" as a placeholder.
    while i < bytes.len() && b"-+#0'".contains(&bytes[i]) {
        i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    while i < bytes.len() && b"hlLzjt".contains(&bytes[i]) {
        i += 1;
    }
    if i < bytes.len() && b"diuoxXfFeEgGaAcsp".contains(&bytes[i]) {
        Some(i + 1)
    } else {
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gender {
    Female,
    Male,
    NonBinary,
    #[default]
    Unknown,
}

/// A short translated line shown on the catalog website for character voice review.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogueSample {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub translated: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
}

const TRUSTED_WIKI_IMAGE_HOSTS: [&str; 5] = [
    "upload.wikimedia.org",
    "thumb.wikimedia.org",
    "static.wikia.nocookie.net",
    "images.wikia.com",
    "vignette.wikia.nocookie.net",
];
const MAX_AVATAR_URL_LEN: usize = 512;

/// Accept only `https://` image URLs on trusted wiki image hosts, max 512 bytes.
pub fn sanitize_wiki_avatar_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_AVATAR_URL_LEN {
        return None;
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let rest = trimmed.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return None;
    }
    let host = authority.to_ascii_lowercase();
    if !TRUSTED_WIKI_IMAGE_HOSTS.iter().any(|allowed| host == *allowed) {
        return None;
    }
    Some(trimmed.to_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterProfile {
    pub id: String,
    pub source_names: Vec<String>,
    pub localized_name: Option<String>,
    pub gender: Gender,
    /// Written dialect/accent; this does not imply audio voice cloning.
    pub accent_id: Option<String>,
    /// Group IDs in preference order. The first group with an assignment wins.
    #[serde(default)]
    pub groups: Vec<String>,
    /// Optional place/location ID associated with this line or character.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    pub register: Option<String>,
    pub personality: Option<String>,
    pub preferred_terms: Vec<String>,
    pub avoid: Vec<String>,
    pub examples: Vec<String>,
    /// Optional portrait thumbnail URL from a trusted wiki image host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// Optional translated dialogue samples exported with packs for web review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dialogue_samples: Vec<DialogueSample>,
}

/// Project-wide accent defaults. Resolution precedence follows `priority`
/// (default: `["character", "group", "place"]`), then project default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentAssignment {
    #[serde(default)]
    pub default_accent_id: Option<String>,
    #[serde(default)]
    pub group_accent_ids: BTreeMap<String, String>,
    #[serde(default)]
    pub place_accent_ids: BTreeMap<String, String>,
    /// Ordered scopes: `"character"`, `"group"`, `"place"`. Empty uses the default order.
    #[serde(default)]
    pub priority: Vec<String>,
}

impl AccentAssignment {
    pub fn effective_priority(&self) -> Vec<&str> {
        let mut order: Vec<&str> = self
            .priority
            .iter()
            .map(String::as_str)
            .filter(|s| matches!(*s, "character" | "group" | "place"))
            .collect();
        for scope in ["character", "group", "place"] {
            if !order.contains(&scope) {
                order.push(scope);
            }
        }
        order
    }

    pub fn resolve_for(&self, character: &CharacterProfile) -> Option<String> {
        for scope in self.effective_priority() {
            let hit = match scope {
                "character" => character
                    .accent_id
                    .as_ref()
                    .filter(|id| !id.trim().is_empty())
                    .cloned(),
                "group" => character
                    .groups
                    .iter()
                    .find_map(|group| {
                        self.group_accent_ids
                            .get(group)
                            .or_else(|| self.group_accent_ids.get(&group.to_lowercase()))
                            .cloned()
                    }),
                "place" => character
                    .place
                    .as_ref()
                    .filter(|p| !p.trim().is_empty())
                    .and_then(|place| {
                        self.place_accent_ids
                            .get(place)
                            .or_else(|| self.place_accent_ids.get(&place.to_lowercase()))
                            .cloned()
                    }),
                _ => None,
            };
            if let Some(accent) = hit.filter(|id| !id.trim().is_empty()) {
                return Some(accent);
            }
        }
        self.default_accent_id.clone()
    }
}

/// A user-editable style preset stored as `accents/<id>.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentProfile {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub locale: String,
    pub summary: String,
    pub system_guidance: String,
    #[serde(default)]
    pub preferred_phrases: Vec<String>,
    #[serde(default)]
    pub avoid_phrases: Vec<String>,
    #[serde(default)]
    pub examples: Vec<AccentExample>,
    /// The dialect's library: how it negates, addresses, asks.
    #[serde(default)]
    pub grammar: Vec<String>,
    #[serde(default)]
    pub lexicon: Vec<LexEntry>,
    /// Words that show a line is in this dialect; empty for formal Arabic.
    #[serde(default)]
    pub markers: Vec<String>,
    /// Words that show formal Arabic or another dialect slipped in.
    #[serde(default)]
    pub forbidden: Vec<String>,
}

/// An English or formal Arabic word and how the dialect says it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LexEntry {
    pub en: String,
    pub msa: String,
    pub to: String,
}

const EXAMPLES: usize = 3;
const WORDS: usize = 12;
const FALLBACK_WORDS: usize = 4;

fn english_words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_ascii_alphabetic()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

fn normalize_arabic_word(word: &str) -> String {
    word.chars()
        .filter(|c| !matches!(c, '\u{64B}'..='\u{652}' | '\u{670}' | '\u{640}'))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            other => other,
        })
        .collect()
}

/// Strip Egyptian "face" idioms (`في وش`, `على وش`, `قدام وش`, `وشك`, `وشه`...)
/// so homograph checks do not confuse Egyptian "face" with Gulf interrogative `وش`.
fn strip_egyptian_face_idioms(text: &str) -> String {
    let mut out = text.to_owned();
    for phrase in ["في وش ", "فى وش ", "على وش ", "قدام وش ", "عن وش ", "من وش "] {
        out = out.replace(phrase, " ");
    }
    out
}

fn has_arabic_word(text: &str, needle: &str) -> bool {
    let norm_needle = normalize_arabic_word(needle);
    if norm_needle.is_empty() {
        return false;
    }
    if norm_needle.contains(' ') {
        let normalized_text: String = text
            .split(|c: char| !c.is_alphabetic() && !c.is_whitespace())
            .collect::<String>()
            .split_whitespace()
            .map(normalize_arabic_word)
            .collect::<Vec<_>>()
            .join(" ");
        return format!(" {normalized_text} ").contains(&format!(" {norm_needle} "));
    }
    text.split(|c: char| !c.is_alphabetic()).any(|raw| {
        let w = normalize_arabic_word(raw);
        w == norm_needle
            || w.strip_prefix(['و', 'ف']).is_some_and(|rest| rest == norm_needle)
            || (norm_needle.chars().count() >= 3 && w.strip_prefix('ب').is_some_and(|rest| rest == norm_needle))
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentExample {
    pub source: String,
    pub target: String,
    pub note: Option<String>,
}

impl AccentProfile {
    /// The part of the library that matters for `text` (English), small enough for any model.
    pub fn relevant(&self, text: &str) -> Self {
        let said = english_words(text);
        let spaced = format!(" {} ", said.join(" "));
        // Words in the text first, then a tiny everyday fallback if none matched.
        let used = |e: &LexEntry| {
            let word = english_words(e.en.split('(').next().unwrap_or_default()).join(" ");
            !word.is_empty() && spaced.contains(&format!(" {word} "))
        };
        let mut lexicon: Vec<LexEntry> = self.lexicon.iter().filter(|e| used(e)).take(WORDS).cloned().collect();
        if lexicon.len() < FALLBACK_WORDS {
            let spare = FALLBACK_WORDS - lexicon.len();
            lexicon.extend(self.lexicon.iter().filter(|e| !used(e)).take(spare).cloned());
        }
        // The examples sharing most of the longer words; ties keep the file's order.
        let wanted: std::collections::HashSet<&str> = said.iter().filter(|w| w.len() > 3).map(String::as_str).collect();
        let mut examples: Vec<&AccentExample> = self.examples.iter().collect();
        examples.sort_by_cached_key(|e| {
            std::cmp::Reverse(english_words(&e.source).iter().filter(|w| wanted.contains(w.as_str())).count())
        });
        Self { lexicon, examples: examples.into_iter().take(EXAMPLES).cloned().collect(), ..self.clone() }
    }

    /// Compact (~150–250 token) dialect card for batch system prompts:
    /// concise guidance + 3 relevant examples + only lexicon terms appearing in `batch_text`.
    pub fn prompt_card(&self, batch_text: &str) -> String {
        let said = english_words(batch_text);
        let spaced = format!(" {} ", said.join(" "));
        let used = |e: &LexEntry| {
            let word = english_words(e.en.split('(').next().unwrap_or_default()).join(" ");
            !word.is_empty() && spaced.contains(&format!(" {word} "))
        };
        let mut out = format!("Dialect: {} ({})", self.name.trim(), self.locale.trim());
        if !self.system_guidance.trim().is_empty() {
            out.push('\n');
            out.push_str(self.system_guidance.trim());
        }
        let lex: Vec<String> = self
            .lexicon
            .iter()
            .filter(|e| used(e) && !e.to.trim().is_empty())
            .take(10)
            .map(|e| format!("{}={}", if e.en.is_empty() { &e.msa } else { &e.en }, e.to))
            .collect();
        if !lex.is_empty() {
            out.push_str(&format!("\nTerms: {}", lex.join(", ")));
        }
        if !self.markers.is_empty() {
            let sample: Vec<&str> = self.markers.iter().take(6).map(String::as_str).collect();
            out.push_str(&format!("\nMarkers: {}", sample.join("، ")));
        }
        if !self.avoid_phrases.is_empty() {
            let avoid: Vec<&str> = self.avoid_phrases.iter().take(4).map(String::as_str).collect();
            out.push_str(&format!("\nAvoid: {}", avoid.join("، ")));
        }
        let wanted: std::collections::HashSet<&str> = said.iter().filter(|w| w.len() > 3).map(String::as_str).collect();
        let mut examples: Vec<&AccentExample> = self.examples.iter().collect();
        examples.sort_by_cached_key(|e| {
            std::cmp::Reverse(english_words(&e.source).iter().filter(|w| wanted.contains(w.as_str())).count())
        });
        let picked: Vec<String> = examples
            .into_iter()
            .take(3)
            .map(|ex| format!("- {} => {}", ex.source.trim(), ex.target.trim()))
            .collect();
        if !picked.is_empty() {
            out.push_str(&format!("\nExamples:\n{}", picked.join("\n")));
        }
        out
    }

    /// Detailed validation catching schema errors, duplicate/conflicting markers,
    /// unusable tatweel markers, no-op lexicon entries, and examples containing forbidden words.
    pub fn validate_detailed(&self) -> Vec<String> {
        let mut issues = Vec::new();
        if self.schema_version != 1 {
            issues.push(format!("unsupported accent schema: {}", self.schema_version));
        }
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            issues.push("accent id and name are required".into());
        } else if !self
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        {
            issues.push("accent id must use lowercase ASCII letters, digits, '_' or '-'".into());
        }
        if self.locale.trim().is_empty() || self.locale.contains(' ') {
            issues.push(format!("invalid locale tag: {}", self.locale));
        }
        if self.system_guidance.trim().is_empty() {
            issues.push("accent system_guidance is required".into());
        }

        let mut seen_markers = std::collections::HashSet::new();
        for m in &self.markers {
            if m.trim().is_empty() {
                issues.push("empty entry in markers".into());
                continue;
            }
            if m.contains('\u{640}') {
                issues.push(format!("marker contains tatweel and will not match plain text: {m}"));
            }
            let norm = normalize_arabic_word(m);
            if !seen_markers.insert(norm) {
                issues.push(format!("duplicate marker (after normalization): {m}"));
            }
        }

        let mut seen_forbidden = std::collections::HashSet::new();
        for fb in &self.forbidden {
            if fb.trim().is_empty() {
                issues.push("empty entry in forbidden".into());
                continue;
            }
            if fb.contains('\u{640}') {
                issues.push(format!("forbidden word contains tatweel: {fb}"));
            }
            let norm = normalize_arabic_word(fb);
            if !seen_forbidden.insert(norm.clone()) {
                issues.push(format!("duplicate forbidden word (after normalization): {fb}"));
            }
            if seen_markers.contains(&norm) {
                issues.push(format!("word appears in both markers and forbidden: {fb}"));
            }
        }

        for entry in &self.lexicon {
            if entry.to.trim().is_empty() {
                issues.push(format!("lexicon entry missing target translation: {}", entry.en));
            } else if !entry.msa.trim().is_empty() && entry.msa.trim() == entry.to.trim() {
                issues.push(format!("no-op lexicon entry ({}: {} == {})", entry.en, entry.msa, entry.to));
            }
        }

        let is_eg = self.locale.ends_with("EG");
        for (i, ex) in self.examples.iter().enumerate() {
            if ex.source.trim().is_empty() || ex.target.trim().is_empty() {
                issues.push(format!("example #{} has empty source or target", i + 1));
                continue;
            }
            let target = if is_eg { strip_egyptian_face_idioms(&ex.target) } else { ex.target.clone() };
            for fb in &self.forbidden {
                if !fb.trim().is_empty() && has_arabic_word(&target, fb) {
                    issues.push(format!("example #{} contains forbidden word '{}': {}", i + 1, fb, ex.target));
                }
            }
        }
        issues
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err(format!(
                "unsupported accent schema: {}",
                self.schema_version
            ));
        }
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err("accent id and name are required".into());
        }
        if !self
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        {
            return Err("accent id must use lowercase ASCII letters, digits, '_' or '-'".into());
        }
        if self.locale.trim().is_empty() || self.locale.contains(' ') {
            return Err(format!("invalid locale tag: {}", self.locale));
        }
        if self.system_guidance.trim().is_empty() {
            return Err("accent system_guidance is required".into());
        }
        Ok(())
    }
}

/// The presets shipped with the app, so nothing else has to list them.
pub fn bundled_accents() -> Vec<AccentProfile> {
    macro_rules! files {
        ($($name:literal),*) => { [$(include_bytes!(concat!("../../../accents/", $name, ".json")).as_slice()),*] };
    }
    files!(
        "egyptian_cairene", "egyptian_warm", "alexandrian", "levantine", "refined_arabic", "direct_arabic",
        "modern_standard", "egyptian_street", "saidi", "gulf", "maghrebi_light", "classical_dramatic"
    )
    .iter()
    .filter_map(|raw| load_accent_json(raw).ok())
    .collect()
}

pub fn load_accent_json(raw: &[u8]) -> Result<AccentProfile, String> {
    let accent: AccentProfile = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    accent.validate()?;
    Ok(accent)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineContext {
    pub entry_key: String,
    pub speaker_id: Option<String>,
    pub scene_accent_override: Option<String>,
}

impl CharacterProfile {
    /// Build concise deterministic translation guidance for a character.
    pub fn prompt_guidance(
        &self,
        accent: Option<&AccentProfile>,
        scene_override: Option<&str>,
    ) -> String {
        let mut parts = Vec::new();
        if let Some(value) = scene_override
            .or_else(|| accent.map(|a| a.name.as_str()))
            .filter(|s| !s.trim().is_empty())
        {
            parts.push(format!("Dialect/accent: {}", value.trim()));
        }
        if let Some(accent) = accent {
            parts.push(accent.system_guidance.trim().to_owned());
            if !accent.preferred_phrases.is_empty() {
                parts.push(format!(
                    "Preferred dialect phrases (only where the meaning calls for them): {}",
                    accent.preferred_phrases.join(", ")
                ));
            }
            if !accent.avoid_phrases.is_empty() {
                parts.push(format!(
                    "Avoid dialect phrases or habits: {}",
                    accent.avoid_phrases.join(", ")
                ));
            }
            if !accent.grammar.is_empty() {
                parts.push(format!("Grammar:\n- {}", accent.grammar.join("\n- ")));
            }
            if !accent.lexicon.is_empty() {
                let words: Vec<String> = accent
                    .lexicon
                    .iter()
                    .map(|e| format!("{} = {}", if e.en.is_empty() { &e.msa } else { &e.en }, e.to))
                    .collect();
                parts.push(format!("Words of this dialect: {}", words.join("; ")));
            }
            if !accent.examples.is_empty() {
                let examples = accent
                    .examples
                    .iter()
                    .map(|example| {
                        let note = example
                            .note
                            .as_deref()
                            .filter(|n| !n.trim().is_empty())
                            .map(|n| format!(" ({})", n.trim()))
                            .unwrap_or_default();
                        format!("- {} -> {}{}", example.source, example.target, note)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                parts.push(format!(
                    "Examples of this voice (imitate the style, do not copy the words):\n{}",
                    examples
                ));
            }
        }
        if let Some(value) = self.register.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("Register: {}", value.trim()));
        }
        if let Some(value) = self.personality.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("Personality: {}", value.trim()));
        }
        if !self.preferred_terms.is_empty() {
            parts.push(format!(
                "Preferred terms: {}",
                self.preferred_terms.join(", ")
            ));
        }
        if !self.avoid.is_empty() {
            parts.push(format!("Avoid: {}", self.avoid.join(", ")));
        }
        parts.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translation_validator_preserves_placeholders_and_tags() {
        let source = TranslationEntry {
            key: "dialogue.1".into(),
            source: "<b>Hello {name}: {{item}}</b> %1$s has %d".into(),
            target: String::new(),
        };
        let translated = TranslationEntry {
            key: "dialogue.1".into(),
            source: source.source.clone(),
            target: "<b>مرحباً {name}: {{item}}</b> %1$s لديه %d".into(),
        };
        assert!(validate_translation(&source, &translated).is_empty());
    }

    #[test]
    fn translation_validator_reports_key_blank_and_token_changes() {
        let source = TranslationEntry {
            key: "line.1".into(),
            source: "Hi {name}, %s <i>now</i>".into(),
            target: String::new(),
        };
        let translated = TranslationEntry {
            key: "line.2".into(),
            source: source.source.clone(),
            target: "".into(),
        };
        let issues = validate_translation(&source, &translated);
        assert!(
            issues
                .iter()
                .any(|i| matches!(i, TranslationIssue::KeyChanged { .. }))
        );
        assert!(issues.contains(&TranslationIssue::EmptyTarget));
        assert!(issues.contains(&TranslationIssue::ProtectedTokensChanged));
    }

    #[test]
    fn game_text_keeps_markup_and_placeholders_whole() {
        let out = game_text("<b>مرحبا {player}</b> (%d)", 40);
        assert!(out.contains("<b>{player} ") && out.contains("</b>"), "{out}");
        assert!(out.contains("(%d)"), "{out}");
        assert!(out.find("(%d)").unwrap() < out.find("<b>").unwrap(), "trailing token should be on visual left in RTL: {out}");
        assert!(!out.contains('م'), "letters must be joined: {out}");
        assert_eq!(game_text("Plain {x} text", 4), "Plain {x} text");
    }

    #[test]
    fn game_text_wraps_before_reordering() {
        let out = game_text("واحد اثنان ثلاثة", 9);
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(lines, [visual_text("واحد"), visual_text("اثنان"), visual_text("ثلاثة")]);
        assert_eq!(visual_text("abc").as_str(), "abc");
    }

    #[test]
    fn identifiers_and_bare_placeholders_are_not_translatable() {
        for text in ["{0}/{1}", "100%", "ui/icons/a.png", "ITEM_NAME", "<br>"] {
            assert!(!has_translatable_text(text), "{text}");
        }
        assert!(has_translatable_text("Hi {name}"));
        assert!(has_translatable_text("Yes/No option"));
    }

    #[test]
    fn retry_policy_is_bounded_and_defaults_to_three_attempts() {
        assert_eq!(RetryPolicy::default().max_attempts(), 3);
        assert_eq!(RetryPolicy::new(0).max_attempts(), 1);
        assert_eq!(RetryPolicy::new(90).max_attempts(), 3);
    }
    #[test]
    fn scene_accent_overrides_character_default() {
        let profile = CharacterProfile {
            accent_id: Some("egyptian_cairene".into()),
            personality: Some("dry humor".into()),
            ..Default::default()
        };
        let accent = AccentProfile {
            schema_version: 1,
            id: "egyptian_cairene".into(),
            name: "مصري قاهري".into(),
            locale: "ar-EG".into(),
            summary: "مصري حضري".into(),
            system_guidance: "استخدم مصرياً حضرياً طبيعياً.".into(),
            preferred_phrases: vec![],
            avoid_phrases: vec![],
            examples: vec![],
            ..Default::default()
        };
        let guidance = profile.prompt_guidance(Some(&accent), Some("إسكندراني"));
        assert!(guidance.contains("Dialect/accent: إسكندراني"));
        assert!(!guidance.contains("Dialect/accent: مصري قاهري"));
        assert!(guidance.contains("Personality: dry humor"));
    }

    #[test]
    fn accent_voice_details_are_in_translation_guidance() {
        let accent = AccentProfile {
            schema_version: 1,
            id: "test_voice".into(),
            name: "Test dialect".into(),
            locale: "ar-EG".into(),
            summary: "Test".into(),
            system_guidance: "Use this dialect naturally.".into(),
            preferred_phrases: vec!["phrase A".into()],
            avoid_phrases: vec!["phrase B".into()],
            examples: vec![AccentExample {
                source: "Hello".into(),
                target: "مرحبا".into(),
                note: Some("warm".into()),
            }],
            ..Default::default()
        };
        let guidance = CharacterProfile::default().prompt_guidance(Some(&accent), None);
        assert!(guidance.contains("Preferred dialect phrases (only where the meaning calls for them): phrase A"));
        assert!(guidance.contains("Avoid dialect phrases or habits: phrase B"));
        assert!(guidance.contains("Hello -> مرحبا (warm)"));
    }

    #[test]
    fn accent_ids_are_safe_for_preset_filenames() {
        let mut accent = AccentProfile {
            schema_version: 1,
            id: "../bad".into(),
            name: "Name".into(),
            locale: "ar".into(),
            summary: "".into(),
            system_guidance: "Guidance".into(),
            preferred_phrases: vec![],
            avoid_phrases: vec![],
            examples: vec![],
            ..Default::default()
        };
        assert!(accent.validate().is_err());
        accent.id = "valid-accent_2".into();
        assert!(accent.validate().is_ok());
    }

    #[test]
    fn accent_assignment_uses_character_then_group_then_project_default() {
        let assignments = AccentAssignment {
            default_accent_id: Some("modern_standard".into()),
            group_accent_ids: BTreeMap::from([
                ("hunters".into(), "levantine".into()),
                ("villagers".into(), "egyptian_cairene".into()),
            ]),
            ..Default::default()
        };
        let mut character = CharacterProfile {
            groups: vec!["hunters".into()],
            ..Default::default()
        };
        assert_eq!(
            assignments.resolve_for(&character).as_deref(),
            Some("levantine")
        );
        character.accent_id = Some("alexandrian".into());
        assert_eq!(
            assignments.resolve_for(&character).as_deref(),
            Some("alexandrian")
        );
        character.accent_id = None;
        character.groups.clear();
        assert_eq!(
            assignments.resolve_for(&character).as_deref(),
            Some("modern_standard")
        );
    }

    #[test]
    fn accent_assignment_uses_first_matching_group_in_profile_order() {
        let assignments = AccentAssignment {
            default_accent_id: None,
            group_accent_ids: BTreeMap::from([
                ("hunters".into(), "levantine".into()),
                ("villagers".into(), "egyptian_cairene".into()),
            ]),
            ..Default::default()
        };
        let character = CharacterProfile {
            groups: vec!["villagers".into(), "hunters".into()],
            ..Default::default()
        };
        assert_eq!(
            assignments.resolve_for(&character).as_deref(),
            Some("egyptian_cairene")
        );
    }

    #[test]
    fn accent_assignment_respects_custom_priority_between_character_group_and_place() {
        let character = CharacterProfile {
            accent_id: Some("classical_dramatic".into()),
            groups: vec!["pirates".into()],
            place: Some("harbor".into()),
            ..Default::default()
        };
        let mut assignments = AccentAssignment {
            default_accent_id: Some("modern_standard".into()),
            group_accent_ids: BTreeMap::from([("pirates".into(), "egyptian_street".into())]),
            place_accent_ids: BTreeMap::from([("harbor".into(), "alexandrian".into())]),
            priority: vec!["character".into(), "group".into(), "place".into()],
        };
        assert_eq!(assignments.resolve_for(&character).as_deref(), Some("classical_dramatic"));

        assignments.priority = vec!["place".into(), "group".into(), "character".into()];
        assert_eq!(assignments.resolve_for(&character).as_deref(), Some("alexandrian"));

        assignments.priority = vec!["group".into(), "place".into(), "character".into()];
        assert_eq!(assignments.resolve_for(&character).as_deref(), Some("egyptian_street"));
    }

    #[test]
    fn bundled_accent_presets_load_and_validate() {
        for raw in [
            include_bytes!("../../../accents/alexandrian.json").as_slice(),
            include_bytes!("../../../accents/classical_dramatic.json").as_slice(),
            include_bytes!("../../../accents/direct_arabic.json").as_slice(),
            include_bytes!("../../../accents/egyptian_cairene.json").as_slice(),
            include_bytes!("../../../accents/egyptian_street.json").as_slice(),
            include_bytes!("../../../accents/egyptian_warm.json").as_slice(),
            include_bytes!("../../../accents/gulf.json").as_slice(),
            include_bytes!("../../../accents/levantine.json").as_slice(),
            include_bytes!("../../../accents/maghrebi_light.json").as_slice(),
            include_bytes!("../../../accents/modern_standard.json").as_slice(),
            include_bytes!("../../../accents/refined_arabic.json").as_slice(),
            include_bytes!("../../../accents/saidi.json").as_slice(),
        ] {
            let accent = load_accent_json(raw).expect("valid json");
            let detailed = accent.validate_detailed();
            assert!(detailed.is_empty(), "{}: {:?}", accent.id, detailed);
        }
        assert_eq!(bundled_accents().len(), 12);
    }

    #[test]
    fn prompt_card_is_compact_and_filters_lexicon() {
        let accent = bundled_accents().into_iter().find(|a| a.id == "egyptian_cairene").unwrap();
        let card = accent.prompt_card("Where are you going now? I need a good sword.");
        assert!(card.contains("now=دلوقتي"));
        assert!(card.contains("where=فين"));
        assert!(card.contains("good=كويس"));
        assert!(!card.contains("tomorrow=بكره"));
        assert!(card.chars().count() < 1100, "card too large: {} chars", card.chars().count());
    }

    #[test]
    fn validate_detailed_catches_conflicts_and_forbidden_examples() {
        let bad = AccentProfile {
            schema_version: 1,
            id: "test_bad".into(),
            name: "Bad".into(),
            locale: "ar-LB".into(),
            summary: "s".into(),
            system_guidance: "g".into(),
            markers: vec!["هالـ".into(), "أبغى".into(), "ابغى".into(), "شو".into()],
            forbidden: vec!["شو".into()],
            lexicon: vec![LexEntry { en: "here".into(), msa: "هنا".into(), to: "هنا".into() }],
            examples: vec![AccentExample { source: "Hi".into(), target: "شو هاد".into(), note: None }],
            ..Default::default()
        };
        let issues = bad.validate_detailed();
        assert!(issues.iter().any(|i| i.contains("tatweel")), "{issues:?}");
        assert!(issues.iter().any(|i| i.contains("duplicate marker")), "{issues:?}");
        assert!(issues.iter().any(|i| i.contains("both markers and forbidden")), "{issues:?}");
        assert!(issues.iter().any(|i| i.contains("no-op lexicon")), "{issues:?}");
        assert!(issues.iter().any(|i| i.contains("forbidden word 'شو'")), "{issues:?}");
    }

    #[test]
    fn sanitize_wiki_avatar_url_allows_only_trusted_https_hosts() {
        let ok_wikimedia = "https://upload.wikimedia.org/wikipedia/commons/thumb/a/ab/Hero.png/320px-Hero.png";
        let ok_fandom = "https://static.wikia.nocookie.net/silksong/images/a/a1/Hornet.png/revision/latest?cb=123";
        let ok_thumb = "https://thumb.wikimedia.org/wikipedia/commons/thumb/a/ab/Hornet.jpg/330px-Hornet.jpg";
        let ok_images = "https://images.wikia.com/game/images/char.png";
        let ok_vignette = "https://vignette.wikia.nocookie.net/game/images/char.png";
        assert_eq!(sanitize_wiki_avatar_url(ok_wikimedia).as_deref(), Some(ok_wikimedia));
        assert_eq!(sanitize_wiki_avatar_url(ok_thumb).as_deref(), Some(ok_thumb));
        assert_eq!(sanitize_wiki_avatar_url(&format!("  {ok_fandom}  ")).as_deref(), Some(ok_fandom));
        assert_eq!(sanitize_wiki_avatar_url(ok_images).as_deref(), Some(ok_images));
        assert_eq!(sanitize_wiki_avatar_url(ok_vignette).as_deref(), Some(ok_vignette));

        assert!(sanitize_wiki_avatar_url("http://upload.wikimedia.org/a.png").is_none());
        assert!(sanitize_wiki_avatar_url("javascript:alert(1)").is_none());
        assert!(sanitize_wiki_avatar_url("data:image/png;base64,AAAA").is_none());
        assert!(sanitize_wiki_avatar_url("https://evil.example/upload.wikimedia.org/a.png").is_none());
        assert!(sanitize_wiki_avatar_url("https://upload.wikimedia.org.evil.example/a.png").is_none());
        assert!(sanitize_wiki_avatar_url("https://upload.wikimedia.org@evil.example/a.png").is_none());
        assert!(sanitize_wiki_avatar_url("https://upload.wikimedia.org:8443/a.png").is_none());
        assert!(sanitize_wiki_avatar_url(&format!("https://upload.wikimedia.org/{}", "a".repeat(500))).is_none());
    }

    #[test]
    fn character_profile_backward_compatible_with_missing_avatar_and_samples() {
        let legacy_json = r#"{
            "id": "hornet",
            "source_names": ["Hornet"],
            "localized_name": "هورنيت",
            "gender": "female",
            "accent_id": "direct_arabic",
            "groups": [],
            "register": null,
            "personality": null,
            "preferred_terms": [],
            "avoid": [],
            "examples": []
        }"#;
        let parsed: CharacterProfile = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.avatar_url, None);
        assert!(parsed.dialogue_samples.is_empty());
        let reserialized = serde_json::to_string(&parsed).unwrap();
        assert!(!reserialized.contains("avatar_url"));
        assert!(!reserialized.contains("dialogue_samples"));
    }

    #[test]
    fn game_text_keeps_rtl_sentence_order_and_valid_markup_pairs() {
        let shaped = game_text("تحتاج <b>5 عملات</b> لفتح البوابة", 0);
        let open_pos = shaped.find("<b>").expect("<b> present");
        let close_pos = shaped.find("</b>").expect("</b> present");
        assert!(open_pos < close_pos, "opening tag must precede closing tag in visual stream: {shaped}");
        let start_word = visual_line("تحتاج");
        let end_word = visual_line("البوابة");
        let start_pos = shaped.find(&start_word).expect("first word present");
        let end_pos = shaped.find(&end_word).expect("last word present");
        // In visual LTR order of an RTL sentence, the logical last word appears first (leftmost)
        // and the logical first word appears last (rightmost).
        assert!(end_pos < open_pos && close_pos < start_pos, "sentence order broken around tags: {shaped}");
    }
}
