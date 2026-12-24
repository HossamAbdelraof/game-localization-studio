# Desktop UI information architecture

## Product intent

Game Translation Lab is a native Windows workspace for building and reviewing a game translation. It keeps imported source data intact and runs model work through a controlled Harness loop. The user owns project voice choices and the final export.

## Shell and navigation

Use a resizable desktop window with a minimum useful size around 900 × 620 px and a persistent navigation rail. Keep the active project name and current target locale visible in the header. Navigation follows the order of work:

1. **Projects** — choose a game folder, scan supported text files, import a source, and see its format and path.
2. **Voices** — choose the project default dialect; create or choose a character group (for example, Hunters); assign a group accent; edit a character override; inspect the effective accent and its origin.
3. **Harness** — analyze imported JSON strings, review character candidates, assign a speaker/group/accent per entry, run translation and validation, then revise or approve entries.
4. **Review & Export** — filter by validation and approval state, inspect an export summary, and write a translated sibling file or supported pack.
5. **Models & Settings** — discover LM Studio models, set the local endpoint and selected model, and choose the UI language.

Use a compact stage rail across the top of project work (Import → Voices → Harness → Review & Export). Reopening a completed stage must keep drafts and assignments.

## Screen map

### Projects

- Empty state: “Choose a game folder” as the primary action, plus a small note that the app scans JSON, CSV, and PO text files.
- Ready state: selected path, scan count, file list with filename/extension, import action, and source integrity note.
- Editor state: source buffer stays in logical Unicode; show a shaped Arabic preview beside or below it. Provide “Export translated copy” and never overwrite the imported file.
- Unsupported or large file states state the reason and next action in the current UI language.

### Voices

- **Project default** card uses the validated accent library and shows a short style description.
- **Groups** list shows group name, member count, selected accent, and affected-character count. Add/edit group and clear assignment controls are visible.
- **Characters** list shows source name, group membership, effective accent, and origin badge (`Project`, `Group: Hunters`, or `Character override`).
- An override selector includes `Use inherited accent`. Multiple assigned groups with differing accents show a conflict requiring user resolution or a character override.

### Harness

1. Analyze imported JSON and display extracted candidate names with evidence where available.
2. Let the user correct the character assignment on each row; groups and direct accent override remain editable there.
3. Show selected model, run scope, and a retry cap of three attempts before starting.
4. During a run show completed/total count and states: Pending, Translating, Validating, Passed, Needs review, Failed.
5. The harness translates one row at a time or in a small bounded batch. It validates stable keys, placeholders, markup, and non-empty output. Only validation failures retry; connection/provider errors stop that row with a clear error.
6. Each row retains source, draft, resolved accent and origin, attempt count, and validation reason. Manual edits require validation before apply/export.

### Review & Export

- Filters: status, speaker, group, effective accent/origin, and unresolved validation.
- Side-by-side source and target with shaped Arabic preview, stable key, and validation findings.
- Export summary includes translated, approved, unresolved, and untouched counts, output format, and destination.
- Export is disabled while a run is active. It writes a new sibling output and does not mutate the source.

### Models & Settings

- Local LM Studio endpoint defaults to `http://127.0.0.1:1234/v1`; model discovery is asynchronous and has empty/loading/error states.
- Show selected model ID and endpoint. Explain that local LM Studio needs no token; hosted free-tier providers still require the user’s own token.
- Persist language choice. Language controls must update all visible labels and status messages without changing stored translation strings.

## Component hierarchy

```text
StudioWindow
├─ ProjectHeader (project, locale, save/export state)
├─ WorkflowStageRail
├─ NavigationRail
└─ ActiveWorkspace
   ├─ ProjectFileList + SourceEditor + ArabicPreview
   ├─ ProjectAccentCard + GroupList + CharacterList + AccentOriginBadge
   ├─ HarnessRunControls + CharacterCandidates + TranslationEntryTable + RunLog
   ├─ ReviewFilters + TranslationDiff + ValidationPanel + ExportSummary
   └─ ProviderStatus + ModelPicker + LanguagePicker
```

## Language, RTL, and accessibility

- Store all Arabic as logical Unicode. Apply Arabic shaping and bidi only to display text; do not reshape editor buffers, source keys, or exported data.
- Use the correct Amiri font fallback for Arabic. In Arabic mode, align reading order and navigation to RTL; keep technical identifiers and paths LTR with bidi isolation.
- Give every row status, accent-origin badge, and action an accessible text label; never encode state by color alone.
- Keep keyboard order aligned with visible reading order. Preserve focus after status updates and model responses.
- English mode must not show unexplained Arabic-only preset descriptions or stale Arabic status text.

## Native visual direction

Use a calm desktop workspace: persistent navigation, one clear primary action per stage, dense but scannable entry rows, and explicit progress/recovery states. Keep accent library cards as secondary content and reserve strong color for current stage, validation state, and conflict alerts. Adapt patterns into an original Windows design; no third-party screen should be copied.

The Mobbin workflow could not be completed in this session because no connected Mobbin reference session was available. This document makes no claim that a Mobbin screen was inspected.
