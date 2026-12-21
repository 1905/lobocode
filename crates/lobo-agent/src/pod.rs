use crate::{
    Error, LogSource, Result,
    process::{self, LlamaArgs},
    runner::*,
    source::{ChunkSource, HttpSource, Source, redact_url},
};
use async_trait::async_trait;
use lobo_proto::{DownloadProgress, GoTime, Timings, catalog};
use std::{
    future::Future,
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicI64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub const LLAMA_BIN: &str = "/app/llama-server";
pub const CUDA_LD_PATH: &str = "/app:/usr/local/cuda/lib64";
pub const MODEL_DIR: &str = "/models";
pub const SLOW_CHECK_AFTER: Duration = Duration::from_secs(20);
/// The slow check judges the rate over this window, so a link still ramping up is not penalised.
const SLOW_WINDOW: Duration = Duration::from_secs(5);
pub const SSH_MAX_CONNS: usize = 8;
pub const BIN_DIR: &str = "/lobo/bin";
pub const RELEASE_JSON: &str = "/lobo/release.json";

pub fn free_mib(text: &str) -> Option<i64> {
    static RE: LazyLock<regex_lite::Regex> = LazyLock::new(|| {
        regex_lite::Regex::new(r"CUDA0: .*\((\d+) MiB, (\d+) MiB free\)").unwrap()
    });
    RE.captures(text)?.get(2)?.as_str().parse().ok()
}
pub struct GpuCheckCfg {
    pub llama_bin: PathBuf,
    pub model_id: String,
    pub min_free_mib: i64,
    pub give_up_after: Duration,
    pub retry_every: Duration,
    pub try_timeout: Duration,
    pub env: Vec<(String, String)>,
    pub logs: LogSource,
}
impl GpuCheckCfg {
    pub fn pod(
        model: &catalog::Model,
        spec: process::Spec,
        env: Vec<(String, String)>,
        logs: LogSource,
    ) -> Self {
        Self {
            llama_bin: LLAMA_BIN.into(),
            model_id: model.id.clone(),
            min_free_mib: catalog::min_free_mib(model.vram_bytes()) + spec.extra_vram_mib(),
            give_up_after: Duration::from_secs(180),
            retry_every: Duration::from_secs(10),
            try_timeout: Duration::from_secs(60),
            env,
            logs,
        }
    }
}
pub struct PodGpuCheck(pub GpuCheckCfg);
#[async_trait]
impl GpuCheck for PodGpuCheck {
    async fn check(&self, cancel: CancellationToken) -> Result<()> {
        let cfg = &self.0;
        let start = Instant::now();
        for attempt in 1.. {
            let mut command = tokio::process::Command::new(&cfg.llama_bin);
            command
                .arg("--list-devices")
                .env_clear()
                .envs(cfg.env.iter().cloned())
                .env("LD_LIBRARY_PATH", CUDA_LD_PATH)
                .kill_on_drop(true);
            let output = tokio::select! {biased;_=cancel.cancelled()=>return Err(Error::Cancelled),out=tokio::time::timeout(cfg.try_timeout,command.output())=>out};
            let text = match output {
                Ok(Ok(o)) => String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned(),
                Ok(Err(e)) => e.to_string(),
                Err(_) => "CUDA check timed out".into(),
            };
            if text.contains("CUDA0:") {
                for line in text.lines() {
                    cfg.logs.write(format!("[gpu-check] {line}\n").as_bytes());
                    println!("[gpu-check] {line}");
                }
                let free = free_mib(&text).unwrap_or(0);
                if free < cfg.min_free_mib {
                    return Err(Error::msg(format!(
                        "only {free} MiB VRAM free, {} needs {} MiB",
                        cfg.model_id, cfg.min_free_mib
                    )));
                }
                tracing::info!(
                    service = "lobo-agent",
                    attempt,
                    after_s = start.elapsed().as_secs_f64(),
                    free_mib = free,
                    "gpu check ok"
                );
                return Ok(());
            }
            tracing::warn!(service="lobo-agent", attempt,out=%process::last_line(&text),"gpu check failed, retrying");
            if start.elapsed() > cfg.give_up_after {
                return Err(Error::msg(format!(
                    "llama-server sees no CUDA device after {attempt} tries / {:.0}s: {}",
                    start.elapsed().as_secs_f64(),
                    process::last_line(&text)
                )));
            }
            tokio::select! {biased;_=cancel.cancelled()=>return Err(Error::Cancelled),_=tokio::time::sleep(cfg.retry_every)=>{}}
        }
        unreachable!()
    }
}
pub struct SlowGate {
    after: Duration,
    floor: f64,
    source: String,
    sample: Option<(Duration, i64)>,
    checked: bool,
}
impl SlowGate {
    pub fn new(after: Duration, floor_mbps: f64, redacted_src: String) -> Self {
        Self {
            after,
            floor: floor_mbps,
            source: redacted_src,
            sample: None,
            checked: false,
        }
    }
    pub fn observe(&mut self, elapsed: Duration, bytes: i64) -> Option<String> {
        if self.checked {
            return None;
        }
        if elapsed <= self.after {
            if self.sample.is_none() && elapsed >= self.after.saturating_sub(SLOW_WINDOW) {
                self.sample = Some((elapsed, bytes));
            }
            return None;
        }
        self.checked = true;
        let (from, base) = self.sample.unwrap_or_default();
        let mbps = (bytes - base) as f64 / (elapsed - from).as_secs_f64().max(1e-9) / 1e6;
        (mbps < self.floor).then(|| {
            format!(
                "host: download too slow: {mbps:.1} MB/s after {:.0}s from {} (min {:.0})",
                elapsed.as_secs_f64(),
                self.source,
                self.floor
            )
        })
    }
}
pub async fn download_any<F, Fut>(
    cancel: &CancellationToken,
    urls: &[String],
    try_one: F,
    on_switch: impl Fn(&Error, &str),
) -> Result<()>
where
    F: Fn(usize, String) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    for (i, url) in urls.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        match try_one(i, url.clone()).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                if i + 1 == urls.len() {
                    return Err(e);
                }
                on_switch(&e, &urls[i + 1]);
            }
        }
    }
    Ok(())
}
pub type MakeSource = Arc<dyn Fn(&str) -> Result<Arc<dyn Source>> + Send + Sync>;
/// `ranges` is read with HTTP range requests; any other URL is a chunk-object prefix.
pub fn chunks_or_ranges(ranges: String, size: i64) -> MakeSource {
    Arc::new(move |url| {
        Ok(if url == ranges {
            Arc::new(HttpSource::http1(url)) as Arc<dyn Source>
        } else {
            Arc::new(ChunkSource::new(url, size))
        })
    })
}
pub struct ModelDownload {
    pub urls: Vec<String>,
    pub dst: PathBuf,
    pub size: i64,
    pub sha: String,
    pub chunk_sha: Vec<String>,
    pub conns: usize,
    pub min_mbps: f64,
    pub slow_check_after: Duration,
    pub make_source: MakeSource,
}
impl ModelDownload {
    pub fn conns_for(&self, url: &str) -> usize {
        if url.starts_with("ssh://") {
            self.conns.min(SSH_MAX_CONNS)
        } else {
            self.conns
        }
    }
}
#[async_trait]
impl Download for ModelDownload {
    async fn run(
        &self,
        cancel: CancellationToken,
        on_progress: &(dyn Fn(DownloadProgress) + Sync),
    ) -> Result<()> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if let Some(parent) = self.dst.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        download_any(
            &cancel,
            &self.urls,
            |i, url| {
                let cancel = &cancel;
                async move {
                    let source = (self.make_source)(&url)?;
                    let child = cancel.child_token();
                    let _guard = child.clone().drop_guard();
                    let start = Instant::now();
                    let gate = Mutex::new(SlowGate::new(self.slow_check_after, self.min_mbps, redact_url(&url)));
                    let cause = Mutex::new(None);
                    // Restarted chunks lower the net count; the gate judges bytes actually received.
                    // Single-stream downloads leave `received` at zero, so the larger count wins.
                    let received = Arc::new(AtomicI64::new(0));
                    let progress = |mut dp: DownloadProgress| {
                        if i > 0 { dp.source = redact_url(&url); }
                        let bytes = dp.bytes.max(received.load(Ordering::Relaxed));
                        on_progress(dp);
                        if let Some(error) = gate.lock().unwrap().observe(start.elapsed(), bytes) {
                            *cause.lock().unwrap() = Some(error);
                            child.cancel();
                        }
                    };
                    let result = crate::download::download_parallel_counted(
                        child.clone(), source.as_ref(), &self.dst, self.size, &self.sha,
                        &self.chunk_sha, self.conns_for(&url), received.clone(), Some(&progress),
                    ).await;
                    if cancel.is_cancelled() { return Err(Error::Cancelled); }
                    if let Some(error) = cause.into_inner().unwrap() { return Err(Error::msg(error)); }
                    result
                }
            },
            |error, next| {
                tracing::warn!(service="lobo-agent", error=%error, next=%redact_url(next), "source failed, switching");
            },
        ).await
    }
}
pub struct FileDownload {
    pub urls: Vec<String>,
    pub dst: PathBuf,
    pub size: i64,
    pub sha: String,
    pub chunk_sha: Vec<String>,
    pub make_source: MakeSource,
}

