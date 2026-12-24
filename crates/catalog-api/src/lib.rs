//! Translation catalog: pack metadata and archives in PostgreSQL.
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use game_translation_catalog_core::{MAX_ARCHIVE_BYTES, PackSummary};
use game_translation_pack::{read_pack, sha256_hex};
use serde::Deserialize;
use std::{env, sync::Arc};
use tokio_postgres::{Client, Row};

struct Config {
    database_url: String,
    /// Publishing is disabled without a token.
    publish_token: Option<String>,
}

type App = State<Arc<Config>>;
type Failure = (StatusCode, String);

const LATEST: &str = "SELECT p.id, p.game_id, g.title, p.locale, p.title, v.version, v.sha256, v.archive_bytes \
    FROM translation_packs p JOIN games g ON g.id = p.game_id \
    JOIN LATERAL (SELECT version, sha256, archive_bytes FROM pack_versions \
        WHERE pack_id = p.id ORDER BY version DESC LIMIT 1) v ON TRUE ";

/// Read the configuration from the environment and prepare the database.
pub async fn app_from_env() -> Result<Router, String> {
    let database_url = env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is not set")?;
    let publish_token = env::var("CATALOG_PUBLISH_TOKEN").ok().filter(|t| !t.trim().is_empty());
    if publish_token.is_none() {
        eprintln!("CATALOG_PUBLISH_TOKEN is not set; publishing is disabled");
    }
    migrate(&database_url).await?;
    Ok(router(Config { database_url, publish_token }))
}

fn router(config: Config) -> Router {
    Router::new()
        .route("/v1/packs", get(list_packs).post(publish))
        .route("/v1/packs/{pack_id}/versions/{version}/archive", get(archive))
        .layer(DefaultBodyLimit::max(MAX_ARCHIVE_BYTES as usize))
        .with_state(Arc::new(config))
}

// shortcut: one connection per request, add a pool when traffic makes it slow.
async fn connect(database_url: &str) -> Result<Client, String> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    // The replacement provider needs a C toolchain to build; ring does not.
    #[allow(deprecated)]
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tls = tokio_postgres_rustls::MakeRustlsConnect::new(tls);
    let (client, connection) =
        tokio_postgres::connect(database_url, tls).await.map_err(|e| e.to_string())?;
    tokio::spawn(async move {
        if let Err(error) = connection.await {
            eprintln!("catalog db connection error: {error}");
        }
    });
    Ok(client)
}

async fn migrate(database_url: &str) -> Result<(), String> {
    async fn apply(client: &mut Client) -> Result<(), tokio_postgres::Error> {
        let db = client.transaction().await?;
        // Several instances can start at once; only one may create the tables.
        db.batch_execute("SELECT pg_advisory_xact_lock(7205759403792793)").await?;
        for (table, sql) in [
            ("pack_versions", include_str!("../../../migrations/0001_translation_catalog.sql")),
            ("pack_archives", include_str!("../../../migrations/0002_pack_archives.sql")),
        ] {
            let exists: bool = db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&table]).await?.get(0);
            if !exists {
                db.batch_execute(sql).await?;
            }
        }
        db.commit().await
    }
    apply(&mut connect(database_url).await?).await.map_err(|e| e.to_string())
}

fn summary(row: Row) -> PackSummary {
    PackSummary {
        pack_id: row.get(0),
        game_id: row.get(1),
        game_title: row.get(2),
        locale: row.get(3),
        title: row.get(4),
        latest_version: row.get::<_, i64>(5) as u64,
        sha256: row.get(6),
        archive_bytes: row.get::<_, i64>(7) as u64,
    }
}

#[derive(Deserialize)]
struct PackQuery {
    game_id: Option<String>,
    locale: Option<String>,
}

async fn list_packs(
    State(config): App,
    Query(query): Query<PackQuery>,
) -> Result<Json<Vec<PackSummary>>, Failure> {
    let sql = format!(
        "{LATEST} WHERE ($1::text IS NULL OR p.game_id = $1) AND ($2::text IS NULL OR p.locale = $2) \
         ORDER BY g.title, p.locale"
    );
    let client = connect(&config.database_url).await.map_err(internal)?;
    let rows = client.query(&sql, &[&query.game_id, &query.locale]).await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(summary).collect()))
}

async fn archive(
    State(config): App,
    Path((pack_id, version)): Path<(String, i64)>,
) -> Result<impl IntoResponse, Failure> {
    let client = connect(&config.database_url).await.map_err(internal)?;
    let row = client
        .query_opt(
            "SELECT a.archive FROM pack_archives a JOIN pack_versions v USING (archive_key) \
             WHERE v.pack_id = $1 AND v.version = $2",
            &[&pack_id, &version],
        )
        .await
        .map_err(internal)?
        .ok_or((StatusCode::NOT_FOUND, "pack version not found".to_owned()))?;
    Ok(([(header::CONTENT_TYPE, "application/zip")], row.get::<_, Vec<u8>>(0)))
}

fn authorized(headers: &HeaderMap, expected: Option<&str>) -> bool {
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    // Comparing digests keeps the timing independent of the token's content.
    matches!((given, expected), (Some(given), Some(expected))
        if sha256_hex(given.trim().as_bytes()) == sha256_hex(expected.trim().as_bytes()))
}

