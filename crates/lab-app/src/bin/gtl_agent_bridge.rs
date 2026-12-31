//! Headless CLI bridge for Game Translation Lab External Agent Packs.
//! Uses the exact `game-adapters`, `agent::agent_pack`, and `lab-core` crates
//! without launching the Tauri desktop window.
//!
//! Commands:
//!   gtl-agent-bridge export   --input <game_or_file> --out <pack_dir> [--title <name>] [--lang <code>] [--shard-lines 200] [--all-only]
//!   gtl-agent-bridge import   --input <game_or_file> --pack <pack_dir> [--lang <code>] [--out-json <merged_file>]
//!   gtl-agent-bridge validate --input <game_or_file> --pack <pack_dir> [--lang <code>]

use game_translation_adapters::{extract_report, game_title, scan, text};
use game_translation_agent::{
    Classifier, Job, Knowledge, Line, Model,
    agent_pack::{self, AgentPackOptions},
};
use game_translation_lab_core::{AccentAssignment, bundled_accents};
use game_translation_model_provider::OpenAiProvider;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn single_file_ext(path: &Path, raw: &str) -> Result<String, String> {
    if let Some(ext) = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| text::EXTENSIONS.contains(&e.as_str()))
    {
        return Ok(ext);
    }
    text::sniff(raw)
        .map(str::to_owned)
        .ok_or_else(|| format!("unsupported text format: {}", path.display()))
}

fn is_speaker_field(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "character" | "speaker" | "character_name" | "speaker_name"
    )
}

fn split_key(key: &str) -> (&str, &str) {
    key.rsplit_once('.').unwrap_or(("", key))
}

fn extract_from_path(
    input: &Path,
    preferred_lang: Option<&str>,
    title_override: Option<&str>,
) -> Result<(String, Vec<Line>, Option<(String, Vec<u8>)>), String> {
    if input.is_file() {
        let raw_bytes = fs::read(input).map_err(|e| format!("read {}: {e}", input.display()))?;
        let raw_text = String::from_utf8_lossy(&raw_bytes);
        let ext = single_file_ext(input, &raw_text)?;
        let file_label = input
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let title = title_override
            .map(str::to_owned)
            .unwrap_or_else(|| {
                input
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Game")
                    .to_owned()
            });

        let mut lines = Vec::new();
        let mut said_by: HashMap<String, String> = HashMap::new();
        text::transform(&ext, &raw_bytes, &mut |key, val| {
            let (obj, field) = split_key(key);
            if ext == "json" && is_speaker_field(field) {
                said_by.insert(obj.to_owned(), val.trim().to_owned());
            } else if !val.trim().is_empty() {
                let id = lines.len();
                lines.push(Line {
                    id,
                    file: file_label.clone(),
                    key: key.to_owned(),
                    source: val.to_owned(),
                    ..Default::default()
                });
            }
            None
        })?;
        for line in &mut lines {
            if line.character.is_empty() {
                if let Some(sp) = said_by.get(split_key(&line.key).0) {
                    line.character = sp.clone();
                }
            }
        }
        if lines.is_empty() {
            return Err("no translatable lines found in input file".into());
        }
        return Ok((title, lines, Some((ext, raw_bytes))));
    }

    if !input.is_dir() {
        return Err(format!("input path does not exist: {}", input.display()));
    }
    let scanned = scan(input)?;
    let lang = preferred_lang
        .map(str::to_owned)
        .or_else(|| {
            scanned
                .languages
                .iter()
                .find(|l| {
                    let c = l.code.to_ascii_lowercase();
                    c == "en" || c.starts_with("en-") || c.starts_with("en_")
                })
                .map(|l| l.code.clone())
        })
        .or_else(|| scanned.languages.first().map(|l| l.code.clone()))
        .ok_or("no languages found in game folder")?;
    let (adapter_lines, _skipped) = extract_report(&scanned, &lang)?;
    if adapter_lines.is_empty() {
        return Err(format!("no lines extracted for language '{lang}'"));
    }
    let title = title_override
        .map(str::to_owned)
        .unwrap_or_else(|| game_title(&scanned.root));
    let lines = adapter_lines
        .into_iter()
        .enumerate()
        .map(|(id, l)| Line {
            id,
            file: l.file,
            key: l.key,
            source: l.source,
            character: l.character,
            ..Default::default()
        })
        .collect();
    Ok((title, lines, None))
}

fn build_job(title: String, lines: Vec<Line>, todo: HashSet<usize>) -> Job {
    Job {
        model: Model {
            provider: OpenAiProvider::local_lm_studio(),
            name: String::new(),
        },
        fixer: None,
        game: title,
        lines,
        todo,
        knowledge: Knowledge::default(),
        accents: bundled_accents(),
        assignments: AccentAssignment::default(),
        workers: 1,
    }
}