pub struct MultiFileDownload {
    pub files: Vec<FileDownload>,
    pub conns: usize,
    pub min_mbps: f64,
    pub slow_check_after: Duration,
}

impl MultiFileDownload {
    pub fn conns_for(&self, url: &str) -> usize {
        if url.starts_with("ssh://") {
            self.conns.min(SSH_MAX_CONNS)
        } else {
            self.conns
        }
    }
    pub fn conns_per_file(&self, url: &str) -> usize {
        let total = self.conns_for(url);
        let n = self.files.len().max(1);
        if total <= 1 || n == 1 {
            total
        } else {
            (total / n).max(2)
        }
    }
}

#[async_trait]
impl Download for MultiFileDownload {
    async fn run(
        &self,
        cancel: CancellationToken,
        on_progress: &(dyn Fn(DownloadProgress) + Sync),
    ) -> Result<()> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let total_bytes: i64 = self.files.iter().map(|f| f.size).sum();
        let overall_start = Instant::now();
        let last_source = Mutex::new(String::new());
        let mut deferred_verify: Vec<(&FileDownload, PathBuf)> = Vec::new();
        let mut staged: Vec<(PathBuf, &PathBuf)> = Vec::new();
        let shard_bytes: Vec<AtomicI64> = self.files.iter().map(|_| AtomicI64::new(0)).collect();
        let active_shards = AtomicUsize::new(self.files.len());
        let run_result: Result<f64> = async {
            for f in &self.files {
                if let Some(parent) = f.dst.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let part = PathBuf::from(format!("{}.part", f.dst.display()));
                staged.push((part.clone(), &f.dst));
                let verify_inline = f.urls.len() > 1 && f.chunk_sha.is_empty();
                if f.chunk_sha.is_empty() && !verify_inline {
                    deferred_verify.push((f, part));
                }
            }
            let shared_cancel = cancel.child_token();
            let _cancel_guard = shared_cancel.clone().drop_guard();
            let futs = self.files.iter().enumerate().map(|(idx, f)| {
                let part = &staged[idx].0;
                let shared_cancel = &shared_cancel;
                let cancel = &cancel;
                let shard_bytes = &shard_bytes;
                let active_shards = &active_shards;
                let last_source = &last_source;
                let verify_inline = f.urls.len() > 1 && f.chunk_sha.is_empty();
                async move {
                    struct ActiveGuard<'a>(&'a AtomicUsize);
                    impl Drop for ActiveGuard<'_> {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::Relaxed);
                        }
                    }
                    let _active = ActiveGuard(active_shards);
                    download_any(
                        shared_cancel,
                        &f.urls,
                        |i, url| async move {
                            shard_bytes[idx].store(0, Ordering::Relaxed);
                            let source = (f.make_source)(&url)?;
                            let child = shared_cancel.child_token();
                            let _guard = child.clone().drop_guard();
                            let start = Instant::now();
                            let redacted = redact_url(&url);
                            let floor = if self.min_mbps > 0.0 {
                                self.min_mbps
                                    / active_shards.load(Ordering::Relaxed).max(1) as f64
                            } else {
                                0.0
                            };
                            let gate = Mutex::new(SlowGate::new(
                                self.slow_check_after,
                                floor,
                                redacted.clone(),
                            ));
                            let cause = Mutex::new(None);
                            let received = Arc::new(AtomicI64::new(0));
                            let progress = |mut dp: DownloadProgress| {
                                if i > 0 {
                                    dp.source = redacted.clone();
                                    *last_source.lock().unwrap() = redacted.clone();
                                }
                                let bytes = dp.bytes.max(received.load(Ordering::Relaxed));
                                if !dp.verifying {
                                    shard_bytes[idx]
                                        .store(dp.bytes.clamp(0, f.size), Ordering::Relaxed);
                                }
                                let agg_bytes = shard_bytes
                                    .iter()
                                    .map(|b| b.load(Ordering::Relaxed))
                                    .sum::<i64>()
                                    .min(total_bytes);
                                let mut reported = dp;
                                reported.bytes = agg_bytes;
                                reported.total = total_bytes;
                                if !reported.verifying {
                                    reported.mbps = agg_bytes as f64
                                        / overall_start.elapsed().as_secs_f64().max(1e-9)
                                        / 1e6;
                                }
                                // Reserve the final bytes==total completion event until every shard is done.
                                if reported.bytes == total_bytes && !reported.verifying {
                                    reported.bytes = total_bytes.saturating_sub(1);
                                }
                                on_progress(reported.clone());
                                if !reported.verifying
                                    && let Some(error) =
                                        gate.lock().unwrap().observe(start.elapsed(), bytes)
                                {
                                    *cause.lock().unwrap() = Some(error);
                                    child.cancel();
                                }
                            };
                            let conns = self.conns_per_file(&url);
                            let result = if verify_inline {
                                crate::download::download_parallel_counted(
                                    child.clone(),
                                    source.as_ref(),
                                    part,
                                    f.size,
                                    &f.sha,
                                    &f.chunk_sha,
                                    conns,
                                    received.clone(),
                                    Some(&progress),
                                )
                                .await
                            } else {
                                crate::download::download_parallel_unverified(
                                    child.clone(),
                                    source.as_ref(),
                                    part,
                                    f.size,
                                    &f.sha,
                                    &f.chunk_sha,
                                    conns,
                                    received.clone(),
                                    Some(&progress),
                                )
                                .await
                            };
                            if cancel.is_cancelled() {
                                return Err(Error::Cancelled);
                            }
                            if let Some(error) = cause.into_inner().unwrap() {
                                return Err(Error::msg(error));
                            }
                            result
                        },
                        |error, next| {
                            tracing::warn!(service="lobo-agent", error=%error, next=%redact_url(next), "source failed, switching");
                        },
                    )
                    .await?;
                    shard_bytes[idx].store(f.size, Ordering::Relaxed);
                    Ok::<(), Error>(())
                }
            });
            futures_util::future::try_join_all(futs).await?;
            let download_mbps =
                total_bytes as f64 / overall_start.elapsed().as_secs_f64().max(1e-9) / 1e6;
            if !deferred_verify.is_empty() {
                let verify_total: i64 = deferred_verify.iter().map(|(f, _)| f.size).sum();
                let mut verified_base: i64 = 0;
                for (f, part) in &deferred_verify {
                    let base = verified_base;
                    let progress = |mut dp: DownloadProgress| {
                        dp.bytes = (base + dp.bytes).min(verify_total);
                        dp.total = verify_total;
                        on_progress(dp);
                    };
                    let got = crate::download::hash_file(
                        cancel.clone(),
                        part,
                        f.size,
                        Some(&progress),
                    )
                    .await?;
                    if got != f.sha {
                        return Err(Error::msg(format!(
                            "download {}: sha256 {got}, want {}",
                            f.dst.display(),
                            f.sha
                        )));
                    }
                    verified_base += f.size;
                }
            }
            for (part, dst) in &staged {
                tokio::fs::rename(part, dst).await?;
            }
            Ok(download_mbps)
        }
        .await;
        let download_mbps = match run_result {
            Ok(mbps) => mbps,
            Err(e) => {
                for (part, _) in &staged {
                    let _ = tokio::fs::remove_file(part).await;
                }
                return Err(e);
            }
        };
        on_progress(DownloadProgress {
            bytes: total_bytes,
            total: total_bytes,
            mbps: download_mbps,
            verifying: false,
            source: last_source.into_inner().unwrap(),
        });
        Ok(())
    }
}

