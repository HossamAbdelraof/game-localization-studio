---
name: game-translation-lab
description: Translate game text via self-contained Game Translation Lab Agent Packs (shards/*.tsv + dialects + characters + glossary + validator), consulting the user on dialects and preferences before translating.
---

# Game Translation Lab — External Agent Workflow

Any coding agent (Codex, Claude Code, Antigravity, Gemini CLI) can translate games using Studio's self-contained **Agent Pack** without installing global skills. Every exported pack already includes `INSTRUCTIONS.md`, `AGENT_PROMPT.txt`, `casting.json`, `dialects/*.json`, `characters.json`, `glossary.json`, `manifest.json`, `shards/*.tsv`, and `validate_pack.py`.

## Two Entry Modes

- **Mode A — Exported Agent Pack folder:** The user gives you a pack folder exported by **Game Translation Lab** (`Agent Pack`). Start directly at step 1 below.
- **Mode B — Raw game folder or text file:** The user gives you a game/file path. Extract it to a temporary pack folder first using the headless Studio bridge:
  ```powershell
  gtl-agent-bridge export --input "<game_dir_or_file>" --out "<temp_pack_dir>" --title "<Game Name>"
  ```
  Then follow the same steps below, and validate/import back with:
  ```powershell
  gtl-agent-bridge import --input "<game_dir_or_file>" --pack "<temp_pack_dir>" --out-json "<merged_output>"
  ```

## Workflow

### 1. Inspect the Pack
Read `manifest.json`, `INSTRUCTIONS.md`, `casting.json`, `characters.json`, `glossary.json`, `dialects/*.json`, and representative sample rows across `shards/*.tsv` to identify the protagonist (and gender), speaking NPCs, factions/groups, regions, key lore terms, and UI/item vs dialogue categories.

### 2. Consult the User BEFORE Translating (Mandatory)
Present a concise summary to the user and ask for their approval/preferences before editing `shards/*.tsv`:
- **Proposed dialect casting:** Suggest dialects from `dialects/*.json` (all 12 built-in Studio dialects) for the protagonist, each main character, and each faction/group/region (e.g., `modern_standard` for items/UI, `direct_arabic` for stoic warriors, `egyptian_warm` for elders, `alexandrian` for sailors, etc.).
- **Proper-names policy:** Keep titles/keys (`_NAME`, `_TITLE`, `_LOC`, `NAME_*`, `INV_NAME_*`) in English and transliterate names phonetically inside Arabic sentences, translate everything, or keep English inline.
- **Tone & style preferences:** Any specific dialect tweaks, humor/formality level, or special terminology.
- **Rollout:** Smoke test on 1 shard first, or translate all shards in parallel.

Wait for the user's choices, then save the approved casting/names/terms to `characters.json`, `glossary.json`, and `casting.json`.

### 3. Translate Shards Cleanly (Parallel When Large)
- Edit **ONLY column 7 (`translation`)** in `shards/*.tsv`. Never modify columns 1–6 (`id`, `key`, `speaker`, `dialect`, `context`, `source`) or the header.
- Keep every row on **one physical line** (encode `\n`, `\r`, `\t`, `\\`).
- Preserve every placeholder, markup tag, escape code, `CC:` / `NO_CC:` prefix, and `- ` speaker line with exact multiplicity.
- For `<hpage>` conversations, switch to the protagonist's voice and gender after `<hpage>`.
- Write natural Arabic in **logical UTF-8** (no tashkeel/diacritics, no pre-shaped Presentation Forms-B).
- Follow each speaker's dialect strictly without leaking formal MSA or other dialects.
- When translating multiple shards, you can fan out `shards/*.tsv` in parallel across subagents.

### 4. Validate & Repair Loop
Run the bundled validator from inside the pack folder:
```bash
python validate_pack.py .
```
Fix every flagged row in up to 3 repair passes until it reports **`PASS`** with `0` failed rows and `0` metadata errors.

### 5. Handback Summary
Report: total translated/passed/skipped counts, dialect breakdown, updated metadata files (`characters.json`, `glossary.json`, `casting.json`), and the exact pack folder path ready for Studio's **Import Agent Pack** button.

## Portable ZIP Pack Exports
For packaging completed translations into a distributable ZIP pack for the Language Installer or catalog API, follow [translation-pack.md](../../docs/translation-pack.md). Exclude original game binaries, extracted source assets, and executables.
