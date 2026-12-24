//! Loose localization formats. One visitor drives both extraction and
//! patching, so a key read from a file always addresses the same line in it.
use std::collections::HashMap;

pub const EXTENSIONS: [&str; 6] = ["json", "csv", "xml", "po", "ini", "lang"];

/// Receives `(key, text)` and returns the replacement, if any.
type Visit<'a> = dyn FnMut(&str, &str) -> Option<String> + 'a;

/// Guess the format of text that has no file name to tell it.
pub fn sniff(text: &str) -> Option<&'static str> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with(['{', '[']) {
        return serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok().then_some("json");
    }
    if text.starts_with('<') {
        return Some("xml");
    }
    if text.starts_with("msgid ") || text.contains("\nmsgid ") {
        return Some("po");
    }
    if is_table(text) {
        return Some("csv");
    }
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(['#', ';', '/', '['])).take(20).peekable();
    lines.peek()?;
    lines.all(|l| l.split_once('=').is_some_and(|(k, _)| !k.trim().is_empty() && k.len() < 200)).then_some("ini")
}

fn delimiter(body: &str) -> u8 {
    let header = body.lines().next().unwrap_or_default();
    *[b'\t', b';', b','].iter().find(|d| header.contains(**d as char)).unwrap_or(&b',')
}

fn header(body: &str) -> Vec<String> {
    let body = body.trim_start_matches('\u{feff}');
    let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true).delimiter(delimiter(body)).from_reader(body.as_bytes());
    let mut record = csv::StringRecord::new();
    let _ = reader.read_record(&mut record);
    record.iter().map(|cell| cell.trim().to_owned()).collect()
}

fn is_table(body: &str) -> bool {
    let header = header(body);
    header.len() >= 2 && matches!(header[0].to_lowercase().as_str(), "key" | "keys" | "id" | "string_id" | "stringid" | "")
}

/// Languages of a table with one column for each, such as `key,en,fr`.
pub fn table_languages(body: &str) -> Vec<String> {
    let is_code = |cell: &String| crate::is_language_code(cell.split([' ', '(', '[']).next().unwrap_or_default());
    if is_table(body) { header(body).into_iter().skip(1).filter(is_code).collect() } else { Vec::new() }
}

/// Reads one language column and writes another, which is added when missing.
pub fn table(raw: &[u8], source: &str, target: &str, visit: &mut Visit) -> Result<Vec<u8>, String> {
    let text = std::str::from_utf8(raw).map_err(|_| "file is not UTF-8 text")?;
    let body = text.trim_start_matches('\u{feff}');
    let out = csv(body, Some((source, target)), visit)?;
    Ok(format!("{}{out}", &text[..text.len() - body.len()]).into_bytes())
}

pub fn transform(ext: &str, raw: &[u8], visit: &mut Visit) -> Result<Vec<u8>, String> {
    const BOM: &str = "\u{feff}";
    let text = std::str::from_utf8(raw).map_err(|_| "file is not UTF-8 text")?;
    let (bom, body) = match text.strip_prefix(BOM) {
        Some(body) => (BOM, body),
        None => ("", text),
    };
    let out = match ext {
        "json" => json(body, visit)?,
        "csv" => csv(body, None, visit)?,
        "xml" => xml(body, visit)?,
        "po" => po(body, visit),
        "ini" | "lang" => key_value(body, ext == "ini", visit),
        _ => return Err(format!("unsupported text format: {ext}")),
    };
    Ok(format!("{bom}{out}").into_bytes())
}

fn json(body: &str, visit: &mut Visit) -> Result<String, String> {
    fn walk(value: &mut serde_json::Value, key: &str, visit: &mut Visit) {
        match value {
            serde_json::Value::String(text) => {
                if let Some(new) = visit(key, text) {
                    *text = new;
                }
            }
            serde_json::Value::Object(map) => {
                for (name, child) in map.iter_mut() {
                    let path = if key.is_empty() { name.clone() } else { format!("{key}.{name}") };
                    walk(child, &path, visit);
                }
            }
            serde_json::Value::Array(items) => {
                for (index, child) in items.iter_mut().enumerate() {
                    walk(child, &format!("{key}[{index}]"), visit);
                }
            }
            _ => {}
        }
    }
    let mut value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    walk(&mut value, "", visit);
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}

