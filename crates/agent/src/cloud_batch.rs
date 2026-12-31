//! Native asynchronous Cloud Batch API orchestrator (Gemini Batch API &
//! OpenAI-compatible Batch API). Packs 80–120 lines per request with exact
//! deduplication and compact `prompt_card()` system prompts, submits 1 cloud
//! batch job (zero RPM throttle, 50% cheaper), and validates results with
//! Studio QA on collection.

use crate::{
    Answer, Job, allowed_latin_names, agent_pack::ImportedLine, build_batch_user_prompt, pages,
    parse_reply, plan, resolve_line_meta, system_prompt, take, validate_line_qa, without_marks,
};
use game_translation_model_provider::{
    Client,
    batch::{self, BatchItem, BatchItemResult, BatchJobHandle},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

const DEFAULT_CLOUD_BATCH_LINES: usize = 100;
const MAX_CLOUD_BATCH_LINES: usize = 200;

/// A deduplicated copy of a primary line that shares the same translation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudBatchCopy {
    pub entry_index: usize,
    pub key: String,
    pub lead: String,
    pub trail: String,
}

/// Mapping from a numbered item in a batch prompt back to its project line(s).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudBatchLineRef {
    pub entry_index: usize,
    pub key: String,
    pub lead: String,
    pub trail: String,
    /// Numbered prompt ids covering this entry (`[n]` for normal lines, or one per page for `<hpage>`).
    #[serde(default)]
    pub prompt_ids: Vec<usize>,
    /// Page tags (`<page>`, `<hpage>`, or `""`) aligned with `prompt_ids`.
    #[serde(default)]
    pub page_tags: Vec<String>,
    #[serde(default)]
    pub copies: Vec<CloudBatchCopy>,
}

/// Persistent mapping for one request item inside a cloud batch job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudBatchMapping {
    pub custom_id: String,
    pub dialect_id: String,
    pub items: Vec<CloudBatchLineRef>,
}

/// Serializable state of an active or completed cloud batch job, persisted in
/// project JSON across Studio restarts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudBatchState {
    pub handle: BatchJobHandle,
    pub provider_id: String,
    pub created_at: String,
    pub batches: Vec<CloudBatchMapping>,
    pub total_lines: usize,
}

/// Results collected and QA-validated from a completed cloud batch job.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudBatchCollect {
    pub entries: Vec<ImportedLine>,
    pub imported: usize,
    pub passed: usize,
    pub needs_review: usize,
    pub failed_batches: usize,
    pub errors: Vec<String>,
}

/// Formats current UTC time as ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`) without extra crates.
fn utc_now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Prepares batch items and persistent line mappings for `job.todo` without
/// making network calls. Useful both for [`submit_cloud_batch`] and tests.
pub fn prepare_cloud_batch(
    job: &Job,
    batch_lines: usize,
    max_tokens: Option<u32>,
) -> Result<(Vec<BatchItem>, Vec<CloudBatchMapping>, usize), String> {
    let lines_per_req = if batch_lines == 0 {
        DEFAULT_CLOUD_BATCH_LINES
    } else {
        batch_lines.clamp(1, MAX_CLOUD_BATCH_LINES)
    };
    let (mut queue, _missing) = plan(job, &|_| {});
    let mut items = Vec::new();
    let mut mappings = Vec::new();
    let mut total_lines = 0usize;
    let mut batch_idx = 0usize;

    while let Some(batch) = take(&mut queue, lines_per_req, 0) {
        if batch.tasks.is_empty() {
            continue;
        }
        batch_idx += 1;
        let custom_id = format!("batch-{batch_idx:04}");
        let accent = job.accents.iter().find(|a| a.id == batch.accent);
        let sys = system_prompt(job, accent, &batch.tasks);
        let (user, parts_list, numbers_list, _asked) =
            build_batch_user_prompt(job, accent, &batch.tasks, "");

        let mut line_refs = Vec::with_capacity(batch.tasks.len());
        for ((task, parts), own_ids) in batch
            .tasks
            .iter()
            .zip(&parts_list)
            .zip(&numbers_list)
        {
            total_lines += 1 + task.copies.len();
            let copies = task
                .copies
                .iter()
                .filter_map(|&(copy_id, lead, trail)| {
                    let key = job
                        .lines
                        .iter()
                        .find(|l| l.id == copy_id)
                        .map(|l| l.key.clone())
                        .unwrap_or_default();
                    Some(CloudBatchCopy {
                        entry_index: copy_id,
                        key,
                        lead: lead.to_owned(),
                        trail: trail.to_owned(),
                    })
                })
                .collect();
            line_refs.push(CloudBatchLineRef {
                entry_index: task.line.id,
                key: task.line.key.clone(),
                lead: task.lead.to_owned(),
                trail: task.trail.to_owned(),
                prompt_ids: own_ids.clone(),
                page_tags: parts.iter().map(|(tag, _)| (*tag).to_owned()).collect(),
                copies,
            });
        }

        items.push(BatchItem {
            custom_id: custom_id.clone(),
            system_prompt: sys,
            user_prompt: user,
            max_tokens,
        });
        mappings.push(CloudBatchMapping {
            custom_id,
            dialect_id: batch.accent,
            items: line_refs,
        });
    }

    if items.is_empty() {
        return Err("no selected lines are waiting for cloud batch translation".into());
    }
    Ok((items, mappings, total_lines))
}