pub fn tunnel_env(clean: &[(String, String)], token: &str) -> Vec<(String, String)> {
    let mut env = clean.to_vec();
    env.push(("TUNNEL_TOKEN".into(), token.into()));
    env
}
pub fn llama_env(clean: &[(String, String)], api_key: &str) -> Vec<(String, String)> {
    let mut env = clean.to_vec();
    env.push(("LD_LIBRARY_PATH".into(), CUDA_LD_PATH.into()));
    env.push(("LLAMA_API_KEY".into(), api_key.into()));
    env
}
pub struct PodTunnel {
    pub bin: PathBuf,
    pub url: String,
    pub token: String,
    pub env: Vec<(String, String)>,
    pub logs: LogSource,
}
#[async_trait]
impl Tunnel for PodTunnel {
    async fn start(&self, boot: CancellationToken, life: CancellationToken) -> Result<Exit> {
        tokio::select! {biased;_=boot.cancelled()=>return Err(Error::Cancelled),result=async {
            if self.url.is_empty() {
                let meta = tokio::fs::symlink_metadata(&self.bin).await?;
                if !meta.is_file() {
                    return Err(Error::msg("Docker image tunnel binary is not a regular file"));
                }
                Ok(())
            } else {
                if let Some(parent)=self.bin.parent(){tokio::fs::create_dir_all(parent).await?;}
                crate::fetch::fetch_file(&self.url,&self.bin,0o755,-1,"").await
            }
        }=>result?}
        if boot.is_cancelled() || life.is_cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(process::start_process(
            &self.bin,
            &["tunnel".into(), "--no-autoupdate".into(), "run".into()],
            &tunnel_env(&self.env, &self.token),
            self.logs.clone(),
            Some("cloudflared"),
            life,
        )?
        .exited)
    }
}
pub struct PodLlama {
    pub bin: PathBuf,
    pub args: LlamaArgs,
    pub api_key: String,
    pub env: Vec<(String, String)>,
    pub logs: LogSource,
    pub life: CancellationToken,
    pub health_base: String,
    pub poll: Duration,
}
#[async_trait]
impl Llama for PodLlama {
    async fn start(&self) -> Result<Exit> {
        if self.life.is_cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(process::start_process(
            &self.bin,
            &self.args.to_args(),
            &llama_env(&self.env, &self.api_key),
            self.logs.clone(),
            Some("llama"),
            self.life.clone(),
        )?
        .exited)
    }
    async fn wait_healthy(&self, cancel: CancellationToken) -> Result<()> {
        crate::health::wait_healthy(&self.health_base, self.poll, cancel).await
    }
}
pub fn boot_timings(get: &dyn Fn(&str) -> Option<String>) -> Timings {
    let ts = |key| {
        get(key)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
    };
    let (t0, apt, zip) = (ts("LOBO_T_BOOT0"), ts("LOBO_T_APT"), ts("LOBO_T_ZIP"));
    let mut t = Timings::default();
    if t0 > 0.0 {
        t.container_started_at =
            GoTime::from_utc(chrono::DateTime::from_timestamp_nanos((t0 * 1e9) as i64));
        if apt > t0 {
            t.bootstrap_apt_s = apt - t0;
        }
        if zip > apt && apt > 0.0 {
            t.bootstrap_zip_s = zip - apt;
        }
    }
    t
}

// The subscriber writes one formatted event at a time to both destinations.
#[derive(Clone)]
struct LogWriter(LogSource);
impl std::io::Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        std::io::stdout().lock().write_all(bytes)?;
        self.0.write(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}
