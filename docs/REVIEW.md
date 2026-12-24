> Historical review from before the installer, adapters and catalog were implemented. Current status: [ARCHITECTURE.md](ARCHITECTURE.md).

# Workspace review

## Scope and current product boundary

The native Rust workspace is the active implementation. The repository still contains the older Python server and web frontend as a historical/reference application. Users should launch the native `game-translation-lab` executable for the Windows product; Python's local HTTP server is not the intended product runtime.

The workspace has six crates: `game-translation-lab` (Lab UI), `game-translation-lab-core` (domain types), `game-translation-installer` (Installer UI), `game-translation-installer-core` (backup safety), `game-translation-pack` (pack format), and `game-translation-model-provider` (LM Studio/OpenAI-compatible provider and credential storage).

## Review findings and release blockers

1. **Arabic/English UI needs end-to-end validation.** Static Arabic labels use shaping and bidi display conversion, and the native window was previously inspected in both languages. Editable Arabic source/translation fields and all less-used screens still need review because shaping display strings can disrupt caret/edit semantics. Persisting the language preference and checking every screen are outstanding.
2. **Project file workflow needs integration validation.** JSON/CSV/PO scan, import, and export should be exercised against fixtures, including malformed input and key preservation. Do not imply arbitrary engine injection support from these generic formats.
3. **AI provider crate is unit-tested, but live chat is not yet evidenced here.** LM Studio is the preferred local test endpoint. Confirm model discovery and a bounded prompt/response with the actual model ID before claiming the in-app AI workflow complete. Hosted token access depends on the user's own provider key; there is no universal free token.
4. **Game support is narrow.** Engine adapters and actual injection workflows are not implemented as a complete supported matrix. State tested formats explicitly.
5. **Installer is not a release deliverable yet.** The UI/core scaffolding does not prove game detection, persistent original-only backup, transactional replacement, or restore. The user asked to defer creating/releasing it until the Lab release is finished.
6. **Catalog deployment is future work.** The workspace does not yet contain a Vercel API, database schema/migrations, blob storage integration, or upload/download authentication flow.
7. **Release automation is missing.** No signed, reproducible release pipeline or packaged Windows artifact has been verified. Do not publish until the Lab language and native UI acceptance criteria pass.

## Review tooling and design references

- `skills/mobbin/SKILL.md` defines the UI research workflow. No Mobbin reference was available to inspect during this review; no Mobbin pattern is claimed as an input.
- `skills/coderabbit/SKILL.md` requires an existing authenticated CLI. The `coderabbit` command was not present, so no CodeRabbit review ran. Do not install or authenticate it as part of this task.
- `skills/ralph-loop/SKILL.md` calls for bounded, evidence-based build/test/UI iterations and explicitly prohibits claiming completion without corresponding checks. Use `docs/ui-language-acceptance.md` for the language gate.

## Verification

Earlier baseline checks passed: `cargo fmt --all -- --check`, `cargo test --workspace`, and `cargo build --release -p game-translation-lab`. The model-provider crate separately passed formatting and its four unit tests. These results do not cover live LM Studio interaction, project workflows under the current changes, or full UI language acceptance. Re-run current workspace checks before a release decision.