/// The first column is the key and the first row the header. Without language
/// columns the text is in the second column.
fn csv(body: &str, columns: Option<(&str, &str)>, visit: &mut Visit) -> Result<String, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter(body))
        .from_reader(body.as_bytes());
    let terminator = if body.contains("\r\n") {
        csv::Terminator::CRLF
    } else {
        csv::Terminator::Any(b'\n')
    };
    let mut writer = csv::WriterBuilder::new()
        .flexible(true)
        .delimiter(delimiter(body))
        .terminator(terminator)
        .from_writer(Vec::new());
    let (mut from, mut to, mut added) = (1, 1, false);
    for (row, record) in reader.records().enumerate() {
        let mut cells: Vec<String> =
            record.map_err(|e| e.to_string())?.iter().map(str::to_owned).collect();
        if row == 0 {
            if let Some((source, target)) = columns {
                let find = |code: &str| cells.iter().position(|c| c.trim().eq_ignore_ascii_case(code));
                from = find(source).ok_or("the source language column is missing")?;
                to = find(target).unwrap_or(cells.len());
                added = to == cells.len();
                if added {
                    cells.push(target.to_owned());
                }
            }
        } else if cells.len() > from && !cells[0].trim().is_empty() {
            let new = visit(cells[0].trim(), &cells[from]);
            // A new column shows the source text until a line is translated.
            if let Some(text) = new.or_else(|| added.then(|| cells[from].clone())) {
                if cells.len() <= to {
                    cells.resize(to + 1, String::new());
                }
                cells[to] = text;
            }
        }
        writer.write_record(&cells).map_err(|e| e.to_string())?;
    }
    let bytes = writer.into_inner().map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

fn xml(body: &str, visit: &mut Visit) -> Result<String, String> {
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc =
        roxmltree::Document::parse_with_options(body, options).map_err(|e| e.to_string())?;
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = String::with_capacity(body.len());
    let mut copied = 0;
    for node in doc.descendants().filter(|n| n.is_text()) {
        let Some(parent) = node.parent_element() else { continue };
        if parent.children().count() != 1 || node.text().is_none_or(|t| t.trim().is_empty()) {
            continue;
        }
        let name = ["name", "id", "key"]
            .iter()
            .find_map(|a| parent.attribute(*a))
            .unwrap_or(parent.tag_name().name());
        let count = seen.entry(name.to_owned()).or_default();
        *count += 1;
        let key = if *count == 1 { name.to_owned() } else { format!("{name}#{count}") };
        if let Some(new) = visit(&key, node.text().unwrap_or_default()) {
            out.push_str(&body[copied..node.range().start]);
            out.push_str(&new.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
            copied = node.range().end;
        }
    }
    out.push_str(&body[copied..]);
    Ok(out)
}

/// `key=value` lines. Everything except the value is kept byte for byte.
fn key_value(body: &str, ini: bool, visit: &mut Visit) -> String {
    let mut out = String::with_capacity(body.len());
    let mut section = String::new();
    for line in body.split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        let trimmed = content.trim();
        if ini && trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = format!("{}.", &trimmed[1..trimmed.len() - 1]);
        }
        let comment = trimmed.is_empty()
            || ["#", "//", ";", "["].iter().any(|mark| trimmed.starts_with(mark));
        let Some((name, value)) = content.split_once('=').filter(|_| !comment) else {
            out.push_str(line);
            continue;
        };
        // Bedrock `.lang` files append translator notes as "\t## note".
        let value = &value[..value.find("\t#").unwrap_or(value.len())];
        let text = if ini { value.trim() } else { value };
        match visit(&format!("{section}{}", name.trim()), text) {
            Some(new) => {
                let start = name.len() + 1 + if ini { value.len() - value.trim_start().len() } else { 0 };
                out.push_str(&line[..start]);
                out.push_str(&new.replace("\r\n", "\\n").replace('\n', "\\n"));
                out.push_str(&line[start + text.len()..]);
            }
            None => out.push_str(line),
        }
    }
    out
}

fn po_unquote(line: &str) -> String {
    let inner = line.trim();
    let inner = inner.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or("");
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some(other) => other,
                None => '\\',
            },
            other => other,
        });
    }
    out
}

fn po_quote(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("\"{escaped}\"")
}

