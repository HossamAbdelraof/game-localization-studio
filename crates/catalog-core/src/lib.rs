//! Domain and repository contract for the shared translation-pack catalog.
//!
//! PostgreSQL stores searchable metadata and the immutable pack archives. The
//! server validates an archive before committing a version.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub engine: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackVersion {
    pub id: String,
    pub game_id: String,
    pub locale: String,
    pub version: u64,
    pub title: String,
    pub description: Option<String>,
    pub archive_key: String,
    pub sha256: String,
    pub archive_bytes: u64,
    pub publisher_id: String,
}

/// Small catalog listing returned to the Windows installer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSummary {
    pub pack_id: String,
    pub game_id: String,
    pub game_title: String,
    pub locale: String,
    pub title: String,
    pub latest_version: u64,
    pub sha256: String,
    pub archive_bytes: u64,
}

/// Largest archive the catalog stores and the clients accept.
// shortcut: Vercel Functions cap bodies at 4.5 MB, move archives to Vercel Blob
// when a pack outgrows this.
pub const MAX_ARCHIVE_BYTES: u64 = 4_400_000;

/// Blocking client intended to be called from a worker thread in the native
/// apps. It never downloads archives implicitly.
#[derive(Clone, Debug)]
pub struct CatalogClient {
    pub base_url: String,
    pub bearer_token: Option<String>,
}

impl CatalogClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim().trim_end_matches('/').to_owned(),
            bearer_token: None,
        }
    }

    fn send(&self, request: reqwest::blocking::RequestBuilder) -> Result<reqwest::blocking::Response, String> {
        let response = request.send().map_err(|e| format!("catalog is unreachable: {e}"))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let reason: String = response.text().unwrap_or_default().chars().take(300).collect();
        Err(format!("catalog answered {status}: {reason}"))
    }

    fn http(&self, seconds: u64) -> Result<reqwest::blocking::Client, String> {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(seconds))
            .build()
            .map_err(|e| e.to_string())
    }

    /// Latest version of every pack, optionally for a single game.
    pub fn list_packs(&self, game_id: Option<&str>) -> Result<Vec<PackSummary>, String> {
        let mut url = format!("{}/v1/packs", self.base_url);
        if let Some(game_id) = game_id {
            url.push_str(&format!("?game_id={}", encode_component(game_id)));
        }
        self.send(self.http(20)?.get(url))?.json().map_err(|e| e.to_string())
    }

    /// Download the listed version and verify its size and hash.
    pub fn download(&self, pack: &PackSummary) -> Result<Vec<u8>, String> {
        if pack.archive_bytes > MAX_ARCHIVE_BYTES {
            return Err("pack archive is too large".into());
        }
        let url = format!(
            "{}/v1/packs/{}/versions/{}/archive",
            self.base_url,
            encode_component(&pack.pack_id),
            pack.latest_version
        );
        let mut bytes = Vec::new();
        self.send(self.http(300)?.get(url))?
            .take(pack.archive_bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 != pack.archive_bytes
            || !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(&pack.sha256)
        {
            return Err("downloaded pack does not match the catalog checksum".into());
        }
        Ok(bytes)
    }

    /// Upload an archive as the next version of its game and locale.
    pub fn publish(&self, archive: Vec<u8>) -> Result<PackSummary, String> {
        let token = self.bearer_token.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let token = token.ok_or("a publish token is required")?;
        if archive.len() as u64 > MAX_ARCHIVE_BYTES {
            return Err(format!(
                "the pack is {:.1} MB and the catalog accepts up to {:.1} MB; save it as a ZIP instead",
                archive.len() as f64 / 1e6,
                MAX_ARCHIVE_BYTES as f64 / 1e6
            ));
        }
        if !self.base_url.starts_with("https://") && !is_local(&self.base_url) {
            return Err("publishing over the network requires an https:// catalog address".into());
        }
        let request = self.http(300)?.post(format!("{}/v1/packs", self.base_url));
        self.send(request.bearer_auth(token).header("content-type", "application/zip").body(archive))?
            .json()
            .map_err(|e| e.to_string())
    }
}