pub fn init_logging(logs: LogSource) {
    let writer = LogWriter(logs);
    let _ = tracing_subscriber::fmt()
        .json()
        .flatten_event(true)
        .with_target(false)
        .with_current_span(false)
        .with_span_list(false)
        .with_writer(move || writer.clone())
        .try_init();
}
pub async fn run(get: &(dyn Fn(&str) -> Option<String> + Sync), logs: LogSource) -> Result<()> {
    use crate::{
        config::AgentConfig,
        metrics::Collector,
        selfkill::{RetryKiller, self_api},
    };
    let cfg = AgentConfig::from_vars(get)?;
    let model = catalog::get(&cfg.model)
        .map_err(|e| Error::msg(e.to_string()))?
        .clone();
    let version = tokio::fs::read(RELEASE_JSON)
        .await
        .unwrap_or_else(|_| br#"{"version":"unknown"}"#.to_vec());
    let effective_ram = process::effective_ram_bytes();
    let engram_ram_resident =
        model.engram_offload && process::engram_ram_resident_for(effective_ram);
    tracing::info!(
        service = "lobo-agent",
        model = %model.file,
        ctx = cfg.ctx,
        spec = cfg.spec.as_str(),
        reasoning = cfg.reasoning.as_str(),
        effective_ram_gib = effective_ram.map(|b| b as f64 / (1024.0 * 1024.0 * 1024.0)),
        engram_ram_resident,
        expires_at = %cfg.expires_at,
        "start"
    );
    let clean = process::clean_env();
    let life = CancellationToken::new();
    let _guard = life.clone().drop_guard();
    // The CDN serves chunk objects when chunk hashes are pinned; Hugging Face serves byte ranges.
    let api = self_api(
        &cfg.provider,
        &cfg.runpod_pod_id,
        &cfg.runpod_api_key,
        &cfg.vast_id,
        &cfg.vast_api_key,
    )
    .ok_or_else(|| Error::msg("invalid provider instance credentials"))?;
    let model_path = PathBuf::from(MODEL_DIR).join(&model.file);
    let files: Vec<FileDownload> = model
        .files()
        .into_iter()
        .map(|f| {
            let hf = f.hf_url(&model.repo);
            let urls = if f.chunk_sha.is_empty() {
                vec![hf.clone()]
            } else {
                vec![f.url(&cfg.model_base_url), hf.clone()]
            };
            FileDownload {
                urls,
                dst: PathBuf::from(MODEL_DIR).join(&f.file),
                size: f.size,
                sha: f.sha256,
                chunk_sha: f.chunk_sha,
                make_source: chunks_or_ranges(hf, f.size),
            }
        })
        .collect();
    let download = Arc::new(MultiFileDownload {
        files,
        conns: cfg.dl_conns,
        min_mbps: cfg.min_mbps as f64,
        slow_check_after: SLOW_CHECK_AFTER,
    });
    let initial_source = if model.chunk_sha.is_empty() {
        redact_url(&model.hf_url())
    } else {
        redact_url(&cfg.model_base_url)
    };
    let d = Deps {
        tunnel: if cfg.connection == "ssh" {
            Arc::new(PrivateConnection)
        } else {
            Arc::new(PodTunnel {
                bin: PathBuf::from(BIN_DIR).join("cloudflared"),
                url: String::new(),
                token: cfg.cf_tunnel_token,
                env: clean.clone(),
                logs: logs.clone(),
            })
        },
        gpu_check: Arc::new(PodGpuCheck(GpuCheckCfg::pod(
            &model,
            cfg.spec,
            clean.clone(),
            logs.clone(),
        ))),
        download,
        llama: Arc::new(PodLlama {
            bin: LLAMA_BIN.into(),
            args: LlamaArgs {
                model_path: model_path.to_string_lossy().into_owned(),
                alias: model.alias,
                host: "127.0.0.1".into(),
                port: 8080,
                ctx: cfg.ctx,
                spec: cfg.spec,
                engram_offload: model.engram_offload,
                engram_ram_resident,
                reasoning: cfg.reasoning,
            },
            api_key: cfg.lobo_api_key.clone(),
            env: clean,
            logs: logs.clone(),
            life: life.clone(),
            health_base: format!("http://{}", crate::LLAMA_ADDR),
            poll: Duration::from_secs(2),
        }),
        metrics: Arc::new(Collector {
            llama_url: format!("http://{}", crate::LLAMA_ADDR),
            api_key: cfg.lobo_api_key.clone(),
            http: crate::http::client().clone(),
            nvidia_smi: PathBuf::new(),
            proc_dir: PathBuf::new(),
        }),
        killer: Arc::new(RetryKiller { api }),
    };
    let mut timings = boot_timings(get);
    timings.download_conns = cfg.dl_conns as i64;
    timings.download_source = initial_source;
    let idle = Duration::from_secs(
        (cfg.idle_min as u64)
            .checked_mul(60)
            .ok_or_else(|| Error::msg("config: LOBO_IDLE_MIN: too large"))?,
    );
    let runner = Runner::new(
        d,
        RunnerConfig {
            boot_id: cfg.boot_id,
            timings,
            model: cfg.model,
            ctx: cfg.ctx,
            idle,
            expires_at: cfg.expires_at,
            boot_timeout: cfg.boot_timeout,
            tick: Duration::from_secs(30),
            fail_grace: Duration::from_secs(120),
        },
    );
    let server = async {
        let listener = tokio::net::TcpListener::bind(crate::AGENT_ADDR).await?;
        axum::serve(
            listener,
            crate::api::router(runner.clone(), cfg.lobo_api_key, logs, version.into()),
        )
        .await
    };
    tokio::pin!(server);
    let run = runner.clone().run(life);
    tokio::pin!(run);
    tokio::select! {
        result=&mut run=>result,
        result=&mut server=>{if let Err(e)=result{tracing::error!(service="lobo-agent", error=%e,"api server");}run.await}
    }
}
/// Status served after a startup error that happened before the agent API was up,
/// so the laptop can show the reason before the instance deletes itself. Serving
/// stops a few seconds after the first read, or after `grace` with no reader.
pub struct FailReport {
    pub addr: String,
    pub boot_id: String,
    pub grace: Duration,
}
const FAIL_REPORT_DRAIN: Duration = Duration::from_secs(5);
impl FailReport {
    async fn serve(self, error: &str) {
        let status = lobo_proto::Status {
            boot_id: self.boot_id,
            stage: lobo_proto::Stage::Failed,
            stage_detail: error.to_owned(),
            kill_reason: "failed".into(),
            ..Default::default()
        };
        let Ok(mut body) = serde_json::to_vec(&status) else {
            return;
        };
        body.push(b'\n');
        let body = bytes::Bytes::from(body);
        let Ok(listener) = tokio::net::TcpListener::bind(&self.addr).await else {
            return;
        };
        let read = Arc::new(tokio::sync::Notify::new());
        let notify = read.clone();
        let router = axum::Router::new().route(
            "/api/status",
            axum::routing::get(move || {
                notify.notify_one();
                let body = body.clone();
                async move {
                    (
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        body,
                    )
                }
            }),
        );
        let drained = async move {
            read.notified().await;
            tokio::time::sleep(FAIL_REPORT_DRAIN).await;
        };
        let serve = axum::serve(listener, router).with_graceful_shutdown(drained);
        let _ = tokio::time::timeout(self.grace, serve).await;
    }
}
pub async fn main_flow<F>(
    run: F,
    api: Option<Arc<dyn crate::selfkill::PodApi>>,
    report: Option<FailReport>,
    kill_budget: Duration,
) -> std::process::ExitCode
where
    F: Future<Output = Result<()>> + Send + 'static,
{
    let error = match tokio::spawn(run).await {
        Ok(Ok(())) => return std::process::ExitCode::SUCCESS,
        Ok(Err(e)) => e.to_string(),
        Err(e) if e.is_panic() => {
            let payload = e.into_panic();
            let msg = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("unknown panic");
            format!("panic: {msg}")
        }
        Err(e) => e.to_string(),
    };
    eprintln!("lobo-agent fatal: {error}");
    if let Some(report) = report {
        report.serve(&error).await;
    }
    if let Some(api) = api {
        let killer = crate::selfkill::RetryKiller { api };
        let _ = tokio::time::timeout(kill_budget, killer.kill_self(CancellationToken::new())).await;
    } else {
        eprintln!(
            "lobo-agent: no instance id/key for provider {:?}, cannot self-terminate",
            std::env::var("LOBO_PROVIDER").unwrap_or_default()
        );
    }
    std::process::ExitCode::FAILURE
}
pub fn bench_line(
    source: &str,
    conns: usize,
    bytes: i64,
    mbps: f64,
    error: Option<&str>,
) -> String {
    let mut value = serde_json::json!({"source":source.chars().take(40).collect::<String>(),"conns":conns,"bytes":bytes,"mbps":mbps});
    if let Some(error) = error {
        value["err"] = error.into();
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LogRing,
        process::Spec,
        source::{BoxRead, HttpSource},
        testutil::*,
    };
    use sha2::{Digest, Sha256};
    use std::{
        os::unix::fs::PermissionsExt,
        sync::atomic::{AtomicUsize, Ordering},
    };
    fn script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
    fn gpu_cfg(bin: PathBuf) -> GpuCheckCfg {
        let mut c = GpuCheckCfg::pod(
            catalog::get("qwen4-q4").unwrap(),
            Spec::Off,
            vec![("PATH".into(), "/bin:/usr/bin".into())],
            Arc::new(LogRing::new(100)),
        );
        c.llama_bin = bin;
        c.retry_every = Duration::from_millis(10);
        c.give_up_after = Duration::from_secs(3);
        c.try_timeout = Duration::from_secs(2);
        c
    }
    async fn fatal(panic: bool) {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{body_string_contains, header, method},
        };
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(header("Authorization", "Bearer podkey"))
            .and(header("User-Agent", crate::http::USER_AGENT.as_str()))
            .and(body_string_contains("podTerminate"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"data":{"podTerminate":null}})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_string_contains("desiredStatus"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data":{"pod":null}})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let mut api = crate::selfkill::RunPodSelf::new("pod", "podkey");
        api.url = server.uri();
        let code = main_flow(
            async move {
                if panic {
                    panic!("test startup panic");
                }
                Err(Error::msg("test startup error"))
            },
            Some(Arc::new(api)),
            None,
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(code, std::process::ExitCode::FAILURE);
    }
    #[tokio::test]
    async fn early_fatal_serves_failed_status_before_exit() {
        let addr = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().to_string()
        };
        let flow = tokio::spawn(main_flow(
            async { Err(Error::msg("config: LOBO_MODEL: required")) },
            None,
            Some(FailReport {
                addr: addr.clone(),
                boot_id: "b1".into(),
                grace: Duration::from_secs(5),
            }),
            Duration::from_secs(1),
        ));
        let url = format!("http://{addr}/api/status");
        let mut status = None;
        for _ in 0..50 {
            if let Ok(r) = reqwest::get(&url).await {
                status = Some(r.json::<lobo_proto::Status>().await.unwrap());
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let status = status.expect("failure status served");
        assert_eq!(status.stage, lobo_proto::Stage::Failed);
        assert_eq!(status.boot_id, "b1");
        assert_eq!(status.stage_detail, "config: LOBO_MODEL: required");
        assert_eq!(flow.await.unwrap(), std::process::ExitCode::FAILURE);
    }
    #[tokio::test]
    async fn fatal_error_self_terminates() {
        fatal(false).await;
    }
    #[tokio::test]
    async fn panic_in_run_self_terminates() {
        fatal(true).await;
    }
    #[test]
    fn bench_line_shape() {
        let value: serde_json::Value =
            serde_json::from_str(&bench_line(&"x".repeat(60), 4, 100, 12.3, None)).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 4);
        assert_eq!(value["source"].as_str().unwrap().len(), 40);
        assert_eq!(value["conns"], 4);
        assert_eq!(value["bytes"], 100);
        assert_eq!(value["mbps"], 12.3);
        let value: serde_json::Value =
            serde_json::from_str(&bench_line("src", 1, 0, 0.0, Some("failed"))).unwrap();
        assert_eq!(value["err"], "failed");
    }
    #[test]
    fn free_mib_reads_cuda0_free() {
        assert_eq!(
            free_mib("CUDA0: NVIDIA GeForce RTX 5090 (32109 MiB, 31000 MiB free)"),
            Some(31000)
        );
        assert_eq!(free_mib("CUDA1: GPU (32000 MiB, 31000 MiB free)"), None);
        assert_eq!(free_mib("CUDA0: unknown"), None);
    }
    #[test]
    fn gpu_check_defaults_are_3min_10s_1min() {
        let c = GpuCheckCfg::pod(
            catalog::get("qwen4-q4").unwrap(),
            Spec::Off,
            vec![],
            Arc::new(LogRing::new(1)),
        );
        assert_eq!(
            (c.give_up_after, c.retry_every, c.try_timeout),
            (
                Duration::from_secs(180),
                Duration::from_secs(10),
                Duration::from_secs(60)
            )
        );
        assert_eq!(c.min_free_mib, 26133);
    }
    #[test]
    fn gpu_check_reserves_vram_for_mtp() {
        let need = |spec| {
            GpuCheckCfg::pod(
                catalog::get("qwen4-q4").unwrap(),
                spec,
                vec![],
                Arc::new(LogRing::new(1)),
            )
            .min_free_mib
        };
        assert_eq!(need(Spec::Off), 26133);
        assert_eq!(need(Spec::Ngram), 26133);
        assert_eq!(need(Spec::Mtp), 27669);
        assert_eq!(need(Spec::MtpNgram), 27669);
    }
    #[tokio::test]
    async fn gpu_check_retries_until_cuda0() {
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("n");
        let bin = script(
            dir.path(),
            "gpu",
            &format!(
                "n=0; [ ! -f '{0}' ] || n=$(cat '{0}'); n=$((n+1)); echo $n > '{0}'; [ $n -ge 3 ] && echo 'CUDA0: GPU (32109 MiB, 31000 MiB free)'",
                count.display()
            ),
        );
        PodGpuCheck(gpu_cfg(bin))
            .check(CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(count).unwrap().trim(), "3");
    }
    #[tokio::test]
    async fn gpu_check_gives_up_after_window() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "gpu", "echo 'error no device'");
        let mut cfg = gpu_cfg(bin);
        cfg.give_up_after = Duration::from_millis(50);
        let e = PodGpuCheck(cfg)
            .check(CancellationToken::new())
            .await
            .unwrap_err();
        assert!(e.to_string().contains("sees no CUDA device"));
    }
    #[tokio::test]
    async fn gpu_check_hung_try_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("once");
        let bin = script(
            dir.path(),
            "gpu",
            &format!(
                "if [ ! -f '{0}' ]; then touch '{0}'; exec sleep 30; fi\necho 'CUDA0: GPU (32109 MiB, 31000 MiB free)'",
                marker.display()
            ),
        );
        let mut c = gpu_cfg(bin);
        c.give_up_after = Duration::from_secs(2);
        c.try_timeout = Duration::from_millis(100);
        within(
            Duration::from_secs(5),
            PodGpuCheck(c).check(CancellationToken::new()),
        )
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn gpu_check_short_vram_is_bad_host() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(
            dir.path(),
            "gpu",
            "echo 'CUDA0: GPU (32109 MiB, 20000 MiB free)'",
        );
        let e = PodGpuCheck(gpu_cfg(bin))
            .check(CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            "only 20000 MiB VRAM free, qwen4-q4 needs 26133 MiB"
        );
    }
    #[tokio::test]
    async fn multi_file_download_fetches_and_verifies_all_shards() {
        let chunk = 64 << 10;
        let b1 = data(2 * chunk + 19);
        let b2 = data(chunk + 7);
        let s1 = RangeServer::new(b1.clone(), Fault::Normal).await;
        let s2 = RangeServer::new(b2.clone(), Fault::Normal).await;
        let dir = tempfile::tempdir().unwrap();
        let d1 = dir.path().join("sub/m-00001-of-00002.gguf");
        let d2 = dir.path().join("sub/m-00002-of-00002.gguf");
        let dl = MultiFileDownload {
            files: vec![
                FileDownload {
                    urls: vec![s1.url.clone()],
                    dst: d1.clone(),
                    size: b1.len() as i64,
                    sha: hex::encode(Sha256::digest(&*b1)),
                    chunk_sha: vec![],
                    make_source: chunks_or_ranges(s1.url.clone(), b1.len() as i64),
                },
                FileDownload {
                    urls: vec![s2.url.clone()],
                    dst: d2.clone(),
                    size: b2.len() as i64,
                    sha: hex::encode(Sha256::digest(&*b2)),
                    chunk_sha: vec![],
                    make_source: chunks_or_ranges(s2.url.clone(), b2.len() as i64),
                },
            ],
            conns: 2,
            min_mbps: 0.0,
            slow_check_after: Duration::from_secs(60),
        };
        let events = Mutex::new(Vec::new());
        let tuning = crate::download::Tuning {
            chunk: chunk as i64,
            ..Default::default()
        };
        within(
            Duration::from_secs(10),
            crate::download::with_tuning(
                tuning,
                dl.run(CancellationToken::new(), &|p| {
                    events.lock().unwrap().push(p);
                }),
            ),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&d1).unwrap(), *b1);
        assert_eq!(std::fs::read(&d2).unwrap(), *b2);
        let events = events.into_inner().unwrap();
        let total = (b1.len() + b2.len()) as i64;
        assert!(events.iter().any(|e| e.verifying && e.total == total));
        let last = events.last().unwrap();
        assert_eq!(
            (last.bytes, last.total, last.verifying),
            (total, total, false)
        );
    }
    #[tokio::test]
    async fn multi_file_download_runs_shards_concurrently_with_chunk_sha() {
        let chunk = 64 << 10;
        let b1 = data(2 * chunk + 19);
        let b2 = data(chunk + 7);
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        struct BarrierSource {
            bytes: Arc<Vec<u8>>,
            barrier: Arc<tokio::sync::Barrier>,
            entered: std::sync::atomic::AtomicBool,
        }
        impl std::fmt::Display for BarrierSource {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("https://barrier")
            }
        }
        #[async_trait]
        impl Source for BarrierSource {
            async fn open(&self, offset: i64, len: i64) -> Result<(BoxRead, i64)> {
                if !self.entered.swap(true, Ordering::SeqCst) {
                    self.barrier.wait().await;
                }
                let start = offset as usize;
                let end = if len < 0 {
                    self.bytes.len()
                } else {
                    (start + len as usize).min(self.bytes.len())
                };
                let slice = self.bytes[start..end].to_vec();
                Ok((
                    Box::new(std::io::Cursor::new(slice)),
                    self.bytes.len() as i64,
                ))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let d1 = dir.path().join("sub/m-00001-of-00002.gguf");
        let d2 = dir.path().join("sub/m-00002-of-00002.gguf");
        let mk = |bytes: Arc<Vec<u8>>, b: Arc<tokio::sync::Barrier>| -> MakeSource {
            let src = Arc::new(BarrierSource {
                bytes,
                barrier: b,
                entered: std::sync::atomic::AtomicBool::new(false),
            });
            Arc::new(move |_| Ok(src.clone() as Arc<dyn Source>))
        };
        let dl = MultiFileDownload {
            files: vec![
                FileDownload {
                    urls: vec!["https://barrier/1".into()],
                    dst: d1.clone(),
                    size: b1.len() as i64,
                    sha: hex::encode(Sha256::digest(&*b1)),
                    chunk_sha: chunk_table(&b1, chunk as i64),
                    make_source: mk(b1.clone(), barrier.clone()),
                },
                FileDownload {
                    urls: vec!["https://barrier/2".into()],
                    dst: d2.clone(),
                    size: b2.len() as i64,
                    sha: hex::encode(Sha256::digest(&*b2)),
                    chunk_sha: chunk_table(&b2, chunk as i64),
                    make_source: mk(b2.clone(), barrier.clone()),
                },
            ],
            conns: 32,
            min_mbps: 0.0,
            slow_check_after: Duration::from_secs(60),
        };
        assert_eq!(dl.conns_per_file("https://barrier/1"), 16);
        assert_eq!(dl.conns_per_file("ssh://host"), 4);
        let events = Mutex::new(Vec::new());
        let tuning = crate::download::Tuning {
            chunk: chunk as i64,
            ..Default::default()
        };
        // A sequential loop would deadlock at the 2-party barrier and time out.
        within(
            Duration::from_secs(10),
            crate::download::with_tuning(
                tuning,
                dl.run(CancellationToken::new(), &|p| {
                    events.lock().unwrap().push(p);
                }),
            ),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&d1).unwrap(), *b1);
        assert_eq!(std::fs::read(&d2).unwrap(), *b2);
        let events = events.into_inner().unwrap();
        let total = (b1.len() + b2.len()) as i64;
        // Inline chunk_sha verification skips the post-download deferred hash pass.
        assert!(events.iter().all(|e| !e.verifying));
        let last = events.last().unwrap();
        assert_eq!(
            (last.bytes, last.total, last.verifying),
            (total, total, false)
        );
    }
    #[tokio::test]
    async fn multi_file_download_cleans_part_files_on_error_and_cancel() {
        let chunk = 64 << 10;
        let b1 = data(2 * chunk);
        let s1 = RangeServer::new(b1.clone(), Fault::Normal).await;
        let dir = tempfile::tempdir().unwrap();
        let d1 = dir.path().join("m-1.gguf");
        let d2 = dir.path().join("m-2.gguf");
        let missing = s1.url.replace("/file", "/missing");
        let dl = MultiFileDownload {
            files: vec![
                FileDownload {
                    urls: vec![s1.url.clone()],
                    dst: d1.clone(),
                    size: b1.len() as i64,
                    sha: hex::encode(Sha256::digest(&*b1)),
                    chunk_sha: chunk_table(&b1, chunk as i64),
                    make_source: chunks_or_ranges(s1.url.clone(), b1.len() as i64),
                },
                FileDownload {
                    urls: vec![missing.clone()],
                    dst: d2.clone(),
                    size: chunk as i64,
                    sha: "0".repeat(64),
                    chunk_sha: vec!["0".repeat(64)],
                    make_source: chunks_or_ranges(missing, chunk as i64),
                },
            ],
            conns: 4,
            min_mbps: 0.0,
            slow_check_after: Duration::from_secs(60),
        };
        let tuning = crate::download::Tuning {
            chunk: chunk as i64,
            ..Default::default()
        };
        let err = within(
            Duration::from_secs(10),
            crate::download::with_tuning(tuning, dl.run(CancellationToken::new(), &|_| {})),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("404"), "{err}");
        assert!(!d1.exists() && !d2.exists());
        assert!(!PathBuf::from(format!("{}.part", d1.display())).exists());
        assert!(!PathBuf::from(format!("{}.part", d2.display())).exists());

        // Cancellation cleans up every shard's .part file too.
        let cancel = CancellationToken::new();
        let c = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            c.cancel();
        });
        let dl_cancel = MultiFileDownload {
            files: vec![
                FileDownload {
                    urls: vec!["https://slow/1".into()],
                    dst: d1.clone(),
                    size: 100_000,
                    sha: String::new(),
                    chunk_sha: vec![],
                    make_source: Arc::new(|_| Ok(Arc::new(Trickle))),
                },
                FileDownload {
                    urls: vec!["https://slow/2".into()],
                    dst: d2.clone(),
                    size: 100_000,
                    sha: String::new(),
                    chunk_sha: vec![],
                    make_source: Arc::new(|_| Ok(Arc::new(Trickle))),
                },
            ],
            conns: 4,
            min_mbps: 0.0,
            slow_check_after: Duration::from_secs(60),
        };
        let err = within(Duration::from_secs(5), dl_cancel.run(cancel, &|_| {}))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Cancelled));
        assert!(!PathBuf::from(format!("{}.part", d1.display())).exists());
        assert!(!PathBuf::from(format!("{}.part", d2.display())).exists());
    }
    #[tokio::test]
    async fn unreachable_cdn_switches_immediately_to_hugging_face() {
        let chunk = 64 << 10;
        let bytes = data(2 * chunk + 13);
        let hf = RangeServer::new(bytes.clone(), Fault::Normal).await;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_addr = listener.local_addr().unwrap();
        drop(listener);
        let dead_cdn = format!("http://{dead_addr}/models/dead");
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("m.gguf");
        let dl = MultiFileDownload {
            files: vec![FileDownload {
                urls: vec![dead_cdn, hf.url.clone()],
                dst: dst.clone(),
                size: bytes.len() as i64,
                sha: hex::encode(Sha256::digest(&*bytes)),
                chunk_sha: chunk_table(&bytes, chunk as i64),
                make_source: chunks_or_ranges(hf.url.clone(), bytes.len() as i64),
            }],
            conns: 4,
            min_mbps: 0.0,
            slow_check_after: Duration::from_secs(60),
        };
        let tuning = crate::download::Tuning {
            chunk: chunk as i64,
            ..Default::default()
        };
        within(
            Duration::from_secs(3),
            crate::download::with_tuning(tuning, dl.run(CancellationToken::new(), &|_| {})),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), *bytes);
        assert!(hf.calls() > 0);
    }
    #[test]
    fn slow_gate_decides_once_after_20s() {
        let secs = Duration::from_secs;
        let mut s = SlowGate::new(SLOW_CHECK_AFTER, 100.0, "https://h".into());
        assert!(s.observe(secs(19), 10_000_000).is_none());
        // sample kept at 19 s (>= 15 s): 199.8 MB over 2 s
        assert_eq!(
            s.observe(secs(21), 10_000_000 + 199_800_000).unwrap(),
            "host: download too slow: 99.9 MB/s after 21s from https://h (min 100)"
        );
        assert!(s.observe(secs(22), 1).is_none());
        let mut s = SlowGate::new(SLOW_CHECK_AFTER, 100.0, "https://h".into());
        assert!(s.observe(secs(21), 3_150_000_000).is_none());
        assert!(s.observe(secs(22), 3_150_000_001).is_none());
    }
    #[test]
    fn slow_gate_judges_trailing_rate_not_cumulative_average() {
        let secs = Duration::from_secs;
        let mut s = SlowGate::new(SLOW_CHECK_AFTER, 100.0, "https://h".into());
        assert!(s.observe(secs(10), 100_000_000).is_none());
        assert!(s.observe(secs(15), 300_000_000).is_none());
        // cumulative 1000 MB / 21 s = 47.6 MB/s, trailing 700 MB / 6 s = 116.7 MB/s
        assert!(s.observe(secs(21), 1_000_000_000).is_none());
        let mut s = SlowGate::new(SLOW_CHECK_AFTER, 100.0, "https://h".into());
        assert!(s.observe(secs(15), 3_000_000_000).is_none());
        // cumulative 3.5 GB / 21 s is above the floor, trailing 500 MB / 6 s = 83.3 MB/s is not
        assert_eq!(
            s.observe(secs(21), 3_500_000_000).unwrap(),
            "host: download too slow: 83.3 MB/s after 21s from https://h (min 100)"
        );
    }
    #[tokio::test]
    async fn download_any_falls_back_on_any_error() {
        for error in [
            "host: download too slow",
            "HTTP 403",
            "gave up after 8 resumes",
        ] {
            let calls = AtomicUsize::new(0);
            let switches = AtomicUsize::new(0);
            download_any(
                &CancellationToken::new(),
                &["a".into(), "b".into()],
                |i, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    async move {
                        if i == 0 {
                            Err(Error::msg(error))
                        } else {
                            Ok(())
                        }
                    }
                },
                |_, _| {
                    switches.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await
            .unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(switches.load(Ordering::SeqCst), 1);
        }
        let cancel = CancellationToken::new();
        let calls = AtomicUsize::new(0);
        let e = download_any(
            &cancel,
            &["a".into(), "b".into()],
            |_, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                cancel.cancel();
                async { Err(Error::Cancelled) }
            },
            |_, _| panic!("switched after cancel"),
        )
        .await
        .unwrap_err();
        assert!(matches!(e, Error::Cancelled));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let e = download_any(
            &CancellationToken::new(),
            &["a".into(), "b".into()],
            |_, url| async move { Err(Error::msg(url)) },
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert_eq!(e.to_string(), "b");
    }
    struct Trickle;
    impl std::fmt::Display for Trickle {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("https://slow")
        }
    }
    #[async_trait]
    impl Source for Trickle {
        async fn open(&self, _: i64, _: i64) -> Result<(BoxRead, i64)> {
            let stream = futures_util::stream::unfold((), |()| async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                Some((
                    Ok::<_, std::io::Error>(bytes::Bytes::from_static(&[0; 1024])),
                    (),
                ))
            });
            Ok((
                Box::new(tokio_util::io::StreamReader::new(Box::pin(stream))),
                100_000,
            ))
        }
    }
    fn download(dst: PathBuf) -> ModelDownload {
        ModelDownload {
            urls: vec!["https://slow".into()],
            dst,
            size: 100_000,
            sha: String::new(),
            chunk_sha: vec![],
            conns: 1,
            min_mbps: 1000.0,
            slow_check_after: Duration::from_millis(100),
            make_source: Arc::new(|_| Ok(Arc::new(Trickle))),
        }
    }
    #[tokio::test]
    async fn slow_source_fails_with_host_marker() {
        let dir = tempfile::tempdir().unwrap();
        let d = download(dir.path().join("m"));
        let e = within(
            Duration::from_secs(3),
            d.run(CancellationToken::new(), &|_| {}),
        )
        .await
        .unwrap_err();
        assert!(e.to_string().contains("host: download too slow"), "{e}");
    }
    #[tokio::test]
    async fn r2_slow_switches_to_fallback_source() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = data(100_000);
        let server = RangeServer::new(bytes.clone(), Fault::Normal).await;
        let mut d = download(dir.path().join("m"));
        d.urls.push(server.url.clone());
        d.sha = hex::encode(Sha256::digest(&*bytes));
        d.conns = 2;
        d.make_source = Arc::new(|url| {
            if url == "https://slow" {
                Ok(Arc::new(Trickle))
            } else {
                Ok(Arc::new(HttpSource::new(url)))
            }
        });
        let sources = Mutex::new(Vec::new());
        within(
            Duration::from_secs(4),
            d.run(CancellationToken::new(), &|p| {
                sources.lock().unwrap().push(p.source);
            }),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&d.dst).unwrap(), *bytes);
        assert!(sources.lock().unwrap().contains(&redact_url(&server.url)));
    }
    #[tokio::test]
    async fn missing_chunks_switch_to_hugging_face_ranges() {
        let chunk = 64 << 10;
        let bytes = data(3 * chunk + 37);
        let cdn = RangeServer::chunked(
            bytes.clone(),
            chunk,
            ChunkOpts {
                missing: Some(1),
                ..Default::default()
            },
        )
        .await;
        let hf = RangeServer::new(bytes.clone(), Fault::Normal).await;
        let dir = tempfile::tempdir().unwrap();
        let mut d = download(dir.path().join("m"));
        d.urls = vec![cdn.prefix.clone(), hf.url.clone()];
        d.size = bytes.len() as i64;
        d.sha = hex::encode(Sha256::digest(&*bytes));
        d.chunk_sha = chunk_table(&bytes, chunk as i64);
        d.conns = 2;
        d.min_mbps = 0.0;
        d.make_source = chunks_or_ranges(hf.url.clone(), d.size);
        let tuning = crate::download::Tuning {
            chunk: chunk as i64,
            ..Default::default()
        };
        within(
            Duration::from_secs(10),
            crate::download::with_tuning(tuning, d.run(CancellationToken::new(), &|_| {})),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&d.dst).unwrap(), *bytes);
        assert!(hf.calls() > 0);
        assert!(hf.ranges().iter().all(|r| r.starts_with("bytes=")));
    }
    #[test]
    fn ssh_source_conns_capped_at_8() {
        let mut d = download(PathBuf::new());
        d.conns = 32;
        assert_eq!(d.conns_for("ssh://host"), 8);
        assert_eq!(d.conns_for("https://host"), 32);
    }
    #[test]
    fn boot_timings() {
        let get = |key: &str| match key {
            "LOBO_T_BOOT0" => Some("100.5".into()),
            "LOBO_T_APT" => Some("110.5".into()),
            "LOBO_T_ZIP" => Some("112".into()),
            _ => None,
        };
        let t = super::boot_timings(&get);
        assert_eq!(
            serde_json::to_value(t.container_started_at).unwrap(),
            "1970-01-01T00:01:40.5Z"
        );
        assert_eq!((t.bootstrap_apt_s, t.bootstrap_zip_s), (10.0, 1.5));
        assert!(
            super::boot_timings(&|_| None)
                .container_started_at
                .is_zero()
        );
        assert_eq!(
            super::boot_timings(&|k| if k == "LOBO_T_APT" { None } else { get(k) }).bootstrap_zip_s,
            0.0
        );
    }
    #[tokio::test]
    async fn pod_children_env_has_only_their_own_secret() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "dump", "env");
        let clean = process::CleanEnv::filter(
            [
                "LOBO_API_KEY",
                "CF_TUNNEL_TOKEN",
                "RUNPOD_API_KEY",
                "CONTAINER_API_KEY",
                "LLAMA_ARG_HOST",
                "PATH",
            ]
            .into_iter()
            .map(|k| {
                (
                    k.into(),
                    if k == "PATH" {
                        "/usr/bin:/bin".into()
                    } else {
                        "secret".into()
                    },
                )
            }),
        );
        for (env, want, other) in [
            (
                tunnel_env(&clean, "tunnel"),
                "TUNNEL_TOKEN=tunnel",
                "LLAMA_API_KEY",
            ),
            (
                llama_env(&clean, "llama"),
                "LLAMA_API_KEY=llama",
                "TUNNEL_TOKEN",
            ),
        ] {
            let logs = Arc::new(LogRing::new(100));
            let p = process::start_process(
                &bin,
                &[],
                &env,
                logs.clone(),
                None,
                CancellationToken::new(),
            )
            .unwrap();
            p.exited.await.unwrap().unwrap();
            let output = logs.tail(100).join("\n");
            assert!(output.contains(want));
            assert!(!output.contains(other));
            for bad in [
                "LOBO_API_KEY",
                "CF_TUNNEL_TOKEN",
                "RUNPOD_API_KEY",
                "CONTAINER_API_KEY",
                "LLAMA_ARG_HOST",
            ] {
                assert!(!output.contains(bad));
            }
            if want.starts_with("LLAMA") {
                assert!(output.contains(&format!("LD_LIBRARY_PATH={CUDA_LD_PATH}")));
            }
        }
    }
    #[tokio::test]
    async fn pod_tunnel_fetches_then_starts() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_string("#!/bin/sh\necho \"$@\"\n"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let logs = Arc::new(LogRing::new(10));
        let t = PodTunnel {
            bin: dir.path().join("bin/cloudflared"),
            url: server.uri(),
            token: "test".into(),
            env: vec![],
            logs: logs.clone(),
        };
        t.start(CancellationToken::new(), CancellationToken::new())
            .await
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(logs.tail(1), ["[cloudflared] tunnel --no-autoupdate run"]);
    }
    #[tokio::test]
    async fn bundled_tunnel_runs_existing_binary_and_never_fetches() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "cloudflared", "echo \"$@\"");
        let logs = Arc::new(LogRing::new(10));
        let tunnel = PodTunnel {
            bin: bin.clone(),
            url: String::new(),
            token: "fixture".into(),
            env: vec![],
            logs: logs.clone(),
        };
        tunnel
            .start(CancellationToken::new(), CancellationToken::new())
            .await
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(logs.tail(1), ["[cloudflared] tunnel --no-autoupdate run"]);
        std::fs::remove_file(&bin).unwrap();
        assert!(
            tunnel
                .start(CancellationToken::new(), CancellationToken::new())
                .await
                .is_err()
        );
        assert!(
            !bin.exists(),
            "missing bundled binary must not be downloaded"
        );
        let target = script(dir.path(), "other", "exit 0");
        std::os::unix::fs::symlink(target, &bin).unwrap();
        assert!(
            tunnel
                .start(CancellationToken::new(), CancellationToken::new())
                .await
                .is_err()
        );
    }
}
