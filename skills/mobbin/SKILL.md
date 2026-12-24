---
name: mobbin-ui-research
description: Research shipped app UI patterns in Mobbin and turn them into original, accessible native Windows designs for Game Translation Lab.
---

# Mobbin UI research

Use Mobbin as a reference library for shipped product screens and flows, not as a source of assets or code. Mobbin curates mobile and web product interfaces; for this native Windows app, use it to study interaction patterns and translate the useful ideas into desktop-native layouts.

## Workflow

1. Restate the user goal and screen context before searching: task, user state, platform, and key actions.
2. Search Mobbin by flow or component (project dashboard, file picker, translation editor, model setup, progress/recovery). Prefer a small set of relevant references over broad inspiration browsing.
3. Record the pattern in plain language: information order, navigation, empty/loading/error states, density, and recovery affordances. Do not reproduce a product screen pixel-for-pixel.
4. Adapt it to the Lab design system, keyboard navigation, Windows window sizing, Arabic RTL, and English LTR. Keep translations logical Unicode; apply the app’s shaping/bidi display layer where required.
5. Implement the pattern in the native Rust UI and check both languages, narrow window sizes, focus order, and error states.
6. In the handoff, name the reference pattern and explain what was adapted. Link to references only when a usable Mobbin URL is available; never claim an inspection that did not occur.

## Constraints

- Use only access the user or connected Mobbin integration already provides. Do not create accounts, bypass login, or copy/download proprietary screen assets.
- Never embed Mobbin screenshots, logos, or copied app content in releases.
- Mobbin informs design decisions; the delivered UI remains original and follows the project’s native Windows architecture.
