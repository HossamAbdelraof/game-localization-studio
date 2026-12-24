# Lab UI language acceptance

## Reference and review scope

The Mobbin skill is available locally, but no Mobbin browser or connected reference session was available during this review. No Mobbin screens were inspected. The skill's useful desktop adaptations remain: clear screen hierarchy, recoverable empty/error states, and explicit keyboard/focus checks. This checklist reviews the native Rust Lab UI and does not treat web styling as a substitute for Windows behavior.

## Current source review

- Static Arabic labels pass through `visual_text`, which applies Arabic shaping and bidi reordering. English labels are also sent through it in many places.
- Editable translation/source fields use raw `egui::TextEdit` content. Imported Arabic and Arabic typed into those controls therefore need a live UI check; the static label transformation does not establish that editing/rendering works.
- Accent names, summaries, and guidance are displayed without a consistent language policy. The models and packs pages also contain hard-coded Arabic labels, so the English toggle currently does not localize every visible control.
- The language choice is not read or written in `settings.json`; it returns to Arabic after restart.
- The app window was not present in the available Windows app inventory during this review, so I could not capture or verify a live Lab screenshot in this pass.

## Release acceptance checks

1. Launch the Windows executable at a normal desktop size and at a narrow window size. The window must show the native Lab UI without missing glyph boxes, clipped controls, or horizontal overflow.
2. Toggle Arabic/English on every page. Check headings, navigation, buttons, status/error messages, accent picker, provider fields, and pack/export content. No page should retain unintended strings from the other language.
3. In Arabic mode, confirm connected glyphs and correct RTL reading order in static labels, buttons, combo-box options, accent descriptions, and statuses. Check punctuation and mixed strings such as `LM Studio`, `Windows`, `JSON / CSV / PO`, filenames, and digits.
4. Paste and edit Arabic in both multiline text editors and the character-name field. Confirm glyph connection while typing, cursor movement, selection, copy/paste, punctuation placement, and stable text after focus changes. Check mixed Arabic/Latin and placeholders such as `{player_name}`.
5. In English mode, confirm Latin text remains LTR and that keys, filenames, model IDs, URLs, and placeholders are not reordered or altered.
6. Restart after selecting English and confirm the chosen language persists. If language persistence is intentionally not supported, document that behavior in the UI.
7. Navigate and edit using Tab, Shift+Tab, Enter, and arrow keys in both modes; focus order must follow the visual screen order and remain usable when text is RTL.

## Suggested `visual_text` tests

Move `visual_text` into a small private UI text module (for example `crates/lab-app/src/ui_text.rs`) and add unit tests there. Avoid asserting a particular font-specific glyph appearance. Test behavioral invariants:

- Arabic joining: a word containing joining letters is converted to presentation forms rather than left as isolated base letters.
- Bidi order: an Arabic phrase is reordered for the renderer while its logical source remains unchanged.
- Mixed text: Latin identifiers and digits remain intact and in a readable order beside Arabic.
- Markup-like placeholders: `{name}`, `%s`, and tags survive exactly and remain associated with the right sentence.
- Empty and Latin-only input: return the same visible text without panicking.
- Multiline input: each line remains separated and is shaped/reordered independently; no content is dropped.

The UI acceptance checks above are still required: unit tests cannot prove egui text editing, caret behavior, window layout, or font fallback.