/// Submits selected `job.todo` lines as a single asynchronous Cloud Batch job.
pub fn submit_cloud_batch(
    client: &Client,
    provider_id: &str,
    model: &str,
    job: &Job,
    batch_lines: usize,
) -> Result<CloudBatchState, String> {
    let max_tokens = Some(client.default_max_tokens(model));
    let (items, mappings, total_lines) = prepare_cloud_batch(job, batch_lines, max_tokens)?;
    let handle = batch::submit_batch(client, model, &items, 0.2)?;
    Ok(CloudBatchState {
        handle,
        provider_id: provider_id.to_owned(),
        created_at: utc_now_iso(),
        batches: mappings,
        total_lines,
    })
}

/// Polls the remote cloud batch job and returns updated state.
pub fn poll_cloud_batch(
    client: &Client,
    state: &CloudBatchState,
) -> Result<CloudBatchState, String> {
    let handle = batch::poll_batch(client, &state.handle)?;
    Ok(CloudBatchState { handle, ..state.clone() })
}

/// Cancels a running cloud batch job and returns updated state.
pub fn cancel_cloud_batch(
    client: &Client,
    state: &CloudBatchState,
) -> Result<CloudBatchState, String> {
    let handle = batch::cancel_batch(client, &state.handle)?;
    Ok(CloudBatchState { handle, ..state.clone() })
}

fn wrap_with_line_endings(source: &str, draft: &str, lead: &str, trail: &str) -> String {
    if draft.trim().is_empty() {
        return String::new();
    }
    let normalized = if source.contains("\r\n") {
        draft.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        draft.to_owned()
    };
    format!("{lead}{normalized}{trail}")
}

