# Desktop visual system

This spec is for the native Windows Studio in Rust/egui. It keeps the UI calm and information-dense enough for translation review while making project state, accent inheritance, and Harness progress easy to scan.

## Window and layout

- Start at 1180 × 760 logical pixels with a 900 × 620 minimum. Keep the navigation rail 220–250 px wide and let the content area take the remaining width.
- Use a stable shell: app title and active project in the top bar, page navigation at the side, and the primary action in a consistent location on each page.
- Prefer a 12 px spacing rhythm: 8 px within controls, 16 px between groups, and 24 px between page sections. Use cards for project summary, voice assignments, and Harness runs; avoid nesting more than two card levels.
- Keep dense translation rows in a resizable split view: source/key and character metadata on one side; target, validation, and status on the other. At narrow widths, stack these fields and retain the row key as the heading.
- Use persistent status text near the action that caused it. Harness status should be visible above the row list and per-row state should remain visible while scrolling.

## Typography and color

- Use a UI sans face for English and a bundled Arabic-capable face for Arabic. Set Arabic body text around 16–18 px and Latin UI text around 14–16 px; reserve larger sizes for page headings.
- Keep key, model ID, URL, and file-path text in a monospaced style with LTR direction even inside Arabic UI. Use a separate field style instead of reshaping identifiers.
- Use neutral dark surfaces with one blue primary action color. Reserve green for passed validation, amber for warnings/retry, and red for errors. Never use color alone: add a label/icon and readable status text.
- Maintain at least 4.5:1 contrast for normal text and a clearly visible 2 px focus ring. Disabled actions should remain readable enough to explain why they are unavailable.

## Arabic and English behavior

- Treat logical Unicode as the only stored/editable form. Never write presentation-form Arabic or visually reordered strings back into project files.
- Apply shaping and bidi transformation only to read-only display text. Keep a synchronized readable preview beside raw `TextEdit` buffers until an editor with proper cursor-aware shaping is available.
- Render mixed strings as separate direction-aware runs: Arabic sentence RTL; filenames, JSON keys, placeholders, percentages, model IDs, paths, and URLs LTR. Isolate these runs so punctuation does not jump across them.
- In Arabic, mirror navigation and form-label alignment, but keep source key, file path, and code-like data LTR. Reverse the visual order of paired actions only when it matches the reading direction; do not mirror familiar Windows icons unnecessarily.
- Set explicit Arabic accessible names and keep the spoken label in logical Unicode order. Focus order follows the visible RTL layout, then the main content in reading order.
- English must localize status, empty/error states, accent descriptions, and Harness stages, not only headings. Accent library records can stay dialect-native, with a stable English display label derived from preset metadata/ID.

## Screen patterns

1. **Projects:** project folder, scan state, supported-file list, import/editor, readable preview, and a non-destructive export action. Empty state explains the first action; errors sit beside the affected file action.
2. **Voice setup:** project default accent, group accent assignments with member count, and per-character override. Each character shows the effective accent and its source (`Project`, `Group: Hunters`, or `Character`). Conflicting group assignments require an explicit choice.
3. **Harness:** a six-step rail (`Analyze → Assign voices → Translate → Validate → Review → Export`), run model and retry count, detected character candidates, and a row table with selected state, speaker, resolved accent/source, attempt count, and validation result. Retry only failed validation rows; never silently replace a passed or manually edited row.
4. **Models:** local endpoint status, selected model, discovery action, latency/error feedback, and a concise note that hosted free tiers require the user’s own token.
5. **Export:** list output path, locale, and count of passed entries; show warnings for pending/failed lines before export.

## Interaction and accessibility

- Use keyboard-first controls with visible focus. Tab follows the layout; Enter activates the focused primary action; Escape dismisses transient popups without losing edits.
- Make row status, retry count, accent source, and validation errors screen-reader text, not icon-only decoration.
- Give long-running model actions an in-place progress state and cancel action. Keep the previous translation available if a retry fails.
- Keep error, warning, and success states recoverable: explain the problem, preserve the user’s input, and expose the next action.

## Acceptance snapshots

Review four normal states at the target minimum size: English Projects, Arabic Voice Setup, English Harness with mixed pass/fail rows, and Arabic Harness with a placeholder warning. Also inspect the empty project, model offline, and conflicting group-accent states. The production gate remains the actual Windows UI test in `docs/ui-language-acceptance.md`.