fn is_local(url: &str) -> bool {
    let host = url.strip_prefix("http://").unwrap_or_default();
    let host = host.split(['/', '?', '#']).next().unwrap_or_default();
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

fn encode_component(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

impl PackVersion {
    pub fn validate(&self) -> Result<(), CatalogError> {
        for (field, value) in [
            ("id", self.id.as_str()),
            ("game_id", self.game_id.as_str()),
            ("locale", self.locale.as_str()),
            ("title", self.title.as_str()),
            ("archive_key", self.archive_key.as_str()),
            ("publisher_id", self.publisher_id.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(CatalogError::Invalid(format!("{field} is required")));
            }
        }
        if self.version == 0 {
            return Err(CatalogError::Invalid("version must be at least 1".into()));
        }
        if self.archive_bytes == 0 {
            return Err(CatalogError::Invalid("archive must not be empty".into()));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(CatalogError::Invalid(
                "sha256 must contain exactly 64 hexadecimal characters".into(),
            ));
        }
        if self.locale.contains(' ') || self.locale.starts_with('-') || self.locale.ends_with('-') {
            return Err(CatalogError::Invalid(
                "locale must be a language tag".into(),
            ));
        }
        Ok(())
    }

    pub fn verify_archive(&self, archive: &[u8]) -> Result<(), CatalogError> {
        if archive.len() as u64 != self.archive_bytes {
            return Err(CatalogError::Invalid(
                "archive size does not match metadata".into(),
            ));
        }
        let digest = Sha256::digest(archive);
        let actual = format!("{digest:x}");
        if !actual.eq_ignore_ascii_case(&self.sha256) {
            return Err(CatalogError::Invalid(
                "archive checksum does not match metadata".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogError {
    Invalid(String),
    NotFound,
    VersionConflict { expected: u64, actual: u64 },
    DuplicateVersion,
}

/// Storage adapters must insert versions transactionally and never update a
/// published version. Archive bytes belong in an object store, not Postgres.
pub trait CatalogRepository {
    fn publish(&mut self, version: PackVersion) -> Result<(), CatalogError>;
    fn latest(&self, game_id: &str, locale: &str) -> Option<&PackVersion>;
    fn list(&self, game_id: &str, locale: Option<&str>) -> Vec<&PackVersion>;
}

/// Small in-memory adapter used by local contract tests and previews.
#[derive(Default)]
pub struct MemoryCatalog {
    versions: BTreeMap<(String, String, u64), PackVersion>,
}

impl CatalogRepository for MemoryCatalog {
    fn publish(&mut self, version: PackVersion) -> Result<(), CatalogError> {
        version.validate()?;
        let existing = self.latest(&version.game_id, &version.locale);
        let expected = existing.map_or(1, |v| v.version + 1);
        if version.version != expected {
            return Err(CatalogError::VersionConflict {
                expected,
                actual: version.version,
            });
        }
        let key = (
            version.game_id.clone(),
            version.locale.clone(),
            version.version,
        );
        if self.versions.contains_key(&key) {
            return Err(CatalogError::DuplicateVersion);
        }
        self.versions.insert(key, version);
        Ok(())
    }

    fn latest(&self, game_id: &str, locale: &str) -> Option<&PackVersion> {
        self.versions
            .iter()
            .filter(|((game, tag, _), _)| game == game_id && tag == locale)
            .max_by_key(|((_, _, version), _)| version)
            .map(|(_, version)| version)
    }

    fn list(&self, game_id: &str, locale: Option<&str>) -> Vec<&PackVersion> {
        self.versions
            .values()
            .filter(|v| v.game_id == game_id && locale.is_none_or(|tag| v.locale == tag))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(version: u64) -> PackVersion {
        PackVersion {
            id: format!("pack-v{version}"),
            game_id: "game-1".into(),
            locale: "ar-SA".into(),
            version,
            title: "Arabic translation".into(),
            description: None,
            archive_key: format!("packs/game-1/ar-SA/{version}.zip"),
            sha256: format!("{}", "a".repeat(64)),
            archive_bytes: 12,
            publisher_id: "user-1".into(),
        }
    }

    #[test]
    fn version_metadata_validation_rejects_bad_digest_and_zero_version() {
        let mut value = pack(1);
        value.sha256 = "not-a-digest".into();
        assert!(value.validate().is_err());
        value = pack(0);
        assert!(value.validate().is_err());
    }

    #[test]
    fn archive_bytes_are_verified_before_publish() {
        let bytes = b"pack bytes";
        let mut value = pack(1);
        value.sha256 = format!("{:x}", Sha256::digest(bytes));
        value.archive_bytes = bytes.len() as u64;
        assert!(value.verify_archive(bytes).is_ok());
        assert!(value.verify_archive(b"wrong").is_err());
    }

    #[test]
    fn publication_requires_monotonic_versions_per_game_and_locale() {
        let mut catalog = MemoryCatalog::default();
        assert!(catalog.publish(pack(1)).is_ok());
        assert_eq!(catalog.latest("game-1", "ar-SA").unwrap().version, 1);
        assert!(matches!(
            catalog.publish(pack(3)),
            Err(CatalogError::VersionConflict {
                expected: 2,
                actual: 3
            })
        ));
        assert!(catalog.publish(pack(2)).is_ok());
        assert_eq!(catalog.list("game-1", Some("ar-SA")).len(), 2);
        assert_eq!(catalog.latest("game-1", "ar-SA").unwrap().version, 2);
    }

    #[test]
    fn publish_token_is_only_sent_to_https_or_this_computer() {
        for url in ["http://127.0.0.1:3000", "http://localhost", "http://[::1]:3000/x"] {
            assert!(is_local(url), "{url}");
        }
        for url in ["http://example.com", "http://localhost.evil.com", "http://127.0.0.1@evil.com"] {
            assert!(!is_local(url), "{url}");
        }
        let mut client = CatalogClient::new("http://example.com/");
        assert!(client.publish(vec![1]).unwrap_err().contains("token"));
        client.bearer_token = Some("secret".into());
        assert!(client.publish(vec![1]).unwrap_err().contains("https"));
    }

    #[test]
    fn catalog_client_paths_escape_user_values() {
        assert_eq!(encode_component("game id/ar"), "game%20id%2Far");
    }
}
