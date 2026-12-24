---
name: game-translation-lab
description: Translate game text with source-key fidelity, character-specific Arabic dialect/accent, validation, and portable pack export.
---

# Game Translation Lab agent workflow

Use this workflow when translating or reviewing game strings for export to Game Translation Lab.

## 1. Inspect the project

Read its manifest, source entries, glossary, and character profiles. Confirm the source and target locale, game/build, requested coverage, name policy, and whether the game requires shaped Arabic or logical Unicode Arabic. Do not assume that all sheets or lines belong to the same speaker.

## 2. Preserve the source contract

- Keep every source key unchanged and preserve ordering when the format uses ordering.
- Preserve placeholders (`{0}`, `%s`), tags, markup, escape sequences, and intentional newlines exactly.
- Do not invent content for missing context. Record an ambiguity for review.
- Keep a glossary term consistent. Preserve proper-name policy from the project.

## 3. Apply character voice

Resolve a line's speaker ID against `characters` in the project metadata. Use the profile's `accent`, `register`, `personality`, preferred terms, and avoid list. A line's `scene_accent_override` takes precedence over the character default for that line only. If speaker identity is uncertain, use the project-wide style and mark the line for review instead of assigning a dialect by guess.

`accent` describes written dialect/register (for example Egyptian, Alexandrian, Levantine, or Modern Standard Arabic). It is not an audio voice or voice-cloning instruction. Keep the character's vocabulary and emotional intent consistent without flattening every speaker into one dialect.

## 4. Validate before export

Check key equality, duplicate keys, empty translations, placeholders/tags, Unicode validity, and Arabic rendering policy. Keep translations in logical Unicode unless the target engine explicitly requires presentation-form shaping. Do not silently shape/reverse the source export; store any engine-specific transformed output as a derived install artifact.

## 5. Export

Produce the portable ZIP layout and `manifest.json` defined in [translation-pack.md](../../docs/translation-pack.md). Include translated text files, glossary, character profiles, locale/dialect, game/build target, schema version, and checksums. Exclude original game binaries, extracted source assets, and any file copied from the user's installation. Return the archive path and a short summary of translated/review-needed counts.
