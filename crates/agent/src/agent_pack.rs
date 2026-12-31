//! External AI Agent Pack Bridge: export clean sharded TSV/JSON packs with
//! glossary, characters, and dialect cards so external coding agents (Claude
//! Code, Gemini CLI, Antigravity, Codex) can translate large scripts in minutes
//! and re-import them with full Studio QA validation.

use crate::{
    Job, Line, allowed_latin_names, natural_key, resolve_line_meta, split_wrapping,
    validate_line_qa, without_marks,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
};

const DEFAULT_SHARD_LINES: usize = 200;
const TSV_HEADER: &str = "id\tkey\tspeaker\tdialect\tcontext\tsource\ttranslation";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPackExport {
    pub out_dir: String,
    pub shard_count: usize,
    pub total_lines: usize,
    pub dialects: Vec<String>,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedLine {
    pub entry_index: usize,
    pub key: String,
    pub translation: String,
    pub passed: bool,
    pub issues: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPackImport {
    pub entries: Vec<ImportedLine>,
    pub imported: usize,
    pub passed: usize,
    pub needs_review: usize,
    pub skipped: usize,
    pub warnings: Vec<String>,
}

/// Escapes tabs, carriage returns, newlines, and backslashes for single-line TSV cells.
pub fn tsv_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

/// Reverses [`tsv_escape`] cleanly (preserving unrecognized escapes literally).
pub fn tsv_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn safe_slug(text: &str) -> String {
    let slug: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('_');
    if trimmed.is_empty() { "default".into() } else { trimmed.to_owned() }
}

fn build_instructions(
    game: &str,
    total_lines: usize,
    shard_count: usize,
    dialects: &[String],
    notes: &str,
) -> String {
    let dialect_list = if dialects.is_empty() {
        "- (default game style)".to_owned()
    } else {
        dialects
            .iter()
            .map(|d| format!("- `{d}` -> see `dialects/{d}.json`"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let notes_section = if notes.trim().is_empty() {
        String::new()
    } else {
        format!("\n## Project Notes\n{}\n", notes.trim())
    };
    format!(
        "# External Agent Translation Pack — {game}\n\n\
         This pack contains **{total_lines} lines** split across **{shard_count} TSV shard(s)** in `shards/`.\n\
         You can translate shards in parallel (e.g. multiple subagents or one shard at a time), then re-import this folder into Game Translation Lab.\n\n\
         ## Files in This Pack\n\
         - `shards/*.tsv` — Edit the `translation` column (column 7) in place.\n\
         - `dialects/<id>.json` — Full style rules, lexicon, markers, and examples for each dialect used in this pack.\n\
         - `characters.json` — Speaking characters (Arabic names, genders, roles, bios, groups).\n\
         - `glossary.json` — Fixed terminology to use consistently.\n\
         - `manifest.json` — Pack metadata and shard inventory.\n\n\
         ## Dialects Used\n\
         {dialect_list}\n\
         {notes_section}\n\
         ## TSV Format & Escaping Rules (CRITICAL)\n\
         - Columns: `id<TAB>key<TAB>speaker<TAB>dialect<TAB>context<TAB>source<TAB>translation`\n\
         - **NEVER modify** columns 1–6 (`id`, `key`, `speaker`, `dialect`, `context`, `source`) or reorder/remove the header.\n\
         - Fill ONLY column 7 (`translation`).\n\
         - Keep every entry on **one physical line**: encode line breaks as `\\n`, carriage returns as `\\r`, tabs as `\\t`, and literal backslashes as `\\\\`.\n\n\
         ## Arabic Localization & QA Rules\n\
         1. Translate naturally into the exact dialect listed in the `dialect` column (refer to `dialects/<id>.json`), never word-for-word.\n\
         2. Copy EVERY placeholder, format code, escape sequence, and markup tag (`{{name}}`, `%s`, `<b>`, `<page>`, `<hpage>`, `<br>`, `[player]`, `\\C[2]`, `\\.`, `CC:`, `NO_CC:`) **exactly** and with the same multiplicity.\n\
         3. For `<hpage>` conversations, lines after `<hpage>` are the player speaking (use the player character's voice from `characters.json`).\n\
         4. Write **no diacritics (tashkeel)** (game fonts often break on vowel marks).\n\
         5. Match speaker gender (from `characters.json`) and listener gender when known.\n\
         6. Transliterate names of characters/places/items into Arabic per `characters.json` and `glossary.json`; leave no stray English words except brand names or glossary-preserved terms.\n\
         7. Verify before finishing: every shard still has the exact same row count, 7 tab-separated columns per row, and zero dropped placeholders.\n"
    )
}

/// Exports selected `job.todo` lines into a sharded external-agent translation pack.
pub fn export_agent_pack(
    job: &Job,
    out_dir: &Path,
    shard_lines: usize,
) -> Result<AgentPackExport, String> {
    let shard_size = if shard_lines == 0 { DEFAULT_SHARD_LINES } else { shard_lines };
    let keys = job.knowledge.key_pattern();

    let mut lines: Vec<&Line> = job
        .lines
        .iter()
        .filter(|l| job.todo.contains(&l.id))
        .collect();
    if lines.is_empty() {
        return Err("no lines selected for export".into());
    }
    lines.sort_by_cached_key(|l| (l.file.clone(), natural_key(&l.key)));

    // Group lines by resolved dialect while preserving scene/file order inside each dialect.
    struct RowData<'a> {
        line: &'a Line,
        speaker: String,
        dialect: String,
        context: String,
    }
    let mut by_dialect: BTreeMap<String, Vec<RowData<'_>>> = BTreeMap::new();
    let mut used_dialects: BTreeSet<String> = BTreeSet::new();

    for line in lines {
        let (speaker, character, dialect) = resolve_line_meta(job, line, keys.as_ref());
        if !dialect.is_empty() {
            used_dialects.insert(dialect.clone());
        }
        let mut ctx_parts = Vec::new();
        if !line.file.is_empty() {
            ctx_parts.push(line.file.clone());
        }
        if let Some(ch) = character {
            ctx_parts.push(format!("{:?}", ch.gender).to_lowercase());
            if !ch.role.trim().is_empty() {
                ctx_parts.push(ch.role.trim().to_owned());
            }
        }
        let context = ctx_parts.join(" | ");
        by_dialect
            .entry(dialect.clone())
            .or_default()
            .push(RowData { line, speaker, dialect, context });
    }

    let shards_dir = out_dir.join("shards");
    let dialects_dir = out_dir.join("dialects");
    fs::create_dir_all(&shards_dir).map_err(|e| format!("create shards dir: {e}"))?;
    fs::create_dir_all(&dialects_dir).map_err(|e| format!("create dialects dir: {e}"))?;

    let mut written_files: Vec<String> = Vec::new();
    let mut shard_manifest = Vec::new();
    let mut shard_num = 0usize;
    let mut total_lines = 0usize;

    for (dialect, rows) in &by_dialect {
        let slug = safe_slug(dialect);
        for chunk in rows.chunks(shard_size) {
            shard_num += 1;
            let rel = format!("shards/{shard_num:02}_{slug}.tsv");
            let path = out_dir.join(&rel);
            let mut buf = String::with_capacity(chunk.len() * 160 + 64);
            buf.push_str(TSV_HEADER);
            buf.push('\n');
            for row in chunk {
                buf.push_str(&row.line.id.to_string());
                buf.push('\t');
                buf.push_str(&tsv_escape(&row.line.key));
                buf.push('\t');
                buf.push_str(&tsv_escape(&row.speaker));
                buf.push('\t');
                buf.push_str(&tsv_escape(&row.dialect));
                buf.push('\t');
                buf.push_str(&tsv_escape(&row.context));
                buf.push('\t');
                buf.push_str(&tsv_escape(&row.line.source));
                buf.push('\t');
                buf.push_str(&tsv_escape(&row.line.translation));
                buf.push('\n');
            }
            fs::write(&path, buf).map_err(|e| format!("write {rel}: {e}"))?;
            total_lines += chunk.len();
            written_files.push(rel.clone());
            shard_manifest.push(json!({
                "file": rel,
                "dialect": dialect,
                "lines": chunk.len(),
            }));
        }
    }

    // Export only dialects actually used (plus player accent if any `<hpage>` exists).
    let mut exported_dialects = Vec::new();
    for dialect_id in &used_dialects {
        if let Some(profile) = job.accents.iter().find(|a| a.id == *dialect_id) {
            let rel = format!("dialects/{dialect_id}.json");
            let payload = json!({
                "profile": profile,
                "prompt_card": profile.prompt_card(""),
            });
            let raw = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
            fs::write(out_dir.join(&rel), raw).map_err(|e| format!("write {rel}: {e}"))?;
            written_files.push(rel);
            exported_dialects.push(dialect_id.clone());
        }
    }

    // Export glossary.json
    let glossary_terms: Vec<_> = job
        .knowledge
        .glossary
        .lines()
        .filter_map(|line| {
            let (term, tr) = line.split_once(['=', ':'])?;
            let (term, tr) = (term.trim(), tr.trim());
            (!term.is_empty() && !tr.is_empty()).then(|| json!({"term": term, "translation": tr}))
        })
        .collect();
    let glossary_json = serde_json::to_string_pretty(&json!({
        "terms": glossary_terms,
        "raw": job.knowledge.glossary,
    }))
    .map_err(|e| e.to_string())?;
    fs::write(out_dir.join("glossary.json"), glossary_json)
        .map_err(|e| format!("write glossary.json: {e}"))?;
    written_files.push("glossary.json".into());

    // Export characters.json
    let chars_payload: Vec<_> = job
        .knowledge
        .characters
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "aliases": c.aliases,
                "arabic_name": c.arabic_name,
                "gender": c.gender,
                "role": c.role,
                "bio": c.bio,
                "place": c.place,
                "groups": c.groups,
                "accent": c.accent,
            })
        })
        .collect();
    let chars_json = serde_json::to_string_pretty(&chars_payload).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("characters.json"), chars_json)
        .map_err(|e| format!("write characters.json: {e}"))?;
    written_files.push("characters.json".into());

    // Export manifest.json
    let manifest_json = serde_json::to_string_pretty(&json!({
        "schema_version": 1,
        "game": job.game,
        "total_lines": total_lines,
        "shard_lines": shard_size,
        "shard_count": shard_num,
        "dialects": exported_dialects,
        "shards": shard_manifest,
    }))
    .map_err(|e| e.to_string())?;
    fs::write(out_dir.join("manifest.json"), manifest_json)
        .map_err(|e| format!("write manifest.json: {e}"))?;
    written_files.push("manifest.json".into());

    // Export INSTRUCTIONS.md
    let instructions = build_instructions(
        &job.game,
        total_lines,
        shard_num,
        &exported_dialects,
        &job.knowledge.notes,
    );
    fs::write(out_dir.join("INSTRUCTIONS.md"), instructions)
        .map_err(|e| format!("write INSTRUCTIONS.md: {e}"))?;
    written_files.push("INSTRUCTIONS.md".into());

    Ok(AgentPackExport {
        out_dir: out_dir.to_string_lossy().into_owned(),
        shard_count: shard_num,
        total_lines,
        dialects: exported_dialects,
        files: written_files,
    })
}

