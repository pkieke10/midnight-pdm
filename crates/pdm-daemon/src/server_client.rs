//! HTTP client for pdm-server REST API.

use anyhow::{Context, Result};
use pdm_core::manifest::Manifest;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerFile {
    pub rel_path: String,
    pub latest_version: i64,
    pub latest_manifest: Option<String>,
    pub is_deleted: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerVersion {
    pub version: i64,
    pub manifest_hash: String,
    pub file_size: i64,
    pub file_hash: String,
    pub author_user_id: String,
    pub device_id: String,
    pub comment: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerChange {
    pub seq: i64,
    pub rel_path: String,
    pub event_type: String,
    pub payload: serde_json::Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerLock {
    pub path: String,
    pub owner_user: String,
    pub owner_device: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockResultItem {
    pub path: String,
    pub status: String,
    pub locked_by: Option<String>,
    pub expires_at: Option<i64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockBatchResp {
    pub results: Vec<LockResultItem>,
}

pub struct ServerClient {
    http: reqwest::Client,
    base: String,
    token: String,
    vault: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("network error: {0}")]
    Net(#[from] reqwest::Error),
    #[error("server error {status}: {body}")]
    Http { status: u16, body: String },
    #[error("serialization: {0}")]
    Serde(#[from] serde_json::Error),
}

impl ServerClient {
    pub fn new(base: &str, token: &str, vault: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(300))
                .build()
                .expect("reqwest client"),
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            vault: vault.to_string(),
        }
    }

    fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        rb.bearer_auth(&self.token)
    }

    async fn check<T: serde::de::DeserializeOwned>(&self, resp: reqwest::Response) -> Result<T, ApiError> {
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(ApiError::Http {
                status: status.as_u16(),
                body: String::from_utf8_lossy(&body).into_owned(),
            });
        }
        if body.is_empty() {
            return Err(ApiError::Serde(serde::de::Error::custom("empty body")));
        }
        Ok(serde_json::from_slice(&body)?)
    }

    pub async fn ping(&self) -> Result<(), ApiError> {
        self.http
            .get(format!("{}/api/v1/ping", self.base))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    pub async fn list_vaults(&self) -> Result<Vec<serde_json::Value>, ApiError> {
        self.check(
            self.auth(self.http.get(format!("{}/api/v1/vaults", self.base)))
                .send()
                .await?,
        )
        .await
    }

    pub async fn missing_chunks(&self, hashes: &[String]) -> Result<Vec<String>, ApiError> {
        #[derive(Deserialize)]
        struct R {
            missing: Vec<String>,
        }
        let r: R = self
            .check(
                self.auth(self.http.post(format!("{}/api/v1/chunks/missing", self.base)))
                    .json(&serde_json::json!({ "hashes": hashes }))
                    .send()
                    .await?,
            )
            .await?;
        Ok(r.missing)
    }

    /// Upload chunk bytes (already compressed or raw). `codec` = "zstd"|"none".
    pub async fn upload_chunk(&self, hash: &str, codec: &str, data: &[u8]) -> Result<(), ApiError> {
        let resp = self
            .auth(
                self.http
                    .put(format!("{}/api/v1/chunks/{hash}", self.base))
                    .query(&[("codec", codec)]),
            )
            .body(data.to_vec())
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ApiError::Http { status: status.as_u16(), body });
        }
        Ok(())
    }

    /// Download stored (possibly compressed) chunk bytes.
    pub async fn download_chunk(&self, hash: &str) -> Result<Vec<u8>, ApiError> {
        let resp = self
            .auth(self.http.get(format!("{}/api/v1/chunks/{hash}", self.base)))
            .send()
            .await?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(ApiError::Http { status: 404, body: "not found".into() });
        }
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ApiError::Http { status: status.as_u16(), body });
        }
        Ok(resp.bytes().await?.to_vec())
    }

    pub async fn commit_manifest(&self, manifest: &Manifest) -> Result<(i64, String), ApiError> {
        let value = serde_json::to_value(manifest)?;
        #[derive(Deserialize)]
        struct R {
            version: i64,
            manifest_hash: String,
        }
        let r: R = self
            .check(
                self.auth(self.http.post(format!("{}/api/v1/manifests/commit", self.base)))
                    .json(&serde_json::json!({ "manifest": value }))
                    .send()
                    .await?,
            )
            .await?;
        Ok((r.version, r.manifest_hash))
    }

    pub async fn delete_file(&self, path: &str) -> Result<(), ApiError> {
        let resp = self
            .auth(
                self.http
                    .delete(format!("{}/api/v1/files", self.base))
                    .query(&[("vault_id", self.vault.as_str()), ("path", path)]),
            )
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ApiError::Http { status: status.as_u16(), body });
        }
        Ok(())
    }

    pub async fn list_files(&self) -> Result<Vec<ServerFile>, ApiError> {
        #[derive(Deserialize)]
        struct Wrapper(Vec<ServerFile>);
        // endpoint returns a bare JSON array
        let resp = self
            .auth(
                self.http
                    .get(format!("{}/api/v1/files", self.base))
                    .query(&[("vault_id", self.vault.as_str())]),
            )
            .send()
            .await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(ApiError::Http { status: status.as_u16(), body: String::from_utf8_lossy(&body).into_owned() });
        }
        Ok(serde_json::from_slice::<Vec<ServerFile>>(&body)?)
    }

    pub async fn versions(&self, path: &str) -> Result<Vec<ServerVersion>, ApiError> {
        let resp = self
            .auth(
                self.http
                    .get(format!("{}/api/v1/versions", self.base))
                    .query(&[("vault_id", self.vault.as_str()), ("path", path)]),
            )
            .send()
            .await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(ApiError::Http { status: status.as_u16(), body: String::from_utf8_lossy(&body).into_owned() });
        }
        Ok(serde_json::from_slice::<Vec<ServerVersion>>(&body)?)
    }

    pub async fn manifest(&self, path: &str, version: i64) -> Result<Manifest, ApiError> {
        let resp = self
            .auth(
                self.http
                    .get(format!("{}/api/v1/manifests", self.base))
                    .query(&[
                        ("vault_id", self.vault.as_str()),
                        ("path", path),
                        ("version", &version.to_string()),
                    ]),
            )
            .send()
            .await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(ApiError::Http { status: status.as_u16(), body: String::from_utf8_lossy(&body).into_owned() });
        }
        Ok(serde_json::from_slice::<Manifest>(&body)?)
    }

    pub async fn changes(&self, since_seq: i64) -> Result<Vec<ServerChange>, ApiError> {
        let resp = self
            .auth(
                self.http
                    .get(format!("{}/api/v1/changes", self.base))
                    .query(&[("vault_id", self.vault.as_str()), ("since_seq", &since_seq.to_string())]),
            )
            .send()
            .await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(ApiError::Http { status: status.as_u16(), body: String::from_utf8_lossy(&body).into_owned() });
        }
        Ok(serde_json::from_slice::<Vec<ServerChange>>(&body)?)
    }

    pub async fn locks_acquire(&self, paths: &[String], device_id: &str, ttl: u64) -> Result<LockBatchResp, ApiError> {
        self.check(
            self.auth(self.http.post(format!("{}/api/v1/locks/acquire", self.base)))
                .json(&serde_json::json!({
                    "vault_id": self.vault,
                    "paths": paths,
                    "ttl_secs": ttl,
                    "device_id": device_id,
                }))
                .send()
                .await?,
        )
        .await
    }

    pub async fn locks_release(&self, paths: &[String]) -> Result<LockBatchResp, ApiError> {
        self.check(
            self.auth(self.http.post(format!("{}/api/v1/locks/release", self.base)))
                .json(&serde_json::json!({
                    "vault_id": self.vault,
                    "paths": paths,
                }))
                .send()
                .await?,
        )
        .await
    }

    pub async fn locks_heartbeat(&self, paths: &[String], device_id: &str, ttl: u64) -> Result<usize, ApiError> {
        #[derive(Deserialize)]
        struct R {
            refreshed: usize,
        }
        let r: R = self
            .check(
                self.auth(self.http.post(format!("{}/api/v1/locks/heartbeat", self.base)))
                    .json(&serde_json::json!({
                        "vault_id": self.vault,
                        "paths": paths,
                        "device_id": device_id,
                        "ttl_secs": ttl,
                    }))
                    .send()
                    .await?,
            )
            .await?;
        Ok(r.refreshed)
    }

    pub async fn locks_list(&self, paths: Option<&[String]>) -> Result<Vec<ServerLock>, ApiError> {
        let mut req = self
            .auth(self.http.get(format!("{}/api/v1/locks", self.base)))
            .query(&[("vault_id", self.vault.as_str())]);
        if let Some(ps) = paths {
            if !ps.is_empty() {
                req = req.query(&[("paths", ps.join(","))]);
            }
        }
        let resp = req.send().await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        if !status.is_success() {
            return Err(ApiError::Http { status: status.as_u16(), body: String::from_utf8_lossy(&body).into_owned() });
        }
        Ok(serde_json::from_slice::<Vec<ServerLock>>(&body)?)
    }

    pub async fn force_unlock(&self, path: &str, reason: &str) -> Result<bool, ApiError> {
        #[derive(Deserialize)]
        struct R {
            released: bool,
        }
        let r: R = self
            .check(
                self.auth(self.http.post(format!("{}/api/v1/locks/force", self.base)))
                    .json(&serde_json::json!({
                        "vault_id": self.vault,
                        "path": path,
                        "reason": reason,
                    }))
                    .send()
                    .await?,
            )
            .await?;
        Ok(r.released)
    }
}

/// Convenience: anyhow error with context.
pub fn ctx<T>(r: Result<T, ApiError>, what: &str) -> Result<T> {
    r.map_err(|e| anyhow::anyhow!("{what}: {e}"))
}
