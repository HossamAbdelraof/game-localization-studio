//! External AI Agent Pack Bridge: export self-contained sharded TSV/JSON packs
//! with all instructions, dialect library, characters, glossary, casting, and a
//! zero-dependency validator (`validate_pack.py`) so any external coding agent
//! (Codex, Claude Code, Antigravity, Gemini CLI) can inspect the game, consult
//! the user on dialects and preferences, translate shards in parallel, validate
//! locally, and re-import everything back into Game Translation Lab.

use crate::{
    Character, Classifier, Job, Line, allowed_latin_names, natural_key, player_accent,
    resolve_line_meta, split_wrapping, validate_line_qa, without_marks,
};
use game_translation_lab_core::{AccentProfile, Gender, bundled_accents};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

const DEFAULT_SHARD_LINES: usize = 200;
const TSV_HEADER: &str = "id\tkey\tspeaker\tdialect\tcontext\tsource\ttranslation";
const VALIDATE_PACK_PY: &str =
    include_str!("../../../skills/game-translation/scripts/validate_agent_pack.py");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPackOptions {
    pub shard_lines: usize,
    pub include_all_dialects: bool,
}

impl Default for AgentPackOptions {
    fn default() -> Self {
        Self {
            shard_lines: DEFAULT_SHARD_LINES,
            include_all_dialects: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentPackCasting {
    pub default_accent_id: Option<String>,
    pub group_accents: BTreeMap<String, String>,
    pub place_accents: BTreeMap<String, String>,
    pub priority: Vec<String>,
    pub proper_names_policy: Option<String>,
    pub notes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPackExport {
    pub out_dir: String,
    pub shard_count: usize,
    pub total_lines: usize,
    /// Dialect IDs actively used by lines in this pack (including player `<hpage>` dialect).
    pub dialects: Vec<String>,
    pub files: Vec<String>,
    pub agent_prompt: String,
    pub needs_casting: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedLine {
    pub entry_index: usize,
    pub key: String,
    pub translation: String,
    pub passed: bool,
    pub issues: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentPackImport {
    pub entries: Vec<ImportedLine>,
    pub imported: usize,
    pub passed: usize,
    pub needs_review: usize,
    pub skipped: usize,
    pub warnings: Vec<String>,
    pub characters: Vec<Character>,
    pub glossary: Option<String>,
    pub casting: Option<AgentPackCasting>,
    pub characters_updated: usize,
    pub glossary_updated: bool,
    pub casting_updated: bool,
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

fn gender_snake(gender: &Gender) -> &'static str {
    match gender {
        Gender::Female => "female",
        Gender::Male => "male",
        Gender::NonBinary => "non_binary",
        Gender::Unknown => "unknown",
    }
}

fn canonical_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn parse_glossary_pairs(raw: &str) -> Vec<(String, String)> {
    raw.lines()
        .filter_map(|line| {
            let (term, tr) = line.split_once(['=', ':'])?;
            let (term, tr) = (term.trim(), tr.trim());
            (!term.is_empty() && !tr.is_empty()).then(|| (term.to_owned(), tr.to_owned()))
        })
        .collect()
}

fn merge_glossary(existing: &str, incoming_pairs: &[(String, String)]) -> (String, bool) {
    let mut lines: Vec<String> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (term, tr) in parse_glossary_pairs(existing) {
        let key = term.to_lowercase();
        if !seen.contains_key(&key) {
            seen.insert(key, lines.len());
            lines.push(format!("{term} = {tr}"));
        }
    }
    let mut changed = false;
    for (term, tr) in incoming_pairs {
        let key = term.to_lowercase();
        if !seen.contains_key(&key) {
            seen.insert(key, lines.len());
            lines.push(format!("{term} = {tr}"));
            changed = true;
        }
    }
    (lines.join("\n"), changed)
}

fn merge_characters(existing: &mut Vec<Character>, incoming: &[Character]) -> usize {
    let mut updated = 0usize;
    for inc in incoming {
        if inc.name.trim().is_empty() {
            continue;
        }
        let canon = canonical_name(&inc.name);
        if let Some(cur) = existing.iter_mut().find(|c| canonical_name(&c.name) == canon) {
            let mut changed = false;
            let locked = cur.confirmed;
            let fill_str = |dst: &mut String, src: &str, locked: bool, changed: &mut bool| {
                let s = src.trim();
                if !s.is_empty() && dst != s && (!locked || dst.trim().is_empty()) {
                    *dst = s.to_owned();
                    *changed = true;
                }
            };
            fill_str(&mut cur.arabic_name, &inc.arabic_name, locked, &mut changed);
            fill_str(&mut cur.role, &inc.role, locked, &mut changed);
            fill_str(&mut cur.bio, &inc.bio, locked, &mut changed);
            fill_str(&mut cur.place, &inc.place, locked, &mut changed);
            fill_str(&mut cur.accent, &inc.accent, locked, &mut changed);
            if inc.gender != Gender::Unknown
                && cur.gender != inc.gender
                && (!locked || cur.gender == Gender::Unknown)
            {
                cur.gender = inc.gender.clone();
                changed = true;
            }
            if !inc.groups.is_empty() && (!locked || cur.groups.is_empty()) && cur.groups != inc.groups {
                cur.groups = inc.groups.clone();
                changed = true;
            }
            for alias in &inc.aliases {
                let a = alias.trim();
                if !a.is_empty() && !cur.aliases.iter().any(|x| x.eq_ignore_ascii_case(a)) {
                    cur.aliases.push(a.to_owned());
                    changed = true;
                }
            }
            if cur.source.trim().is_empty() {
                cur.source = if inc.source.trim().is_empty() {
                    "agent".into()
                } else {
                    inc.source.clone()
                };
            }
            if changed {
                updated += 1;
            }
        } else {
            let mut added = inc.clone();
            if added.source.trim().is_empty() {
                added.source = "agent".into();
            }
            existing.push(added);
            updated += 1;
        }
    }
    updated
}

fn build_instructions(
    game: &str,
    total_lines: usize,
    shard_count: usize,
    used_dialects: &[String],
    available_dialects: &[String],
    needs_casting: bool,
    notes: &str,
) -> String {
    let used_list = if used_dialects.is_empty() {
        "- (not assigned yet — propose dialects to the user first)".to_owned()
    } else {
        used_dialects
            .iter()
            .map(|d| format!("- `{d}` -> `dialects/{d}.json`"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let available_list = available_dialects
        .iter()
        .map(|d| format!("`{d}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let casting_status = if needs_casting {
        "> **Status: Unstudied / needs casting.** This pack does not yet have a full character & dialect map. You MUST inspect sample rows, propose dialects for characters/groups/regions, and ask the user before translating."
    } else {
        "> **Status: Pre-studied.** Existing characters/dialects are already provided below. Still confirm with the user if they want any dialect, tone, or proper-name changes before translating."
    };
    let notes_section = if notes.trim().is_empty() {
        String::new()
    } else {
        format!("\n## Project Notes\n{}\n", notes.trim())
    };
    format!(
        "# External Agent Translation Pack — {game}\n\n\
         This self-contained pack contains **{total_lines} lines** across **{shard_count} TSV shard(s)** in `shards/`.\n\
         No external skill installation is required — everything you need is inside this folder.\n\n\
         {casting_status}\n\n\
         ## Files in This Pack\n\
         - `shards/*.tsv` — Edit ONLY column 7 (`translation`) in place.\n\
         - `dialects/<id>.json` — Full rules, grammar, lexicon, markers, forbidden words, and examples for each dialect.\n\
         - `casting.json` — Default dialect, `group_accents`, `place_accents`, priority order, proper-name policy, and dialect index.\n\
         - `characters.json` — Speaking characters (`name`, `aliases`, `arabic_name`, `gender`: `female`/`male`/`non_binary`/`unknown`, `role`, `bio`, `place`, `groups`, `accent`, `source`).\n\
         - `glossary.json` — Fixed terms (`terms` array + `raw` `term = translation` lines).\n\
         - `validate_pack.py` — Zero-dependency validator mirroring Game Translation Lab's QA engine.\n\
         - `manifest.json` — Pack inventory, player metadata (`player_character`, `player_gender`, `player_dialect`), and dialect lists.\n\
         - `AGENT_PROMPT.txt` — Ready-to-paste prompt for Codex, Claude Code, Antigravity, or Gemini CLI.\n\n\
         ## Dialects\n\
         **Currently assigned in shards:**\n\
         {used_list}\n\n\
         **Available in `dialects/`:** {available_list}\n\
         {notes_section}\n\
         ## Required Workflow (Follow in Order)\n\n\
         ### Step 1 — Inspect the Pack\n\
         Read `manifest.json`, `casting.json`, `characters.json`, `glossary.json`, and sample rows from `shards/*.tsv`.\n\
         Understand the game's setting, protagonist gender, speaking NPCs, factions/groups, regions, and `cat:<type>` categories (`dialogue`, `items`, `menus`, `names`, `places`, etc.).\n\n\
         ### Step 2 — Consult the User BEFORE Translating (Mandatory Checkpoint)\n\
         Do NOT start filling `shards/*.tsv` until you present a short, clear proposal and ask the user for their taste/preferences:\n\
         1. **Proposed dialect casting:** Suggest dialects from `dialects/*.json` for the protagonist, each key character, and each group/faction/region (e.g., `modern_standard` for items/UI/codex, `direct_arabic` for stoic warriors, `egyptian_warm` for elders, `alexandrian` for sailors, etc.).\n\
         2. **Proper-names policy:** Keep titles/keys (`_NAME`, `_TITLE`, `_LOC`, `NAME_*`, `INV_NAME_*`) in English and transliterate names phonetically inside Arabic sentences (recommended for looking up guides), OR translate everything, OR keep English inline.\n\
         3. **Tone & custom requests:** Ask if the user wants a specific vibe, humor level, stricter/lighter dialect, or special wording for any character or term.\n\
         4. **Rollout:** Ask whether to translate one smoke-test shard first or translate all shards in parallel.\n\n\
         Once the user answers, save the approved characters, glossary, and casting into `characters.json`, `glossary.json`, and `casting.json`.\n\n\
         ### Step 3 — Translate Shards Cleanly (Parallel When Large)\n\
         - Columns: `id<TAB>key<TAB>speaker<TAB>dialect<TAB>context<TAB>source<TAB>translation`\n\
         - **NEVER modify** columns 1–6 (`id`, `key`, `speaker`, `dialect`, `context`, `source`) or reorder/remove the header.\n\
         - Fill ONLY column 7 (`translation`). Keep every entry on **one physical line**: encode line breaks as `\\n`, carriage returns as `\\r`, tabs as `\\t`, and literal backslashes as `\\\\`.\n\
         - When there are multiple shards, you may translate them in parallel (e.g. subagents per shard) while keeping `glossary.json` and `characters.json` consistent.\n\n\
         ## Arabic Adaptation & QA Rules\n\
         1. Adapt naturally into each speaker's dialect (see `dialects/<id>.json`); never translate literally word-for-word, and avoid leaking MSA or another dialect's words.\n\
         2. Copy EVERY placeholder, format code, escape sequence, and markup tag (`{{name}}`, `%s`, `<b>`, `<page>`, `<hpage>`, `<br>`, `[player]`, `\\C[2]`, `\\.`, `CC:`, `NO_CC:`) **exactly** and with the same multiplicity.\n\
         3. For `<hpage>` conversations, lines **after `<hpage>`** are the player speaking — switch to the player's voice and gender from `manifest.json` / `characters.json`.\n\
         4. Preserve multi-speaker `- ` lines (each on its own line via `\\n`).\n\
         5. Write **logical UTF-8 Arabic** with **no diacritics (tashkeel)** and **no pre-shaped Presentation Forms**.\n\
         6. Match speaker self-gender (`آسف/آسفة`, `جاهز/جاهزة`, etc.) and listener gender (when the player is female, use feminine address).\n\
         7. Keep names consistent with `characters.json` and `glossary.json`; attach Arabic prefixes cleanly (`الروزاريز`, `بفارلوم`).\n\
         8. Leave zero stray English words in Arabic body text except brand names (`KEEP_ENGLISH`) or terms allowed in `characters.json` / `glossary.json`.\n\n\
         ### Step 4 — Validate Locally Until 0 Errors\n\
         Run the bundled validator from inside this pack folder:\n\
         ```bash\n\
         python validate_pack.py .\n\
         ```\n\
         Fix every flagged row (up to 3 repair passes) until it prints `PASS` with `0` failed rows and `0` metadata errors.\n\n\
         ### Step 5 — Handback Summary\n\
         Report the total translated/passed/skipped counts, dialect breakdown, updated metadata files (`characters.json`, `glossary.json`, `casting.json`), and this exact folder path so the user can click **Import Agent Pack** in Game Translation Lab.\n"
    )
}

fn build_agent_prompt(
    game: &str,
    out_dir: &Path,
    total_lines: usize,
    shard_count: usize,
    needs_casting: bool,
) -> String {
    let dir_str = out_dir.to_string_lossy();
    let casting_hint = if needs_casting {
        "المشروع غير مدروس بالكامل بعد — اقترح لهجات للشخصيات والمجموعات والمناطق من dialects/*.json واسألني أولاً."
    } else {
        "راجع الشخصيات واللهجات الموجودة واقترح أي تعديل مناسب واسألني قبل ما تبدأ."
    };
    format!(
        "اقرأ ملف INSTRUCTIONS.md داخل مجلد حزمة الترجمة:\n\
         {dir_str}\n\n\
         اللعبة: {game} ({total_lines} سطر في {shard_count} ملف داخل shards/).\n\
         1. افحص manifest.json وcasting.json وcharacters.json وglossary.json وعينات من shards/*.tsv.\n\
         2. قبل ما تبدأ الترجمة، اسألني وأخذ رأيي: {casting_hint}\n\
            اسألني أيضاً عن سياسة الأسماء (العناوين بالإنجليزية أم مترجمة)، وأسلوب/نبرة الترجمة، وهل نبدأ بملف تجربة (Smoke Test) أم بكل الملفات بالتوازي.\n\
         3. بعد موافقتي احفظ التوزيع والقاموس في characters.json وglossary.json وcasting.json، ثم ترجم العمود 7 فقط في shards/*.tsv مع الحفاظ التام على الوسوم والرموز.\n\
         4. شغّل `python validate_pack.py .` داخل المجلد وأصلح أي ملاحظة حتى يظهر PASS (صفر أخطاء)، ثم أخبرني بملخص النتائج لأعيد استيراد الحزمة في الاستوديو.\n"
    )
}

/// Exports selected `job.todo` lines into a self-contained external-agent translation pack
/// using default options (including all available dialects and the bundled validator).
pub fn export_agent_pack(
    job: &Job,
    out_dir: &Path,
    shard_lines: usize,
) -> Result<AgentPackExport, String> {
    export_agent_pack_with_options(
        job,
        out_dir,
        &AgentPackOptions {
            shard_lines,
            include_all_dialects: true,
        },
    )
}

/// Exports selected `job.todo` lines into a self-contained external-agent translation pack.
pub fn export_agent_pack_with_options(
    job: &Job,
    out_dir: &Path,
    opts: &AgentPackOptions,
) -> Result<AgentPackExport, String> {
    let shard_size = if opts.shard_lines == 0 {
        DEFAULT_SHARD_LINES
    } else {
        opts.shard_lines
    };
    let keys = job.knowledge.key_pattern();
    let classifier = Classifier::new(&job.knowledge);
    let fallback_accents: Vec<AccentProfile>;
    let all_accents: &[AccentProfile] = if job.accents.is_empty() {
        fallback_accents = bundled_accents();
        &fallback_accents
    } else {
        &job.accents
    };

    let mut lines: Vec<&Line> = job
        .lines
        .iter()
        .filter(|l| job.todo.contains(&l.id))
        .collect();
    if lines.is_empty() {
        return Err("no lines selected for export".into());
    }
    lines.sort_by_cached_key(|l| (l.file.clone(), natural_key(&l.key)));

    let has_hpage = lines.iter().any(|l| l.source.contains("<hpage"));
    let player = job.knowledge.player();
    let player_dialect_opt = player_accent(job).map(|a| a.id.clone()).or_else(|| {
        player.and_then(|c| {
            let p = game_translation_lab_core::CharacterProfile {
                accent_id: Some(c.accent.clone()),
                groups: c.groups.clone(),
                place: Some(c.place.clone()),
                ..Default::default()
            };
            job.assignments.resolve_for(&p)
        })
    });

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
        let category = classifier.category(&line.file, &line.key, &line.source);
        let mut ctx_parts = vec![format!("cat:{category}")];
        if !line.file.is_empty() {
            ctx_parts.push(line.file.clone());
        }
        if let Some(ch) = character {
            ctx_parts.push(gender_snake(&ch.gender).to_owned());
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

    // Ensure the player's dialect is exported whenever any line uses `<hpage>`.
    if has_hpage {
        if let Some(ref pd) = player_dialect_opt {
            if !pd.trim().is_empty() {
                used_dialects.insert(pd.clone());
            }
        }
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

    // Export dialect JSON cards (all built-in dialects when requested, otherwise used only).
    let used_dialect_list: Vec<String> = used_dialects
        .iter()
        .filter(|id| all_accents.iter().any(|a| &a.id == *id))
        .cloned()
        .collect();
    let mut available_dialects: Vec<String> = Vec::new();
    let mut available_dialect_summaries = Vec::new();

    for profile in all_accents {
        let include = opts.include_all_dialects || used_dialects.contains(&profile.id);
        if !include {
            continue;
        }
        let rel = format!("dialects/{}.json", profile.id);
        let payload = json!({
            "profile": profile,
            "prompt_card": profile.prompt_card(""),
        });
        let raw = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        fs::write(out_dir.join(&rel), raw).map_err(|e| format!("write {rel}: {e}"))?;
        written_files.push(rel);
        available_dialects.push(profile.id.clone());
        available_dialect_summaries.push(json!({
            "id": profile.id,
            "name": profile.name,
            "locale": profile.locale,
            "summary": profile.summary,
        }));
    }

    // Export casting.json (merging assignment maps + knowledge suggestions).
    let mut group_accents = job.knowledge.group_accents.clone();
    for (k, v) in &job.assignments.group_accent_ids {
        group_accents.insert(k.clone(), v.clone());
    }
    let mut place_accents = job.knowledge.place_accents.clone();
    for (k, v) in &job.assignments.place_accent_ids {
        place_accents.insert(k.clone(), v.clone());
    }
    let priority: Vec<String> = job
        .assignments
        .effective_priority()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let casting_json = serde_json::to_string_pretty(&json!({
        "schema_version": 1,
        "default_accent_id": job.assignments.default_accent_id,
        "group_accents": group_accents,
        "place_accents": place_accents,
        "priority": priority,
        "proper_names_policy": "english_titles_arabic_inline",
        "notes": job.knowledge.notes,
        "available_dialects": available_dialect_summaries,
    }))
    .map_err(|e| e.to_string())?;
    fs::write(out_dir.join("casting.json"), casting_json)
        .map_err(|e| format!("write casting.json: {e}"))?;
    written_files.push("casting.json".into());

    // Export glossary.json
    let glossary_terms: Vec<_> = parse_glossary_pairs(&job.knowledge.glossary)
        .into_iter()
        .map(|(term, translation)| json!({"term": term, "translation": translation}))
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
                "source": c.source,
                "confirmed": c.confirmed,
            })
        })
        .collect();
    let chars_json = serde_json::to_string_pretty(&chars_payload).map_err(|e| e.to_string())?;
    fs::write(out_dir.join("characters.json"), chars_json)
        .map_err(|e| format!("write characters.json: {e}"))?;
    written_files.push("characters.json".into());

    let needs_casting = job.knowledge.characters.is_empty()
        || (used_dialect_list.is_empty() && job.assignments.default_accent_id.is_none());

    // Export manifest.json
    let manifest_json = serde_json::to_string_pretty(&json!({
        "schema_version": 2,
        "game": job.game,
        "total_lines": total_lines,
        "shard_lines": shard_size,
        "shard_count": shard_num,
        "needs_casting": needs_casting,
        "player_character": player.map(|c| c.name.as_str()).unwrap_or(""),
        "player_gender": player.map(|c| gender_snake(&c.gender)).unwrap_or("unknown"),
        "player_dialect": player_dialect_opt.as_deref().unwrap_or(""),
        "dialects": used_dialect_list,
        "available_dialects": available_dialects,
        "shards": shard_manifest,
    }))
    .map_err(|e| e.to_string())?;
    fs::write(out_dir.join("manifest.json"), manifest_json)
        .map_err(|e| format!("write manifest.json: {e}"))?;
    written_files.push("manifest.json".into());

    // Export bundled zero-dependency validator
    fs::write(out_dir.join("validate_pack.py"), VALIDATE_PACK_PY)
        .map_err(|e| format!("write validate_pack.py: {e}"))?;
    written_files.push("validate_pack.py".into());

    // Export INSTRUCTIONS.md
    let instructions = build_instructions(
        &job.game,
        total_lines,
        shard_num,
        &used_dialect_list,
        &available_dialects,
        needs_casting,
        &job.knowledge.notes,
    );
    fs::write(out_dir.join("INSTRUCTIONS.md"), instructions)
        .map_err(|e| format!("write INSTRUCTIONS.md: {e}"))?;
    written_files.push("INSTRUCTIONS.md".into());

    // Export AGENT_PROMPT.txt
    let agent_prompt =
        build_agent_prompt(&job.game, out_dir, total_lines, shard_num, needs_casting);
    fs::write(out_dir.join("AGENT_PROMPT.txt"), &agent_prompt)
        .map_err(|e| format!("write AGENT_PROMPT.txt: {e}"))?;
    written_files.push("AGENT_PROMPT.txt".into());

    Ok(AgentPackExport {
        out_dir: out_dir.to_string_lossy().into_owned(),
        shard_count: shard_num,
        total_lines,
        dialects: used_dialect_list,
        files: written_files,
        agent_prompt,
        needs_casting,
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
    let search_dir = if shards_dir.is_dir() {
        shards_dir
    } else {
        pack_path.to_path_buf()
    };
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

fn read_json_if_exists(path: &Path) -> Result<Option<Value>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let value: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("parse {}: {e}", path.display()))?;
    Ok(Some(value))
}

fn load_and_merge_metadata(
    pack_dir: &Path,
    job: &mut Job,
    result: &mut AgentPackImport,
) {
    if job.accents.is_empty() {
        job.accents = bundled_accents();
    }

    // 1. characters.json
    match read_json_if_exists(&pack_dir.join("characters.json")) {
        Ok(Some(val)) => match serde_json::from_value::<Vec<Character>>(val) {
            Ok(incoming_chars) => {
                let updated = merge_characters(&mut job.knowledge.characters, &incoming_chars);
                if updated > 0 {
                    result.characters_updated = updated;
                    result.characters = incoming_chars;
                }
            }
            Err(e) => result.warnings.push(format!("characters.json ignored: {e}")),
        },
        Ok(None) => {}
        Err(e) => result.warnings.push(e),
    }

    // 2. glossary.json
    match read_json_if_exists(&pack_dir.join("glossary.json")) {
        Ok(Some(val)) => {
            let mut pairs: Vec<(String, String)> = Vec::new();
            if let Some(terms) = val.get("terms").and_then(Value::as_array) {
                for item in terms {
                    let term = item.get("term").and_then(Value::as_str).unwrap_or("").trim();
                    let tr = item
                        .get("translation")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !term.is_empty() && !tr.is_empty() {
                        pairs.push((term.to_owned(), tr.to_owned()));
                    }
                }
            }
            if let Some(raw) = val.get("raw").and_then(Value::as_str) {
                pairs.extend(parse_glossary_pairs(raw));
            }
            if !pairs.is_empty() {
                let (merged, changed) = merge_glossary(&job.knowledge.glossary, &pairs);
                if changed {
                    job.knowledge.glossary = merged.clone();
                    result.glossary = Some(merged);
                    result.glossary_updated = true;
                }
            }
        }
        Ok(None) => {}
        Err(e) => result.warnings.push(e),
    }

    // 3. casting.json
    match read_json_if_exists(&pack_dir.join("casting.json")) {
        Ok(Some(val)) => match serde_json::from_value::<AgentPackCasting>(val) {
            Ok(casting) => {
                let mut changed = false;
                if let Some(def_id) = casting
                    .default_accent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if job.accents.iter().any(|a| a.id == def_id)
                        && job.assignments.default_accent_id.as_deref() != Some(def_id)
                    {
                        job.assignments.default_accent_id = Some(def_id.to_owned());
                        changed = true;
                    }
                }
                for (k, v) in &casting.group_accents {
                    let (k, v) = (k.trim(), v.trim());
                    if !k.is_empty() && !v.is_empty() && job.accents.iter().any(|a| a.id == v) {
                        if job.assignments.group_accent_ids.get(k).map(String::as_str) != Some(v) {
                            job.assignments
                                .group_accent_ids
                                .insert(k.to_owned(), v.to_owned());
                            job.knowledge.group_accents.insert(k.to_owned(), v.to_owned());
                            changed = true;
                        }
                    }
                }
                for (k, v) in &casting.place_accents {
                    let (k, v) = (k.trim(), v.trim());
                    if !k.is_empty() && !v.is_empty() && job.accents.iter().any(|a| a.id == v) {
                        if job.assignments.place_accent_ids.get(k).map(String::as_str) != Some(v) {
                            job.assignments
                                .place_accent_ids
                                .insert(k.to_owned(), v.to_owned());
                            job.knowledge.place_accents.insert(k.to_owned(), v.to_owned());
                            changed = true;
                        }
                    }
                }
                let valid_prio: Vec<String> = casting
                    .priority
                    .iter()
                    .filter(|s| matches!(s.as_str(), "character" | "group" | "place"))
                    .cloned()
                    .collect();
                if !valid_prio.is_empty() && job.assignments.priority != valid_prio {
                    job.assignments.priority = valid_prio;
                    changed = true;
                }
                if let Some(notes) = casting
                    .notes
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if job.knowledge.notes.trim().is_empty() {
                        job.knowledge.notes = notes.to_owned();
                        changed = true;
                    }
                }
                if changed {
                    result.casting = Some(casting);
                    result.casting_updated = true;
                }
            }
            Err(e) => result.warnings.push(format!("casting.json ignored: {e}")),
        },
        Ok(None) => {}
        Err(e) => result.warnings.push(e),
    }
}

/// Imports translated TSV shards (either a pack directory or a single `.tsv` file),
/// merges optional agent-discovered `characters.json`, `glossary.json`, and `casting.json`,
/// and validates every translated line with the Studio's full QA rules.
pub fn import_agent_pack(job: &Job, pack_path: &Path) -> Result<AgentPackImport, String> {
    let tsv_files = collect_tsv_files(pack_path)?;
    let mut result = AgentPackImport::default();
    let mut effective_job = Job {
        model: job.model.clone(),
        game: job.game.clone(),
        lines: Vec::new(),
        todo: HashSet::new(),
        knowledge: job.knowledge.clone(),
        accents: job.accents.clone(),
        assignments: job.assignments.clone(),
        workers: job.workers,
        fixer: job.fixer.clone(),
    };
    if pack_path.is_dir() {
        load_and_merge_metadata(pack_path, &mut effective_job, &mut result);
    }

    let keys = effective_job.knowledge.key_pattern();
    let names = allowed_latin_names(&effective_job);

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
            let row_dialect = tsv_unescape(cols[3]);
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

            let (speaker, character, mut dialect_id) =
                resolve_line_meta(&effective_job, line, keys.as_ref());
            let row_dialect = row_dialect.trim();
            if !row_dialect.is_empty() && effective_job.accents.iter().any(|a| a.id == row_dialect) {
                let has_specific_override = !line.accent.trim().is_empty()
                    || character.is_some_and(|c| !c.accent.trim().is_empty())
                    || effective_job.assignments.default_accent_id.as_deref()
                        != Some(dialect_id.as_str());
                if dialect_id.is_empty() || !has_specific_override {
                    dialect_id = row_dialect.to_owned();
                }
            }
            let accent = effective_job.accents.iter().find(|a| a.id == dialect_id);
            let cleaned = without_marks(&translation_raw);
            let (lead, core_src, trail) = split_wrapping(&line.source);
            let (_, core_tr, _) = split_wrapping(&cleaned);
            // Validate core translation against core source (plus full placeholder check).
            let mut issues = validate_line_qa(
                &effective_job,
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
