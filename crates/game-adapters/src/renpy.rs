//! Ren'Py scripts. The key of a line is its original text, because that is how
//! `translate <language> strings` finds what to replace.
use game_translation_pack::OutputFile;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
};

const FILES: [&str; 3] = ["lab_strings.rpy", "lab_setup.rpy", "lab_font.ttf"];

/// Statements whose text is code, not something the player reads.
const STATEMENTS: [&str; 37] = [
    "translate", "old", "new", "voice", "label", "scene", "show", "hide", "play", "stop", "queue", "define",
    "default", "init", "python", "if", "elif", "else", "while", "for", "menu", "return", "jump", "call",
    "image", "transform", "style", "screen", "import", "from", "font", "add", "use", "key", "style_prefix", "style_group", "id",
];

/// Splits `"text" rest`; the text keeps its escapes.
fn quoted(text: &str) -> Option<(&str, &str)> {
    let body = text.strip_prefix('"')?;
    let mut escaped = false;
    for (at, c) in body.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some((&body[..at], &body[at + 1..])),
            _ => {}
        }
    }
    None
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            },
            other => out.push(other),
        }
    }
    out
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"").replace('\r', "").replace('\n', "\\n").replace('\t', "\\t")
}

/// A dialogue line or menu choice: `e happy "Hi"`, `"Hi"`, `"Yes" if ready:`.
/// Returns who says it (a `define`d tag, `"Name` when written out, or empty) and the text.
fn said(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    let start = line.find('"')?;
    let speaker = line[..start].trim();
    let first = speaker.split_whitespace().next().unwrap_or_default();
    let name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | ' ' | '-' | '@');
    if STATEMENTS.contains(&first) || !speaker.chars().all(name) {
        return None;
    }
    let (mut text, mut rest) = quoted(&line[start..])?;
    let mut who = first.to_owned();
    // `"Eileen" "Hello"`: the first string names the speaker.
    if speaker.is_empty() {
        if let Some((said, after)) = quoted(rest.trim_start()) {
            who = format!("\"{}", unescape(text));
            (text, rest) = (said, after);
        }
    }
    let rest = rest.trim();
    // Screen text is followed by any number of properties.
    let ends = matches!(speaker, "text" | "textbutton")
        || rest.is_empty()
        || [":", "if ", "with ", "id ", "nointeract", "("].iter().any(|s| rest.starts_with(s));
    // Ren'Py joins runs of spaces in dialogue before it looks for a translation.
    let text = text.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    (ends && !text.is_empty()).then(|| (who, unescape(&text)))
}

/// Collects `define e = Character("Eileen")` and its `$` / `python:` forms as tag to name.
pub(crate) fn defines(raw: &[u8], names: &mut HashMap<String, String>) {
    for line in String::from_utf8_lossy(raw).lines() {
        let Some((left, right)) = line.trim().split_once('=') else { continue };
        let right = right.trim_start();
        let Some(argument) = right.strip_prefix("Character(").or_else(|| right.strip_prefix("DynamicCharacter(")) else { continue };
        let argument = argument.trim_start();
        let argument = argument.strip_prefix("_(").unwrap_or(argument);
        let Some(mark) = argument.chars().next().filter(|c| matches!(c, '"' | '\'')) else { continue };
        let Some((name, _)) = argument[1..].split_once(mark) else { continue };
        // `[player]` is filled in by the game, so it names nobody yet.
        if let Some(tag) = left.split_whitespace().last().filter(|_| !name.trim().is_empty() && !name.contains(['[', '{'])) {
            names.insert(tag.to_owned(), name.trim().to_owned());
        }
    }
}

/// `(original, text)` pairs. In `tl/<language>` files the text is that
/// language's translation; elsewhere both are the original.
pub(crate) fn lines(raw: &[u8]) -> Vec<(String, String)> {
    spoken_lines(raw).into_iter().map(|(old, text, _)| (old, text)).collect()
}

