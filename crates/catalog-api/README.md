# Catalog API

Axum service that keeps pack metadata and archives in PostgreSQL. It creates its tables on first start.

| Route | Purpose |
|---|---|
| `GET /v1/packs?game_id=&locale=` | Latest version of every pack |
| `GET /v1/packs/{pack_id}/versions/{version}/archive` | The pack ZIP |
| `POST /v1/packs` | Publish the ZIP body as the next version; needs `Authorization: Bearer <CATALOG_PUBLISH_TOKEN>` |

| Variable | Meaning |
|---|---|
| `DATABASE_URL` | PostgreSQL address; add `?sslmode=require` for a hosted database |
| `CATALOG_PUBLISH_TOKEN` | Long random secret; publishing is disabled without it |
| `HOST`, `PORT` | Local server only, default `127.0.0.1:3000` |

## Run locally

```powershell
cargo run -p game-translation-catalog-api
```

## Deploy to Vercel

1. Import the repository in Vercel and set the project's Root Directory to `crates/catalog-api`. Keep "Include files outside the root directory" enabled: the crate uses the workspace.
2. Add Neon from the Vercel Marketplace to the project. It sets `DATABASE_URL`.
3. Add `CATALOG_PUBLISH_TOKEN` to the project's environment variables, then deploy.
4. Put the deployment address and the token in the Lab's "Pack and publish" page.

Archives are limited to 4.4 MB because Vercel Functions cap request and response bodies at 4.5 MB. Larger packs can still be saved as a ZIP and installed from the file.

## Test status

`full_cycle_against_postgres` publishes, lists, downloads, installs and restores a made-up game. It is ignored unless requested, and has not been run against a real database yet. The Vercel deployment has not been tried yet either.

```powershell
$env:TEST_DATABASE_URL = "postgres://..."; cargo test -p game-translation-catalog-api -- --ignored
```
