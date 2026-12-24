# Game Translation Lab acceptance loop

Scope: the native Windows Studio, translation catalog foundation, and Language Installer. The Vercel deployment and public release remain gated until the Lab language and native UI pass.

## Acceptance criteria

- [ ] The native Lab builds in release mode and launches as a Windows desktop app.
- [ ] Arabic and English can be switched in-app, and the choice persists after restart.
- [ ] Arabic UI text renders connected and in the correct RTL order; translation content stays logical Unicode when imported/exported.
- [ ] Projects can scan, import, edit, and export supported JSON, CSV, and PO files without overwriting the source.
- [ ] Accent presets load from files, are selectable per character, and their preferred/avoided phrasing reaches the translation model prompt.
- [ ] Accent assignment resolves as character override > character-group accent > project-wide default, with groups such as `Hunters` editable in the UI.
- [ ] Translation runs through an in-app bounded Harness loop, not a one-shot direct LLM call: inspect/extract characters, resolve accents, translate entries, validate keys/placeholders/tags, retry failed entries, then review/export.
- [ ] Installer discovers local/catalog translation packs, verifies and installs them transactionally, and restores only verified original language files.
- [ ] Custom game font selection works only through a declared game adapter and cannot silently edit unsupported game configuration.
- [ ] Catalog has versioned Postgres schema and Vercel-compatible API/client contract; no remote deployment is required in this phase.
- [ ] LM Studio models can be discovered and a translation request can complete with the configured local model.
- [ ] Formatting, workspace tests, and release build pass; actual English and Arabic native screens are inspected.

## Loop budget

Maximum 4 focused iterations. Each iteration addresses the highest priority remaining item and records the commands and observable result below. Stop only when all criteria pass or an external dependency (such as an unavailable model service) prevents completion. Do not publish a release in this loop.

## Progress

- Baseline: Arabic static labels were visibly connected and RTL in the Windows UI; English toggle rendered. Project editing and provider workflows still need end-to-end checks.
- New acceptance: provide project, group, and individual character accent assignment, with a visible and tested precedence rule.
- New acceptance: provide a native in-app translation Harness loop with visible pass state and bounded retries; LM Studio remains its model backend.
- Scope update: user reopened Installer work and requested a shared translation database plus safe backup/restore and game font selection.
- Mobbin skill: no connected Mobbin session was available, so no reference was inspected or claimed. Continue with native desktop patterns already present.
- CodeRabbit skill: CLI is not installed; do not install or authenticate as part of this task.

## Status 2026-12-24

- The Lab, Installer and catalog are implemented in Rust; `cargo test --workspace` passes with made-up files.
- A real translation run through LM Studio (`google/gemma-4-e4b`, 4 made-up lines) passed with placeholders and tags kept.
- Both release builds launch and list installed games; Arabic renders connected and in order.
- Open: catalog against a real PostgreSQL database, Vercel deployment, installs on real games, and a full click-through of both apps in Arabic and English.
