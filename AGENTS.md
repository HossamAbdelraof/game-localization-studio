# Game Translation Lab project rules

- The Rust workspace in `Cargo.toml` is the target implementation. Do not add new Python or C# application features.
- Treat `docs/ARCHITECTURE.md` and `docs/translation-pack.md` as the contracts for application boundaries and exported data.
- Keep game-specific adapters isolated. Never patch original game files during extraction or translation.
- Never create a backup from a file known to be installed by a translation pack. Reuse only a backup whose original hash has been verified.
- Preserve source keys, placeholders, tags, formatting, and line breaks unless the game format explicitly requires a documented transform.
- Character dialect/accent belongs in a `CharacterProfile`. Use a scene override only when the voice intentionally changes in that scene. Keep names and glossary terms consistent.
- Export translated source and metadata only. Do not export extracted proprietary game assets, executables, or original language binaries.
- Before handing off a translation, run the available pack validation and include a manifest, locale, game/build target, and checksum.
- For UI reference work, follow `skills/mobbin/SKILL.md`; adapt patterns into the original native Windows design.
- Before handoff/release, follow `skills/coderabbit/SKILL.md` when the CLI is already available and authenticated; do not stage or publish as part of review.
- For sustained feature work, follow `skills/ralph-loop/SKILL.md` with explicit acceptance criteria, bounded iterations, and actual build/test/UI evidence.
