//! Loose localization formats. One visitor drives both extraction and
//! patching, so a key read from a file always addresses the same line in it.
use std::collections::HashMap;

pub const EXTENSIONS: [&str; 6] = ["json", "csv", "xml", "po", "ini", "lang"];

/// Receives `(key, text)` and returns the replacement, if any.
type Visit<'a> = dyn FnMut(&str, &str) -> Option<String> + 'a;

pub fn transform(ext: &str, raw: &[u8], visit: &mut Visit) -> Result<Vec<u8>, String> {
    const BOM: &str = "\u{feff}";
    let text = std::str::from_utf8(raw).map_err(|_| "file is not UTF-8 text")?;
    let (bom, body) = match text.strip_prefix(BOM) {
        Some(body) => (BOM, body),
        None => ("", text),
    };
    let out = match ext {
        "json" => json(body, visit)?,
        "csv" => csv(body, visit)?,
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

/// First column is the key, second column is the text, first row is the header.
fn csv(body: &str, visit: &mut Visit) -> Result<String, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(body.as_bytes());
    let terminator = if body.contains("\r\n") {
        csv::Terminator::CRLF
    } else {
        csv::Terminator::Any(b'\n')
    };
    let mut writer = csv::WriterBuilder::new()
        .flexible(true)
        .terminator(terminator)
        .from_writer(Vec::new());
    for (row, record) in reader.records().enumerate() {
        let mut cells: Vec<String> =
            record.map_err(|e| e.to_string())?.iter().map(str::to_owned).collect();
        if row > 0 && cells.len() >= 2 && !cells[0].trim().is_empty() {
            if let Some(new) = visit(cells[0].trim(), &cells[1]) {
                cells[1] = new;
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
}
