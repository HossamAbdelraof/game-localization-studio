# Translation pack format

The pack is the contract between the Lab, the Installer and the catalog.

```text
<pack>.zip
  manifest.json
  <game-relative path>     one entry per translated file
```

`manifest.json` uses schema version `1`: `game_id`, `game_title`, optional `game_build`, `locale`, optional `dialect`, `release`, `archive_sha256` (left empty, an archive cannot hold its own hash), `files`, and optional `characters`. `game_id` is the title in lower case with only letters and digits, so the same game matches across stores.

Each file records its `path`, and the `sha256` and `size` of the archive entry:

- A file the game already ships travels as a bsdiff patch. Its `patch` field holds `original_sha256`, `result_sha256` and `result_size`, and it only applies to that exact original. The original content is never in the pack.
- A file the translation adds travels whole and has no `patch`.

Readers reject absolute paths, parent traversal, duplicate paths, executable file types, unknown schema versions, checksum mismatches and archives that expand past 1 GiB. The catalog runs the same checks before storing an upload.