fn collect_tsv_files(pack_path: &Path) -> Result<Vec<PathBuf>, String> {
    if pack_path.is_file() {
        return Ok(vec![pack_path.to_path_buf()]);
    }
    if !pack_path.is_dir() {
        return Err(format!("agent pack path does not exist: {}", pack_path.display()));
    }
    let shards_dir = pack_path.join("shards");
    let search_dir = if shards_dir.is_dir() { shards_dir } else { pack_path.to_path_buf() };
    let mut files: Vec<PathBuf> = fs::read_dir(&search_dir)
        .map_err(|e| format!("read {}: {e}", search_dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("no .tsv shard files found in {}", search_dir.display()));
    }
    Ok(files)
}

/// Imports translated TSV shards (either a pack directory or a single `.tsv` file)
/// and validates every translated line with the Studio's full QA rules.
pub fn import_agent_pack(job: &Job, pack_path: &Path) -> Result<AgentPackImport, String> {
    let tsv_files = collect_tsv_files(pack_path)?;
    let keys = job.knowledge.key_pattern();
    let names = allowed_latin_names(job);

    let by_id: HashMap<usize, &Line> = job.lines.iter().map(|l| (l.id, l)).collect();
    // Only use key fallback when a key uniquely identifies one line in the project.
    let mut by_key_counts: HashMap<&str, usize> = HashMap::new();
    for line in &job.lines {
        *by_key_counts.entry(line.key.as_str()).or_default() += 1;
    }
    let by_unique_key: HashMap<&str, &Line> = job
        .lines
        .iter()
        .filter(|l| by_key_counts.get(l.key.as_str()).copied() == Some(1))
        .map(|l| (l.key.as_str(), l))
        .collect();

    let mut result = AgentPackImport::default();
    let mut seen_ids: HashMap<usize, usize> = HashMap::new();

    for path in tsv_files {
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("shard.tsv")
            .to_owned();
        let raw = fs::read_to_string(&path).map_err(|e| format!("read {label}: {e}"))?;
        let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);

        for (line_idx, raw_line) in text.lines().enumerate() {
            let row_num = line_idx + 1;
            let trimmed = raw_line.trim_end_matches('\r');
            if trimmed.trim().is_empty() {
                continue;
            }
            // Skip header line.
            if line_idx == 0 && trimmed.starts_with("id\t") {
                continue;
            }
            let cols: Vec<&str> = trimmed.split('\t').collect();
            if cols.len() < 7 {
                // Allow rows with 6 columns (empty trailing translation without trailing tab)
                // to be counted as skipped untranslated rows rather than corrupting import.
                if cols.len() == 6 {
                    result.skipped += 1;
                    continue;
                }
                result
                    .warnings
                    .push(format!("{label}:{row_num}: expected 7 TSV columns, got {}", cols.len()));
                continue;
            }

            let id_parsed = cols[0].trim().parse::<usize>().ok();
            let row_key = tsv_unescape(cols[1]);
            let translation_raw = tsv_unescape(&cols[6..].join("\t"));
            if translation_raw.trim().is_empty() {
                result.skipped += 1;
                continue;
            }

            let matched = id_parsed
                .and_then(|id| by_id.get(&id).copied())
                .or_else(|| by_unique_key.get(row_key.as_str()).copied());
            let Some(line) = matched else {
                result.warnings.push(format!(
                    "{label}:{row_num}: unknown entry id '{}' / key '{}'",
                    cols[0].trim(),
                    row_key
                ));
                result.skipped += 1;
                continue;
            };

            let (speaker, character, dialect_id) = resolve_line_meta(job, line, keys.as_ref());
            let accent = job.accents.iter().find(|a| a.id == dialect_id);
            let cleaned = without_marks(&translation_raw);
            let (lead, core_src, trail) = split_wrapping(&line.source);
            let (_, core_tr, _) = split_wrapping(&cleaned);
            // Validate core translation against core source (plus full placeholder check).
            let mut issues = validate_line_qa(
                job,
                line,
                &speaker,
                character,
                accent,
                if core_tr.is_empty() { cleaned.trim() } else { core_tr },
                &names,
            );
            // Ensure leading/trailing wrappers aren't silently broken when present on source.
            if !lead.is_empty() || !trail.is_empty() {
                let full_issues =
                    crate::check::issues(&line.source, &cleaned, character, &names);
                if full_issues.iter().any(|i| i == "PLACEHOLDERS")
                    && !issues.iter().any(|i| i == "PLACEHOLDERS")
                {
                    issues.push("PLACEHOLDERS".into());
                }
            }
            let _ = core_src;

            let passed = issues.is_empty();
            let imported_row = ImportedLine {
                entry_index: line.id,
                key: line.key.clone(),
                translation: cleaned,
                passed,
                issues,
            };

            if let Some(&prev_pos) = seen_ids.get(&line.id) {
                let prev = &result.entries[prev_pos];
                if prev.passed {
                    result.passed -= 1;
                } else {
                    result.needs_review -= 1;
                }
                result.entries[prev_pos] = imported_row;
                if passed {
                    result.passed += 1;
                } else {
                    result.needs_review += 1;
                }
                result
                    .warnings
                    .push(format!("{label}:{row_num}: duplicate entry id {}, using latest", line.id));
            } else {
                seen_ids.insert(line.id, result.entries.len());
                result.entries.push(imported_row);
                result.imported += 1;
                if passed {
                    result.passed += 1;
                } else {
                    result.needs_review += 1;
                }
            }
        }
    }

    Ok(result)
}