fn usage() {
    eprintln!(
        "Usage:\n  \
         gtl-agent-bridge export   --input <game_or_file> --out <pack_dir> [--title <name>] [--lang <code>] [--shard-lines 200] [--all-only] [--no-all-dialects]\n  \
         gtl-agent-bridge import   --input <game_or_file> --pack <pack_dir> [--lang <code>] [--out-json <merged_file>]\n  \
         gtl-agent-bridge validate --input <game_or_file> --pack <pack_dir> [--lang <code>]"
    );
}

fn run(args: Vec<String>) -> Result<ExitCode, String> {
    let Some(cmd) = args.get(1).map(String::as_str) else {
        usage();
        return Ok(ExitCode::from(2));
    };
    let rest = &args[2..];

    match cmd {
        "export" => {
            let input = PathBuf::from(arg_value(rest, "--input").ok_or("missing --input")?);
            let out = PathBuf::from(arg_value(rest, "--out").ok_or("missing --out")?);
            let title_override = arg_value(rest, "--title");
            let lang = arg_value(rest, "--lang");
            let shard_lines = arg_value(rest, "--shard-lines")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(200);
            let all_only = has_flag(rest, "--all-only");
            let include_all_dialects = !has_flag(rest, "--no-all-dialects");

            let (title, lines, _) =
                extract_from_path(&input, lang.as_deref(), title_override.as_deref())?;
            let classifier = Classifier::new(&Knowledge::default());
            let todo: HashSet<usize> = lines
                .iter()
                .filter(|l| all_only || classifier.translated_by_default(&l.file, &l.key, &l.source))
                .map(|l| l.id)
                .collect();
            let job = build_job(title, lines, todo);
            let opts = AgentPackOptions {
                shard_lines,
                include_all_dialects,
            };
            let exported = agent_pack::export_agent_pack_with_options(&job, &out, &opts)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&exported).map_err(|e| e.to_string())?
            );
            Ok(ExitCode::SUCCESS)
        }
        "import" | "validate" => {
            let input = PathBuf::from(arg_value(rest, "--input").ok_or("missing --input")?);
            let pack = PathBuf::from(arg_value(rest, "--pack").ok_or("missing --pack")?);
            let lang = arg_value(rest, "--lang");
            let out_json = arg_value(rest, "--out-json").map(PathBuf::from);

            let (title, lines, source_file) = extract_from_path(&input, lang.as_deref(), None)?;
            let all_ids: HashSet<usize> = lines.iter().map(|l| l.id).collect();
            let job = build_job(title, lines, all_ids);
            let imported = agent_pack::import_agent_pack(&job, &pack)?;

            let mut merged_path: Option<String> = None;
            if cmd == "import" {
                if let Some(target) = out_json {
                    let (ext, raw_bytes) = source_file
                        .ok_or("--out-json is only supported when --input is a single text file")?;
                    let updates: HashMap<&str, &str> = imported
                        .entries
                        .iter()
                        .filter(|e| e.passed && !e.translation.is_empty())
                        .map(|e| (e.key.as_str(), e.translation.as_str()))
                        .collect();
                    let out_bytes = text::transform(&ext, &raw_bytes, &mut |key, _| {
                        updates.get(key).map(|t| (*t).to_owned())
                    })?;
                    if let Some(parent) = target.parent() {
                        if !parent.as_os_str().is_empty() {
                            fs::create_dir_all(parent)
                                .map_err(|e| format!("create output dir: {e}"))?;
                        }
                    }
                    fs::write(&target, out_bytes)
                        .map_err(|e| format!("write {}: {e}", target.display()))?;
                    merged_path = Some(target.to_string_lossy().into_owned());
                }
            }

            let failed_lines: Vec<_> = imported
                .entries
                .iter()
                .filter(|e| !e.passed)
                .map(|e| {
                    json!({
                        "id": e.entry_index,
                        "key": e.key,
                        "issues": e.issues,
                        "translation": e.translation,
                    })
                })
                .collect();

            let report = json!({
                "ok": imported.imported > 0 && imported.needs_review == 0,
                "imported": imported.imported,
                "passed": imported.passed,
                "needs_review": imported.needs_review,
                "skipped": imported.skipped,
                "characters_updated": imported.characters_updated,
                "glossary_updated": imported.glossary_updated,
                "casting_updated": imported.casting_updated,
                "warnings": imported.warnings,
                "failed_lines": failed_lines,
                "merged_output": merged_path,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
            if imported.imported == 0 || imported.needs_review > 0 {
                Ok(ExitCode::from(1))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        _ => {
            usage();
            Ok(ExitCode::from(2))
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match run(args) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}
