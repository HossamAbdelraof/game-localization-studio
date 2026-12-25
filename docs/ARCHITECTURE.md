# Game Translation Lab architecture

## Current Rust workspace

The workspace is the native product. The Lab and Installer are separate Windows desktop executables The Lab is a Tauri 2 app with a static HTML/CSS/JS front end (WebView2 shapes and orders editable Arabic); the Installer uses eframe/egui. The Python app and `web/` assets remain in this GitHub checkout as a legacy reference; they are not the native runtime.

```text
crates/
  lab-app/          Game Translation Lab UI (Tauri) and local project workflows
  lab-core/         Translation entries, character/accent profiles, validation
  model-provider/   OpenAI-compatible HTTP client for LM Studio and hosted endpoints;
                    Windows-native credential storage for provider secrets
  game-adapters/    Installed-game discovery; Unreal, Unity, Godot, Ren'Py, RPG Maker and loose text formats
  agent/            Translation agent: wiki lookup, characters, translate, check, repair
  app-ui/           Fonts and theme shared by both apps
  pack-format/      Versioned translation pack and manifest contracts
  installer-app/    Separate native Language Installer UI
  installer-core/   Transactional install, verified backup and restore
  catalog-core/     Catalog types and HTTP client used by both apps
  catalog-api/      Catalog server: local binary and Vercel Function
migrations/         PostgreSQL schema
accents/            Editable written-dialect accent presets (JSON)
skills/             Agent translation workflow and design/review/loop guidance
docs/               Architecture, pack contract, review, UI acceptance
```

## Runtime boundaries and data flow

```text
Game folder -> Lab project scan/import -> source entries + character profiles
           -> manual/AI translation -> validation -> portable pack export
Portable pack -> Installer detects target -> verified original backup -> install/restore
Portable pack -> catalog API -> PostgreSQL -> Installer download
```

The Lab is a local desktop app and should operate on user-selected project/game folders. The model provider supports local LM Studio and OpenAI-compatible endpoints. A hosted provider key is optional, stored through the OS credential store, and is not a product-wide free token. Model discovery and chat are provider operations; translating a string must keep its source key and formatting metadata.

Character voice is written dialect/register, not audio cloning. `CharacterProfile.accent_id` references one of the accent JSON presets. Accent guidance and character-specific vocabulary should be passed to translation actions and carried in project/pack metadata.

## Installer backup invariant

The Installer is a separate app. It must identify pristine originals, record their hashes, and reuse only a verified original backup. A currently installed translation must never become the backup source. Installation should stage and verify replacements before applying them and restore only from the original backup.

## Catalog deployment target

`catalog-api` runs as a local server or as a Vercel Function backed by a PostgreSQL database such as Neon. Upload validates the token, manifest, limits and file hashes, then stores metadata and archive in one transaction. Published versions are immutable. Archives live in PostgreSQL while packs stay under the 4.4 MB Vercel body limit; move them to object storage if that becomes too small.

## Current implementation status

- Covered by automated tests with made-up files: engine extraction and building, pack round trip, install, update, rollback, restore, and the translation loop.
- Not verified yet: the catalog against a real PostgreSQL database, the Vercel deployment, and installs on real games.
- The translation agent (`crates/agent`) studies the game (wiki and text), translates scene by scene, checks and repairs lines and asks the user when unsure.
- Not supported: IoStore containers, LZMA bundles, `.rpa`/`.rpyc` scripts and compiled Godot `.translation` files.

## Release gate

Do not publish a release until the native Windows app launches, Arabic is shaped and ordered correctly in both labels and editable text, English/Arabic switching works throughout the app, project import/export and provider flows have been exercised, and a release build succeeds.