async fn publish(
    State(config): App,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<PackSummary>), Failure> {
    if !authorized(&headers, config.publish_token.as_deref()) {
        return Err((StatusCode::UNAUTHORIZED, "invalid publish token".into()));
    }
    let bytes = body.clone();
    let (manifest, _) = tokio::task::spawn_blocking(move || read_pack(&bytes))
        .await
        .map_err(internal)?
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    if manifest.game_id.is_empty() || manifest.game_title.is_empty() || manifest.locale.is_empty() || manifest.files.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "game, locale and files are required".into()));
    }
    let pack_id = format!("{}--{}", manifest.game_id, manifest.locale);
    let title = format!("{} ({})", manifest.game_title, manifest.locale);
    let manifest_json = serde_json::to_value(&manifest).map_err(internal)?;

    let mut client = connect(&config.database_url).await.map_err(internal)?;
    let db = client.transaction().await.map_err(internal)?;
    db.execute(
        "INSERT INTO games (id, slug, title) VALUES ($1, $1, $2) ON CONFLICT (id) DO NOTHING",
        &[&manifest.game_id, &manifest.game_title],
    )
    .await
    .map_err(internal)?;
    // The update locks the row, so two uploads cannot take the same version.
    db.execute(
        "INSERT INTO translation_packs (id, game_id, locale, title, publisher_id) VALUES ($1, $2, $3, $4, 'owner') \
         ON CONFLICT (id) DO UPDATE SET title = EXCLUDED.title",
        &[&pack_id, &manifest.game_id, &manifest.locale, &title],
    )
    .await
    .map_err(internal)?;
    let version: i64 = db
        .query_one("SELECT coalesce(max(version), 0) + 1 FROM pack_versions WHERE pack_id = $1", &[&pack_id])
        .await
        .map_err(internal)?
        .get(0);
    let id = format!("{pack_id}--{version}");
    let key = format!("packs/{pack_id}/{version}.zip");
    db.execute(
        "INSERT INTO pack_versions (id, pack_id, version, archive_key, sha256, archive_bytes, manifest) \
         VALUES ($1, $2, $3, $4, $5::text, $6, $7)",
        &[&id, &pack_id, &version, &key, &sha256_hex(&body), &(body.len() as i64), &manifest_json],
    )
    .await
    .map_err(internal)?;
    db.execute("INSERT INTO pack_archives (archive_key, archive) VALUES ($1, $2)", &[&key, &body.as_ref()])
        .await
        .map_err(internal)?;
    let row = db.query_one(&format!("{LATEST} WHERE p.id = $1"), &[&pack_id]).await.map_err(internal)?;
    db.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(summary(row))))
}

/// Database errors can name hosts and queries, so clients get a generic answer.
fn internal(error: impl std::fmt::Display) -> Failure {
    eprintln!("catalog error: {error}");
    (StatusCode::INTERNAL_SERVER_ERROR, "catalog database error".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_translation_catalog_core::CatalogClient;
    use game_translation_installer_core::{BACKUP_FOLDER, install_pack, restore_originals};
    use game_translation_pack::{OutputFile, PackInfo, build_pack};

    #[test]
    fn publishing_needs_the_configured_token() {
        let headers = |value: &str| HeaderMap::from_iter([(header::AUTHORIZATION, value.parse().unwrap())]);
        assert!(authorized(&headers("Bearer secret"), Some("secret")));
        assert!(!authorized(&headers("Bearer wrong"), Some("secret")));
        assert!(!authorized(&headers("Bearer "), None));
        assert!(!authorized(&HeaderMap::new(), Some("secret")));
    }

    /// Publish, list, download, install and restore against a real database.
    #[test]
    #[ignore = "set TEST_DATABASE_URL to a disposable PostgreSQL database"]
    fn full_cycle_against_postgres() {
        let database_url = env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL is not set");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(migrate(&database_url)).unwrap();
        runtime.block_on(migrate(&database_url)).unwrap();
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let config = Config { database_url, publish_token: Some("secret".into()) };
        runtime.spawn(async move { axum::serve(listener, router(config)).await });

        let unique = format!("{}", std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos());
        let pack = |text: &str| {
            let info = PackInfo {
                game_title: format!("Cycle Test {unique}"), locale: "ar".into(), release: "1".into(), ..Default::default()
            };
            let file = OutputFile { path: "loc/en.txt".into(), original: Some(b"Hello".to_vec()), bytes: text.into() };
            build_pack(&info, &[file]).unwrap()
        };
        let mut client = CatalogClient::new(url);
        client.bearer_token = Some("wrong".into());
        assert!(client.publish(pack("أهلاً")).unwrap_err().contains("401"));
        client.bearer_token = Some("secret".into());
        assert!(client.publish(b"not a zip".to_vec()).unwrap_err().contains("400"));
        assert_eq!(client.publish(pack("أهلاً")).unwrap().latest_version, 1);
        assert_eq!(client.publish(pack("مرحبا")).unwrap().latest_version, 2);

        let game_id = format!("cycletest{unique}");
        assert!(client.list_packs(None).unwrap().iter().any(|p| p.game_id == game_id));
        assert!(client.list_packs(Some("no-such-game")).unwrap().is_empty());
        let found = client.list_packs(Some(&game_id)).unwrap();
        assert_eq!((found.len(), found[0].latest_version), (1, 2));

        let game = env::temp_dir().join(&game_id);
        std::fs::create_dir_all(game.join("loc")).unwrap();
        std::fs::write(game.join("loc/en.txt"), "Hello").unwrap();
        let backup = game.join(BACKUP_FOLDER);
        install_pack(&client.download(&found[0]).unwrap(), &game, &backup).unwrap();
        assert_eq!(std::fs::read_to_string(game.join("loc/en.txt")).unwrap(), "مرحبا");
        restore_originals(&game, &backup).unwrap();
        assert_eq!(std::fs::read_to_string(game.join("loc/en.txt")).unwrap(), "Hello");
        std::fs::remove_dir_all(game).unwrap();
    }
}