/// Parses raw [`BatchItemResult`]s against a [`CloudBatchState`] and runs full
/// Studio QA validation on every recovered line and deduplicated copy.
pub fn parse_cloud_batch_results(
    results: &[BatchItemResult],
    state: &CloudBatchState,
    job: &Job,
) -> CloudBatchCollect {
    let by_custom: HashMap<&str, &BatchItemResult> =
        results.iter().map(|r| (r.custom_id.as_str(), r)).collect();
    let by_id: HashMap<usize, &crate::Line> = job.lines.iter().map(|l| (l.id, l)).collect();
    let keys = job.knowledge.key_pattern();
    let names = allowed_latin_names(job);

    let mut out = CloudBatchCollect::default();

    for mapping in &state.batches {
        let Some(item_res) = by_custom.get(mapping.custom_id.as_str()) else {
            out.failed_batches += 1;
            out.errors
                .push(format!("{}: missing from batch output", mapping.custom_id));
            continue;
        };
        if let Some(err) = &item_res.error {
            out.failed_batches += 1;
            out.errors.push(format!("{}: {err}", mapping.custom_id));
            continue;
        }
        let Some(reply_text) = item_res.text.as_deref() else {
            out.failed_batches += 1;
            out.errors
                .push(format!("{}: empty batch reply", mapping.custom_id));
            continue;
        };

        let asked: usize = mapping
            .items
            .iter()
            .flat_map(|r| r.prompt_ids.iter().copied())
            .filter(|&n| n > 0)
            .max()
            .unwrap_or(mapping.items.len());
        let mut parsed = parse_reply(reply_text, asked);
        let accent = job.accents.iter().find(|a| a.id == mapping.dialect_id);

        for (item_idx, line_ref) in mapping.items.iter().enumerate() {
            let Some(&line) = by_id.get(&line_ref.entry_index) else {
                continue;
            };
            let answer = if line_ref.prompt_ids.len() <= 1 {
                let pid = line_ref
                    .prompt_ids
                    .first()
                    .copied()
                    .unwrap_or(item_idx + 1);
                parsed.remove(&pid)
            } else {
                let tags: Vec<String> = if line_ref.page_tags.len() == line_ref.prompt_ids.len() {
                    line_ref.page_tags.clone()
                } else {
                    pages(&line.source)
                        .into_iter()
                        .map(|(tag, _)| tag.to_owned())
                        .collect()
                };
                let mut whole = String::new();
                let mut question: Option<String> = None;
                let complete = tags.iter().zip(&line_ref.prompt_ids).all(|(tag, &pid)| {
                    whole.push_str(tag);
                    match (pid > 0).then(|| parsed.remove(&pid)) {
                        None => true,
                        Some(Some(Answer::Text(text))) => {
                            whole.push_str(text.trim());
                            true
                        }
                        Some(Some(Answer::Question { question: q, draft })) => {
                            whole.push_str(draft.trim());
                            question = Some(q);
                            true
                        }
                        Some(None) => false,
                    }
                });
                complete.then(|| match question {
                    Some(q) => Answer::Question { question: q, draft: whole },
                    None => Answer::Text(whole),
                })
            };

            let (draft_core, extra_question) = match answer {
                Some(Answer::Text(text)) => (without_marks(text.trim()), None),
                Some(Answer::Question { question, draft }) => {
                    (without_marks(draft.trim()), Some(question))
                }
                None => {
                    out.errors.push(format!(
                        "{}: missing translation for line {} ({})",
                        mapping.custom_id, line_ref.entry_index, line_ref.key
                    ));
                    continue;
                }
            };

            let (speaker, character, _) = resolve_line_meta(job, line, keys.as_ref());
            let mut issues = validate_line_qa(
                job,
                line,
                &speaker,
                character,
                accent,
                &draft_core,
                &names,
            );
            if let Some(q) = extra_question {
                issues.push(q);
            }
            let passed = issues.is_empty();

            let primary_wrapped = wrap_with_line_endings(
                &line.source,
                &draft_core,
                &line_ref.lead,
                &line_ref.trail,
            );
            out.entries.push(ImportedLine {
                entry_index: line_ref.entry_index,
                key: line_ref.key.clone(),
                translation: primary_wrapped,
                passed,
                issues: issues.clone(),
            });
            out.imported += 1;
            if passed {
                out.passed += 1;
            } else {
                out.needs_review += 1;
            }

            // Expand deduplicated copies with each copy's own lead/trail wrappers.
            for copy in &line_ref.copies {
                let copy_source = by_id
                    .get(&copy.entry_index)
                    .map(|l| l.source.as_str())
                    .unwrap_or(&line.source);
                let copy_wrapped = wrap_with_line_endings(
                    copy_source,
                    &draft_core,
                    &copy.lead,
                    &copy.trail,
                );
                out.entries.push(ImportedLine {
                    entry_index: copy.entry_index,
                    key: copy.key.clone(),
                    translation: copy_wrapped,
                    passed,
                    issues: issues.clone(),
                });
                out.imported += 1;
                if passed {
                    out.passed += 1;
                } else {
                    out.needs_review += 1;
                }
            }
        }
    }

    out
}

/// Fetches results from a completed cloud batch job and validates every line.
pub fn collect_cloud_batch(
    client: &Client,
    state: &CloudBatchState,
    job: &Job,
) -> Result<CloudBatchCollect, String> {
    let custom_ids: Vec<String> = state.batches.iter().map(|b| b.custom_id.clone()).collect();
    let results = batch::fetch_batch_results(client, &state.handle, &custom_ids)?;
    Ok(parse_cloud_batch_results(&results, state, job))
}
