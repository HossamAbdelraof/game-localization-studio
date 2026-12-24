# Translation harness and accent assignment flow

## End-to-end harness loop

The Studio should orchestrate a reviewable line-by-line workflow. The model is a worker inside the harness; project state, character/group voice resolution, validation, retries, and export stay controlled by the app.

```text
Import project entries
  → Extract and review character names
  → Group characters and resolve project/group/character accents
  → Translate eligible lines with resolved character guidance
  → Validate placeholders, tags, keys, and required formatting
       ↘ retry failed lines only, then validate again
  → Review approved and unresolved lines
  → Export the translated copy / pack
```

### Stage behavior

1. **Import** — Select a game folder or translation file; show detected files, locale/format where known, entry count, and an immutable source reference. Keep source keys and formatting metadata separate from editable translated text.
2. **Extract characters** — Ask the selected model to suggest speaker/name candidates from dialogue and metadata. Show evidence and confidence, merge duplicates, and require user review before assigning speakers. Preserve unknown speakers as unassigned.
3. **Group and assign voice** — Set the project default dialect, create/select groups, assign a library accent to a group, and optionally override one character. Show effective accent and origin for every character before continuing.
4. **Translate** — Run the harness per entry or small batch, passing source text, stable character ID, resolved accent guidance, glossary, and placeholders. Store raw model output as a draft; do not write into the source file.
5. **Validate and retry** — Compare source and draft placeholders/tags and check key/format constraints. Show pass/fail reasons per line. Retry only failed lines with their error list and original context; cap retries (suggested default: 2) and leave unresolved failures for review.
6. **Review and export** — Filter by status, speaker, accent source, and validation result. Let users edit a draft, rerun validation, approve, or mark unresolved. Export only after a summary displays approved, failed, and untouched counts; write a sibling translated file or pack, never overwrite the input.

The run header should show stage, completed/total entries, and pause/resume/cancel. Each line should expose a compact audit trail: model ID, resolved accent and origin, validation findings, retry count, and user edit state. Keep an explicit “Stop before export” boundary so output is a user decision.

## Assignment precedence

The project chooses one default Arabic dialect. A user may then assign a library accent to a character group, such as Hunters, and may set a character-specific accent when that voice needs to differ. Resolution order is:

```text
character override > group assignment > project default
```

The editor should show the effective accent and where it came from. If a character belongs to multiple groups with conflicting accents, show a conflict badge and ask the user to select one group as the voice source or set a character override. Never choose between conflicting groups silently.

## Native screen flow

1. **Run rail** — Persistent six-stage progress header: Import, Characters, Voices, Translate, Validate, Review & export. Current stage is highlighted; completed stages show counts and can be reopened without losing downstream drafts.
2. **Project voice** — Accent library card selector for the default dialect, with `Use as project default`, a short style sample, and `Preview`.
3. **Groups** — Searchable group list. Select or create a group, select its accent from the same library, then apply. Show member count and the number of characters whose effective accent changes. Include a clear action to remove the group assignment and inherit the project default.
4. **Characters** — Searchable character list with group membership, current effective accent, and origin badge (`Project`, `Group: Hunters`, or `Character`). A character row opens an explicit override selector; `Use inherited accent` clears the override.
5. **Review table** — Entry key/source/draft, speaker, effective accent + origin, validation status, retry count, and approval state. `Retry failed` acts only on failed rows. `Export` stays disabled until there are no pending model jobs and reports unresolved validation failures before opening the save dialog.

In English, use left-to-right lists and labels. In Arabic, preserve logical Unicode in stored values and inputs, and shape/bidi only in display widgets. Keep action placement and reading order right-to-left. A screen reader should announce the accent and its origin, not only a colored badge.

## States

- **Loading:** Show skeleton rows and “Loading accent library…” / «جارٍ تحميل مكتبة اللهجات…».
- **Empty library:** Explain that preset JSON files belong in the accents folder and offer `Reload accent library`.
- **Empty group/character filter:** Keep the search query and offer `Clear search`.
- **Invalid preset:** Exclude it from selection, show its filename and validation reason, and provide `Reload` after the user fixes the file.
- **Conflict:** Identify each competing group and accent by name; require a choice or character override before marking voice assignment resolved.
- **Saved:** Show the count of affected characters and the new effective accent labels.
- **Harness running:** Show stage and line progress plus pause, resume, and cancel. Preserve completed line drafts if cancelled.
- **Validation failure:** Keep the draft and list exact missing/changed placeholders or tags. Offer retry for this line or all failed lines; never erase user edits silently.
- **Retry exhausted:** Mark unresolved, retain source and latest draft, and route to review without looping further.
- **Export summary:** State approved, unresolved, and untouched counts, output format, and destination before writing a new output file.

## Domain schema proposal

```rust
struct ProjectVoiceSettings {
    default_accent_id: String,
    groups: Vec<CharacterGroup>,
    characters: Vec<CharacterProfile>,
}

struct CharacterGroup {
    id: String,
    name: String,
    character_ids: Vec<String>,
    accent_id: Option<String>, // None means inherit project default
}

struct CharacterProfile {
    // existing fields ...
    accent_id: Option<String>, // explicit override only
}

struct TranslationRun {
    id: String,
    status: RunStatus,
    model_id: String,
    retry_limit: u8,
    entries: Vec<TranslationEntry>,
}

struct TranslationEntry {
    key: String,
    source: String,
    draft: Option<String>,
    speaker_id: Option<String>,
    resolved_accent_id: Option<String>,
    accent_source: Option<AccentSource>,
    validation_errors: Vec<String>,
    retry_count: u8,
    review_state: ReviewState,
}
```

Resolve `CharacterProfile.accent_id` first, then the single matching assigned group accent, then `ProjectVoiceSettings.default_accent_id`. If multiple matching groups have different assigned accents, return a conflict result rather than a guessed accent. Feed the resolved preset into `prompt_guidance`; keep the source of the assignment available to UI and prompt assembly for traceability.

Each harness entry stores model output separately from source data. Validation determines whether an entry can be approved; retry changes only the draft and retry count. Export reads approved entries and the original metadata, then writes a new file or pack.
