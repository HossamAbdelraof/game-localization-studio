//! What the desktop apps and the catalog server share: listings and the client.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;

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

    /// The checksum comes from the same server as the pack, so plain HTTP is
    /// only trusted on this computer.
    fn http(&self, seconds: u64) -> Result<reqwest::blocking::Client, String> {
        if !self.base_url.starts_with("https://") && !is_local(&self.base_url) {
            return Err("a catalog on the network requires an https:// address".into());
        }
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
    host == "[::1]" || matches!(name, "127.0.0.1" | "localhost" | "[::1]")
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

#[cfg(test)]
mod tests {
    use super::*;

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
