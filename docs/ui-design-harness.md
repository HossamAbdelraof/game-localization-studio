# Desktop Harness UI flow

This design maps the existing JSON-first translation Harness to a production Windows workflow. It keeps model calls behind a visible, bounded run and makes accent resolution explicit for each entry.

## Navigation

Use a persistent left rail in the desktop window:

1. **Project** — choose a game folder or import a localization file; show source format, file path, detected locale, and entry count.
2. **Characters & voices** — review extracted names, assign groups, set the project default dialect, and apply group or character overrides.
3. **Harness** — analyze entries, configure the model, run selected lines, inspect retries, and resolve errors.
4. **Review & export** — approve validated drafts, keep unresolved rows visible, and write a translated sibling file.
5. **Models** — discover LM Studio models and configure the local endpoint.

Keep the current project and run summary in the page header. The main action follows the stage: `Analyze`, `Run selected`, `Retry failed`, `Apply approved`, or `Export copy`.

## Flow

### 1. Import and analyze

- Import the JSON file into an editable logical-Unicode buffer; keep the original file immutable.
- The Harness analyzes top-level string entries and reports `N entries`, `M character candidates`, and any unsupported nested values.
- Character extraction proposes names from metadata keys and explicit `speaker:` / `character:` text. Each candidate has an evidence string and an editable name field.
- Unknown or ambiguous rows stay `Unassigned`; do not silently infer a speaker.
- CSV and PO can be edited/exported, but are outside the current translation loop until format adapters are implemented. State this before analysis.

### 2. Assign voices

Show three levels in one panel:

- **Project default**: the fallback dialect for all unassigned entries.
- **Group**: a named group such as `Hunters`, with a library accent and member count.
- **Character**: an optional explicit override for one character.

For each entry, show `Character`, `Groups`, `Accent override`, `Effective accent`, and `Source`. Resolve in this order:

```text
character override → first assigned group in the character's ordered group list → project default
```

When multiple groups have different assigned accents, display a warning naming the groups and selected precedence. Make the group order editable; never silently reorder memberships. A character override clears the conflict for that character. The model prompt receives the resolved preset's system guidance, preferred phrases, avoided phrases, and examples.

### 3. Run the Harness

The run panel shows model ID, endpoint status, selected entry count, max attempts (default 3, hard cap 3), completed count, and a `Stop run` action. Work happens per entry so one bad response does not reset successful lines.

For each selected entry:

1. Resolve its character, group list, and accent.
2. Ask the configured model for one translation while preserving the key, placeholders, and markup.
3. Decode the response and validate stable key, non-empty target, and exact placeholder/tag multiset.
4. If validation fails, send only that row again with the exact validation issue, up to three total attempts.
5. If the provider request fails, stop retrying that row and retain the error for review. A network/provider failure is distinct from a translation validation failure.

Log model ID, row key, resolved accent, accent source, attempt number, and validation result. Never include a provider token in the run log.

### 4. Review and export

- `Apply passed entries for review` merges only rows in `Passed` state into the editable JSON buffer.
- Manual edits return a row to `Pending` until the user runs `Validate manual edit`.
- Export writes a sibling `.translated.json`; it never overwrites the imported source.
- Before export, show counts for passed, unresolved, and untouched entries, plus the destination path.

## Row states and actions

| State | Meaning | Row treatment | Available action |
| --- | --- | --- | --- |
| `Pending` | Not run, or manually edited since validation | Neutral badge; preserve current draft | Run / validate |
| `Running` | Model request in progress | Spinner and attempt number | Stop run |
| `Passed` | Key, target, placeholders, and tags validate | Green badge; draft retained separately from source | Edit, revalidate, apply for review |
| `Needs review` | Validation failed after max attempts, or manual validation failed | Amber badge with exact missing/changed token details | Edit, retry this row, leave unresolved |
| `Failed` | No accent resolved, invalid preset, malformed response, or provider error | Red badge with categorized error | Fix settings, retry, or leave unresolved |
| `Unassigned` | No character could be associated with the entry | Speaker warning; effective voice falls back to project default | Assign character/group |

If no project accent is configured, show `Choose a project default accent` and disable `Run selected`. If a referenced accent file becomes invalid or disappears, retain the source and stop only affected rows with the preset ID and reload guidance.

## Arabic and English layout

- English uses a left navigation rail, left-aligned table columns, and left-to-right stage progression.
- Arabic mirrors navigation and stage progression, right-aligns labels and actions, and uses a real Arabic font with reshaping/bidi only for display strings.
- Keep stored source, keys, model prompts, and exported translations in logical Unicode order. Provide a shaped, read-only preview beside active raw-text editors.
- Do not reorder or rewrite Arabic text to make the editor look correct. Keep field labels and screen-reader announcements in the selected UI language.

## Current implementation boundary

The current native app implements JSON top-level string analysis, line-level character/group/accent controls, bounded validation retries, manual review, and safe copy export. CSV and PO remain text editing/export only. Multi-group conflicts are warned with first-listed precedence. Pause/resume, cancellation with partial-result persistence, an immutable run history, and engine-specific game adapters remain future work.
