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
    if protected_tokens(&source.source) != protected_tokens(&translated.target) {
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
/// Markup keeps its place and placeholders stay intact.
pub fn game_text(text: &str, width: usize) -> String {
    if !text.contains(is_arabic) {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut copied = 0;
    for (start, end) in protected_spans(text) {
        if text[start..].starts_with('<') {
            push_game_segment(&mut out, &text[copied..start], width);
            out.push_str(&text[start..end]);
            copied = end;
        }
    }
    push_game_segment(&mut out, &text[copied..], width);
    out
}

fn push_game_segment(out: &mut String, segment: &str, width: usize) {
    // Each placeholder becomes one private-use character so reordering cannot
    // split it; that range holds 6400 characters.
    const FIRST: u32 = 0xE000;
    let spans = protected_spans(segment);
    let mut plain = String::new();
    let mut copied = 0;
    for (index, (start, end)) in spans.iter().enumerate().take(6400) {
        plain.push_str(&segment[copied..*start]);
        plain.extend(char::from_u32(FIRST + index as u32));
        copied = *end;
    }
    plain.push_str(&segment[copied..]);
    let mut lines = Vec::new();
    for line in plain.split('\n') {
        let mut current = String::new();
        for word in line.split(' ') {
            if !current.trim().is_empty()
                && width > 0
                && current.chars().count() + 1 + word.chars().count() > width
            {
                lines.push(std::mem::take(&mut current));
            } else if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
        lines.push(current);
    }
    for c in lines.iter().map(|l| visual_line(l)).collect::<Vec<_>>().join("\n").chars() {
        match (c as u32).checked_sub(FIRST).and_then(|i| spans.get(i as usize)) {
            Some((start, end)) => out.push_str(&segment[*start..*end]),
            None => out.push(c),
        }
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
        i += text[i..].chars().next().unwrap().len_utf8();
    }
    tokens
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
    while i < bytes.len() && b"-+ #0'".contains(&bytes[i]) {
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
    pub register: Option<String>,
    pub personality: Option<String>,
    pub preferred_terms: Vec<String>,
    pub avoid: Vec<String>,
    pub examples: Vec<String>,
}

/// Project-wide accent defaults. Resolution precedence is character, then the
/// first assigned group in `CharacterProfile::groups`, then project default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentAssignment {
    #[serde(default)]
    pub default_accent_id: Option<String>,
    #[serde(default)]
    pub group_accent_ids: BTreeMap<String, String>,
}

impl AccentAssignment {
    pub fn resolve_for(&self, character: &CharacterProfile) -> Option<String> {
        character
            .accent_id
            .as_ref()
            .filter(|id| !id.trim().is_empty())
            .cloned()
            .or_else(|| {
                character
                    .groups
                    .iter()
                    .find_map(|group| self.group_accent_ids.get(group).cloned())
            })
            .or_else(|| self.default_accent_id.clone())
    }
}

/// A user-editable style preset stored as `accents/<id>.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentExample {
    pub source: String,
    pub target: String,
    pub note: Option<String>,
}

impl AccentProfile {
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
                    "Preferred dialect phrases: {}",
                    accent.preferred_phrases.join(", ")
                ));
            }
            if !accent.avoid_phrases.is_empty() {
                parts.push(format!(
                    "Avoid dialect phrases or habits: {}",
                    accent.avoid_phrases.join(", ")
                ));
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
                        format!("{} -> {}{}", example.source, example.target, note)
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                parts.push(format!(
                    "Dialect examples (style references, do not copy blindly): {}",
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
        assert!(out.starts_with("<b>{player} ") && out.contains("</b>"), "{out}");
        assert!(out.contains("(%d)"), "{out}");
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
        };
        let guidance = CharacterProfile::default().prompt_guidance(Some(&accent), None);
        assert!(guidance.contains("Preferred dialect phrases: phrase A"));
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
    fn bundled_accent_presets_load_and_validate() {
        for raw in [
            include_bytes!("../../../accents/alexandrian.json").as_slice(),
            include_bytes!("../../../accents/egyptian_cairene.json").as_slice(),
            include_bytes!("../../../accents/levantine.json").as_slice(),
            include_bytes!("../../../accents/modern_standard.json").as_slice(),
        ] {
            assert!(load_accent_json(raw).is_ok());
        }
    }
}