/// Plural entries (`msgstr[n]`) are kept unchanged.
fn po(body: &str, visit: &mut Visit) -> String {
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = body.lines().collect();
    // Joins a keyword line and its continuation strings; returns the next index.
    let read = |start: usize, keyword: &str| {
        let mut text = po_unquote(&lines[start][keyword.len()..]);
        let mut next = start + 1;
        while next < lines.len() && lines[next].trim_start().starts_with('"') {
            text.push_str(&po_unquote(lines[next]));
            next += 1;
        }
        (text, next)
    };
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let (mut context, mut id) = (String::new(), String::new());
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        let mut next = at + 1;
        let mut replacement = None;
        if line.trim().is_empty() {
            context.clear();
            id.clear();
        } else if line.starts_with("msgctxt ") {
            (context, next) = read(at, "msgctxt ");
        } else if line.starts_with("msgid ") {
            (id, next) = read(at, "msgid ");
        } else if line.starts_with("msgstr ") {
            let (text, end) = read(at, "msgstr ");
            next = end;
            if !id.is_empty() {
                let key = if context.is_empty() {
                    id.clone()
                } else {
                    format!("{context}\u{4}{id}")
                };
                replacement = visit(&key, if text.is_empty() { &id } else { &text });
            }
        }
        match replacement {
            Some(new) => out.push(format!("msgstr {}", po_quote(&new))),
            None => out.extend(lines[at..next].iter().map(|l| l.to_string())),
        }
        at = next;
    }
    let mut text = out.join(newline);
    if body.ends_with('\n') {
        text.push_str(newline);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(ext: &str, source: &str, key: &str, text: &str, expected: &str) {
        let mut found = Vec::new();
        let same = transform(ext, source.as_bytes(), &mut |k, t| {
            found.push((k.to_owned(), t.to_owned()));
            None
        });
        assert!(found.contains(&(key.into(), text.into())), "{ext}: {found:?}");
        assert!(same.is_ok());
        let out = transform(ext, source.as_bytes(), &mut |k, _| (k == key).then(|| "أهلاً & <b>".into()));
        assert_eq!(String::from_utf8(out.unwrap()).unwrap(), expected, "{ext}");
    }

    #[test]
    fn every_format_patches_only_the_addressed_line() {
        check(
            "json", r#"{"z":{"b":["Hi","Bye"]},"a":1}"#, "z.b[1]", "Bye",
            "{\n  \"z\": {\n    \"b\": [\n      \"Hi\",\n      \"أهلاً & <b>\"\n    ]\n  },\n  \"a\": 1\n}",
        );
        check("csv", "key,en,fr\nk1,\"Hi, you\",Salut\n", "k1", "Hi, you", "key,en,fr\nk1,أهلاً & <b>,Salut\n");
        check(
            "xml", "<r><s name=\"a\">Hi</s>\n<s>One</s><s>Two</s></r>", "s#2", "Two",
            "<r><s name=\"a\">Hi</s>\n<s>One</s><s>أهلاً &amp; &lt;b&gt;</s></r>",
        );
        check(
            "lang", "\u{feff}## note\r\nmenu.play=Play\t## btn\r\nx=1\r\n", "menu.play", "Play",
            "\u{feff}## note\r\nmenu.play=أهلاً & <b>\t## btn\r\nx=1\r\n",
        );
        check(
            "ini", "[UI]\nplay = Play\n[B]\nplay = No\n", "UI.play", "Play",
            "[UI]\nplay = أهلاً & <b>\n[B]\nplay = No\n",
        );
        check(
            "po", "msgid \"\"\nmsgstr \"H: 1\\n\"\n\nmsgctxt \"c\"\nmsgid \"Hi\"\nmsgstr \"\"\n", "c\u{4}Hi", "Hi",
            "msgid \"\"\nmsgstr \"H: 1\\n\"\n\nmsgctxt \"c\"\nmsgid \"Hi\"\nmsgstr \"أهلاً & <b>\"\n",
        );
    }

    #[test]
    fn tables_hold_one_column_for_each_language() {
        let source = "keys,en,fr\nk1,Hi,Salut\nk2,Bye,Adieu\n";
        assert_eq!(table_languages(source), ["en", "fr"]);
        assert!(table_languages("key,width\na,1\n").is_empty());
        let edit = |target| {
            let out = table(source.as_bytes(), "en", target, &mut |k, t| (k == "k1" && t == "Hi").then(|| "أهلاً".into()));
            String::from_utf8(out.unwrap()).unwrap()
        };
        assert_eq!(edit("fr"), "keys,en,fr\nk1,Hi,أهلاً\nk2,Bye,Adieu\n");
        assert_eq!(edit("ar"), "keys,en,fr,ar\nk1,Hi,Salut,أهلاً\nk2,Bye,Adieu,Bye\n");
    }

    #[test]
    fn formats_are_recognized_from_the_text() {
        for (text, expected) in [
            ("{\"a\":1}", Some("json")), ("\u{feff}<r/>", Some("xml")), ("key\ten\na\tHi", Some("csv")),
            ("a=1\nb = two", Some("ini")), ("msgid \"a\"\nmsgstr \"\"", Some("po")), ("{name} said hi", None), ("plain text", None),
        ] {
            assert_eq!(sniff(text), expected, "{text}");
        }
    }
}