/// [`lines`] with the speaker of each, as `said` reports it.
pub(crate) fn spoken_lines(raw: &[u8]) -> Vec<(String, String, String)> {
    let text = String::from_utf8_lossy(raw);
    let mut found = Vec::new();
    let mut original = None;
    let mut in_translation = false;
    // Indentation of the `python:` header whose block we are in.
    let mut python = None;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim();
        if !line.starts_with([' ', '\t', '#']) && !trimmed.is_empty() {
            in_translation = trimmed.starts_with("translate ");
        }
        if in_translation {
            if let Some((old, _)) = trimmed.strip_prefix("old ").and_then(|t| quoted(t.trim())) {
                original = Some((unescape(old), String::new()));
            } else if let Some((new, _)) = trimmed.strip_prefix("new ").and_then(|t| quoted(t.trim())) {
                found.extend(original.take().map(|(old, who)| (old, unescape(new), who)));
            } else if let Some(comment) = trimmed.strip_prefix('#') {
                original = said(comment).map(|(who, old)| (old, who)).or(original);
            } else if let Some((_, new)) = said(trimmed) {
                found.extend(original.take().map(|(old, who)| (old, new, who)));
            }
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if !trimmed.is_empty() && python.is_some_and(|header| indent <= header) {
            python = None;
        }
        let first = trimmed.split([' ', ':']).next().unwrap_or_default();
        if python.is_none() && trimmed.ends_with(':') && (first == "python" || first == "init" && trimmed.contains("python")) {
            python = Some(indent);
        }
        let mut marked = false;
        let mut rest = trimmed;
        while let Some(at) = rest.find("_(\"") {
            let Some((text, tail)) = quoted(&rest[at + 2..]) else { break };
            found.push((unescape(text), unescape(text), String::new()));
            marked = true;
            rest = tail;
        }
        // Inside Python only marked strings are text.
        if !marked && python.is_none() {
            found.extend(said(trimmed).map(|(who, text)| (text.clone(), text, who)));
        }
    }
    found
}

/// One file with every string: Ren'Py stops when two files translate the same one.
pub(crate) fn build(
    root: &Path, language: &str, texts: &BTreeMap<&str, String>, font: Option<&[u8]>,
) -> Result<Vec<OutputFile>, String> {
    let language = language.replace('-', "_");
    let folder = format!("game/tl/{language}");
    if let Ok(items) = fs::read_dir(root.join(&folder)) {
        let ours = |name: String| FILES.contains(&name.trim_end_matches('c'));
        if items.flatten().any(|i| !ours(i.file_name().to_string_lossy().into_owned())) {
            return Err(format!("the game already has a translation called {language}; use a new language name"));
        }
    }
    let mut strings = format!("translate {language} strings:\n");
    for (old, new) in texts {
        strings.push_str(&format!("\n    old \"{}\"\n    new \"{}\"\n", escape(old), escape(new)));
    }
    let mut setup = format!("init 999 python:\n    config.language = \"{language}\"\n    config.rtl = True\n");
    let mut files = vec![(FILES[0], strings.into_bytes())];
    if let Some(font) = font {
        let path = format!("tl/{language}/{}", FILES[2]);
        setup.push_str(&format!("\ntranslate {language} style default:\n    font \"{path}\"\n\ntranslate {language} python:\n"));
        for name in ["text_font", "name_text_font", "interface_text_font", "button_text_font", "choice_button_text_font"] {
            setup.push_str(&format!("    gui.{name} = \"{path}\"\n"));
        }
        files.push((FILES[2], font.to_vec()));
    }
    files.push((FILES[1], setup.into_bytes()));
    Ok(files
        .into_iter()
        .map(|(name, bytes)| OutputFile { path: format!("{folder}/{name}"), original: None, bytes })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogue_choices_and_marked_strings_are_found() {
        let script = "define e = Character(\"Eileen\")\nlabel start:\n    # \"note\"\n    e happy \"Hi,   \\\"you\\\"\\n!\"\n    \"Narrator\"\n    play music \"a.ogg\"\n    menu:\n        \"Yes\" if ready:\n            jump x\n    textbutton _(\"Load\") action Show(\"load\")\n    $ x = \"code\"\n";
        let texts: Vec<_> = lines(script.as_bytes()).into_iter().map(|(_, t)| t).collect();
        assert_eq!(texts, ["Hi, \"you\"\n!", "Narrator", "Yes", "Load"]);
    }

    #[test]
    fn existing_translations_pair_the_original_with_their_text() {
        let script = "translate russian start_1:\n\n    # e \"Hi\"\n    e \"Привет\"\n\ntranslate russian strings:\n\n    old \"Load\"\n    new \"Загрузка\"\n";
        let expected = [("Hi", "Привет"), ("Load", "Загрузка")].map(|(a, b)| (a.to_owned(), b.to_owned()));
        assert_eq!(lines(script.as_bytes()), expected);
    }
}
