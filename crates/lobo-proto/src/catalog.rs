use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use ts_rs::TS;

pub const CHUNK_SIZE: i64 = 256 << 20;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export)]
pub struct ModelFile {
    pub file: String,
    pub sha256: String,
    #[ts(type = "number")]
    pub size: i64,
    pub chunk_sha: Vec<String>,
}

impl ModelFile {
    pub fn url(&self, base: &str) -> String {
        format!("{}/models/{}", base.trim_end_matches('/'), self.sha256)
    }
    /// The original GGUF on Hugging Face; it serves byte ranges.
    pub fn hf_url(&self, repo: &str) -> String {
        format!("https://huggingface.co/{repo}/resolve/main/{}", self.file)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export)]
pub struct Model {
    pub id: String,
    pub file: String,
    pub sha256: String,
    pub alias: String,
    #[ts(type = "number")]
    pub size: i64,
    pub chunk_sha: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_files: Vec<ModelFile>,
    pub repo: String,
    pub name: String,
    pub quant: String,
    pub local: bool,
    // Supported on rented GPUs.
    pub gpu: bool,
    /// Offload n-gram embedding table (engram) to CPU/disk via mmap + lazy-mode.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub engram_offload: bool,
}

static CATALOG: LazyLock<Vec<Model>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../catalog.json")).expect("invalid built-in model catalog")
});

#[derive(Debug, thiserror::Error)]
#[error("unknown model {id:?}, valid: {valid}")]
pub struct UnknownModel {
    pub id: String,
    pub valid: String,
}

pub fn all() -> &'static [Model] {
    &CATALOG
}

pub fn ids() -> Vec<&'static str> {
    all().iter().map(|m| m.id.as_str()).collect()
}

pub fn get(id: &str) -> Result<&'static Model, UnknownModel> {
    all()
        .iter()
        .find(|m| m.id == id)
        .ok_or_else(|| UnknownModel {
            id: id.to_owned(),
            valid: ids().join(", "),
        })
}

impl Model {
    pub fn url(&self, base: &str) -> String {
        format!("{}/models/{}", base.trim_end_matches('/'), self.sha256)
    }
    /// The original GGUF on Hugging Face; it serves byte ranges.
    pub fn hf_url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/main/{}",
            self.repo, self.file
        )
    }
    /// All GGUF files belonging to this model (primary shard first, then extra shards).
    pub fn files(&self) -> Vec<ModelFile> {
        let mut out = Vec::with_capacity(1 + self.extra_files.len());
        out.push(ModelFile {
            file: self.file.clone(),
            sha256: self.sha256.clone(),
            size: self.size,
            chunk_sha: self.chunk_sha.clone(),
        });
        out.extend(self.extra_files.iter().cloned());
        out
    }
    /// Bytes loaded into GPU VRAM. When `engram_offload` is set, extra shards hold
    /// CPU/SSD-mapped n-gram tables rather than GPU-resident weights.
    pub fn vram_bytes(&self) -> i64 {
        if self.engram_offload {
            self.size
        } else {
            self.total_size()
        }
    }
    /// Total download size in bytes across all shards.
    pub fn total_size(&self) -> i64 {
        self.size + self.extra_files.iter().map(|f| f.size).sum::<i64>()
    }
}

pub fn min_free_mib(model_bytes: i64) -> i64 {
    (model_bytes >> 20) + 2560
}
