use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDateTime, Utc};
use lobo_proto::GoTime;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{CreateOpts, Instance, POD_NAME, Provider, on_domain};
use crate::{Error, Result, bootstrap, http};

pub const DEFAULT_BASE_URL: &str = "https://lium.io/api";
pub const GPU_TYPE: &str = "NVIDIA GeForce RTX 5090";
/// Minimum free disk space on the host in KiB (80 GiB).
pub const MIN_DISK_FREE_KIB: i64 = 80 * 1024 * 1024;
pub const MIN_RELIABILITY_PCT: f64 = 90.0;

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Location {
    #[serde(deserialize_with = "null_default")]
    pub city: String,
    #[serde(deserialize_with = "null_default")]
    pub country_code: String,
    #[serde(deserialize_with = "null_default")]
    pub country: String,
}
impl Location {
    pub fn display(&self) -> String {
        match (self.city.as_str(), self.country_code.as_str()) {
            ("", "") => self.country.clone(),
            ("", cc) => cc.to_owned(),
            (city, "") => city.to_owned(),
            (city, cc) => format!("{city}, {cc}"),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct HardDiskSpecs {
    pub free: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ExecutorSpecs {
    pub hard_disk: Option<HardDiskSpecs>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Executor {
    pub id: String,
    #[serde(deserialize_with = "null_default")]
    pub machine_name: String,
    #[serde(deserialize_with = "null_default")]
    pub gpu_class: String,
    pub price_per_gpu: Option<f64>,
    pub gpu_count: Option<i64>,
    pub available_gpu_count: Option<i64>,
    pub min_gpu_count_for_rental: Option<i64>,
    pub min_gpu_count_for_ssh_only_rental: Option<i64>,
    pub effective_download_speed_mbps: Option<f64>,
    pub disk_health_ok: Option<bool>,
    pub free_port_count: Option<i64>,
    pub frequent_rent_failures: bool,
    pub spot_offer_only: bool,
    pub node_reliability_pct: Option<f64>,
    pub reliability_score: Option<f64>,
    pub location: Option<Location>,
    pub specs: Option<ExecutorSpecs>,
}

impl Executor {
    pub fn can_rent_one_gpu(&self) -> bool {
        self.available_gpu_count.unwrap_or(0) >= 1
            && (self.gpu_count == Some(1)
                || self.min_gpu_count_for_ssh_only_rental == Some(1)
                || self.min_gpu_count_for_rental == Some(1))
    }
    pub fn reliability_pct(&self) -> Option<f64> {
        self.node_reliability_pct.or(self.reliability_score)
    }
    pub fn disk_free_kib(&self) -> Option<i64> {
        self.specs
            .as_ref()
            .and_then(|s| s.hard_disk.as_ref())
            .and_then(|d| d.free)
    }
    pub fn geo(&self) -> String {
        self.location
            .as_ref()
            .map(Location::display)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct PodExecutor {
    pub id: String,
    #[serde(deserialize_with = "null_default")]
    pub executor_ip_address: String,
    pub price_per_gpu: Option<f64>,
    pub effective_download_speed_mbps: Option<f64>,
    pub location: Option<Location>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Pod {
    pub id: String,
    #[serde(deserialize_with = "null_default")]
    pub executor_id: String,
    #[serde(deserialize_with = "null_default")]
    pub pod_name: String,
    #[serde(deserialize_with = "null_default")]
    pub status: String,
    #[serde(deserialize_with = "null_default")]
    pub ssh_connect_cmd: String,
    pub ports_mapping: Value,
    pub price: Option<f64>,
    pub created_at: Option<String>,
    pub executor: Option<PodExecutor>,
}

fn null_default<'de, D: serde::Deserializer<'de>, T: Default + Deserialize<'de>>(
    d: D,
) -> std::result::Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

pub struct Client {
    pub base_url: String,
    key: String,
    hc: reqwest::Client,
}

struct RequestFailure {
    status: u16,
    error: Error,
}
impl RequestFailure {
    fn transport(status: u16, e: reqwest::Error) -> Self {
        Self {
            status,
            error: e.into(),
        }
    }
}

impl Client {
    pub fn new(key: &str) -> Self {
        Self::with_base(key, DEFAULT_BASE_URL)
    }
    pub fn with_base(key: &str, base: &str) -> Self {
        Self {
            base_url: base.trim_end_matches('/').into(),
            key: key.into(),
            hc: http::client(Duration::from_secs(30)),
        }
    }
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        idempotency_key: Option<&str>,
    ) -> std::result::Result<Vec<u8>, RequestFailure> {
        let mut req = self
            .hc
            .request(method.clone(), format!("{}{path}", self.base_url))
            .header("X-API-Key", &self.key)
            .header("Content-Type", "application/json");
        if let Some(key) = idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        if let Some(body) = body {
            req = req.json(body);
        }
        let res = req
            .send()
            .await
            .map_err(|e| RequestFailure::transport(0, e))?;
        let status = res.status().as_u16();
        let bytes = res
            .bytes()
            .await
            .map_err(|e| RequestFailure::transport(status, e))?;
        let host_key = body
            .and_then(|b| b["environment"]["LOBO_CONNECTION_HOST_KEY"].as_str())
            .unwrap_or_default();
        let detail = String::from_utf8_lossy(&bytes).trim().to_owned();
        let detail = if host_key.is_empty() {
            detail
        } else {
            detail.replace(host_key, "[redacted host key]")
        };
        let error = match status {
            404 => Error::NotFound,
            401 | 403 => Error::Api(format!(
                "lium {method} {path}: HTTP {status} (check LIUM_API_KEY)"
            )),
            402 => Error::NoCredit,
            300.. => Error::Api(format!("lium {method} {path}: HTTP {status}: {detail}")),
            _ => return Ok(bytes.to_vec()),
        };
        Err(RequestFailure { status, error })
    }
    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T> {
        let bytes = self
            .request(method.clone(), path, body, None)
            .await
            .map_err(|e| e.error)?;
        serde_json::from_slice(&bytes).map_err(|e| Error::Api(format!("lium {method} {path}: {e}")))
    }
    pub async fn search_executors(&self, max_dph: f64, min_mbps: i64) -> Result<Vec<Executor>> {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("machine_names", GPU_TYPE)
            .finish();
        let all: Vec<Executor> = self
            .json(Method::GET, &format!("/executors?{query}"), None)
            .await?;
        Ok(filter_executors(all, max_dph, min_mbps))
    }
    pub async fn create_template(&self, body: &Value) -> Result<String> {
        let v: Value = self.json(Method::POST, "/templates", Some(body)).await?;
        v.get("id")
            .or_else(|| v.get("template_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Error::Api(format!("lium POST /templates: missing template id in {v}")))
    }
    pub async fn delete_template(&self, id: &str) -> Result<()> {
        match self
            .request(Method::DELETE, &format!("/templates/{id}"), None, None)
            .await
        {
            Ok(_) => Ok(()),
            Err(e) if e.error.is_not_found() => Ok(()),
            Err(e) => Err(e.error),
        }
    }
    pub async fn rent(
        &self,
        executor_id: &str,
        body: &Value,
        idempotency_key: &str,
    ) -> Result<Option<String>> {
        let path = format!("/executors/{executor_id}/rent");
        let bytes = match self
            .request(Method::POST, &path, Some(body), Some(idempotency_key))
            .await
        {
            Ok(bytes) => bytes,
            Err(e) if matches!(e.error, Error::NoCredit) => return Err(Error::NoCredit),
            Err(e) if matches!(e.status, 400 | 409 | 422) => {
                return Err(Error::Rejected(e.error.to_string()));
            }
            Err(e) => return Err(e.error),
        };
        let v: Value = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Api(format!("lium POST {path}: {e}")))?;
        let id = v
            .get("id")
            .or_else(|| v.get("pod_id"))
            .or_else(|| v.get("pod").and_then(|p| p.get("id")))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(id)
    }
    pub async fn list(&self) -> Result<Vec<Pod>> {
        self.json(Method::GET, "/pods", None).await
    }
    pub async fn get(&self, id: &str) -> Result<Pod> {
        self.json(Method::GET, &format!("/pods/{id}"), None).await
    }
    pub async fn delete(&self, id: &str) -> Result<()> {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("expected_name", POD_NAME)
            .finish();
        match self
            .request(Method::DELETE, &format!("/pods/{id}?{query}"), None, None)
            .await
        {
            Ok(_) => Ok(()),
            Err(e) if e.error.is_not_found() => Ok(()),
            Err(e) => Err(e.error),
        }
    }
}

pub fn filter_executors(executors: Vec<Executor>, max_dph: f64, min_mbps: i64) -> Vec<Executor> {
    let min_down = min_mbps.saturating_mul(8) as f64;
    let mut matching: Vec<Executor> = executors
        .into_iter()
        .filter(|e| {
            let gpu_ok = e.machine_name == GPU_TYPE || e.gpu_class == GPU_TYPE;
            let price_ok = e
                .price_per_gpu
                .is_some_and(|p| p.is_finite() && p > 0.0 && p <= max_dph);
            let down_ok = min_down <= 0.0
                || e.effective_download_speed_mbps
                    .is_some_and(|d| d >= min_down);
            let disk_ok = e.disk_health_ok != Some(false)
                && e.disk_free_kib()
                    .is_none_or(|free| free >= MIN_DISK_FREE_KIB);
            let ports_ok = e.free_port_count.is_none_or(|n| n >= 2);
            let rel_ok = e.reliability_pct().is_none_or(|r| r >= MIN_RELIABILITY_PCT);
            gpu_ok
                && e.can_rent_one_gpu()
                && !e.spot_offer_only
                && !e.frequent_rent_failures
                && price_ok
                && down_ok
                && disk_ok
                && ports_ok
                && rel_ok
        })
        .collect();
    matching.sort_by(|a, b| {
        let pa = a.price_per_gpu.unwrap_or(f64::INFINITY);
        let pb = b.price_per_gpu.unwrap_or(f64::INFINITY);
        pa.total_cmp(&pb).then_with(|| {
            let da = a.effective_download_speed_mbps.unwrap_or(0.0);
            let db = b.effective_download_speed_mbps.unwrap_or(0.0);
            db.total_cmp(&da)
        })
    });
    matching
}

/// Splits a GHCR image reference into `(docker_image, docker_image_digest, docker_image_tag)`.
pub fn split_image(image: &str) -> (&str, &str, Option<&str>) {
    let image = image.trim();
    if let Some((repo, digest)) = image.split_once('@') {
        (repo, digest, None)
    } else if let Some((repo, tag)) = image.rsplit_once(':') {
        (repo, "", Some(tag))
    } else {
        (image, "", None)
    }
}

pub fn template_body(o: &CreateOpts) -> Value {
    let (docker_image, docker_image_digest, docker_image_tag) = split_image(&o.image);
    let env = bootstrap::env(o, "lium");
    let ports: Vec<u16> = if o.connection == "ssh" {
        vec![22, 2222]
    } else {
        vec![22]
    };
    let suffix = &o.boot_id[..o.boot_id.len().min(8)];
    let name = if suffix.is_empty() {
        POD_NAME.to_owned()
    } else {
        format!("{POD_NAME}-{suffix}")
    };
    json!({
        "name": name,
        "docker_image": docker_image,
        "docker_image_digest": docker_image_digest,
        "docker_image_tag": docker_image_tag,
        "category": "DOCKER",
        "volumes": ["/workspace"],
        "environment": env,
        "entrypoint": "",
        "internal_ports": ports,
        "is_private": true,
        "startup_commands": "",
        "container_start_immediately": true,
        "one_time_template": true,
        "is_temporary": true,
    })
}

pub fn termination_hours(expires_at: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    let secs = (expires_at - now).num_seconds().max(1);
    ((secs + 3599) / 3600).clamp(1, 720)
}

pub fn rent_body(
    o: &CreateOpts,
    template_id: &str,
    expected_price: f64,
    now: DateTime<Utc>,
) -> Value {
    let public_key = if !o.connection_public_key.is_empty() {
        o.connection_public_key.as_str()
    } else {
        o.ssh_pub_key.as_str()
    };
    json!({
        "pod_name": POD_NAME,
        "template_id": template_id,
        "gpu_count": 1,
        "user_public_key": public_key,
        "enable_jupyter": false,
        "termination_hours": termination_hours(o.expires_at, now),
        "expected_price_per_gpu_hour": expected_price,
    })
}

/// Lium executors rented by this process that have not reached Ready.
pub type UnreadyExecutors = Arc<Mutex<HashSet<String>>>;

pub struct LiumProvider {
    pub client: Client,
    pub max_dph: f64,
    pub domain: String,
    pub adopt_wait: Duration,
    pub unready: UnreadyExecutors,
    tried: Mutex<HashSet<String>>,
    executors: Mutex<HashMap<String, String>>,
}

impl LiumProvider {
    pub fn new(client: Client, max_dph: f64, domain: &str) -> Self {
        Self {
            client,
            max_dph,
            domain: domain.into(),
            adopt_wait: Duration::from_secs(3),
            unready: UnreadyExecutors::default(),
            tried: Mutex::new(HashSet::new()),
            executors: Mutex::new(HashMap::new()),
        }
    }
    fn rented(&self, pod_id: &str, executor_id: &str) {
        if !executor_id.is_empty() {
            self.unready.lock().unwrap().insert(executor_id.into());
            self.executors
                .lock()
                .unwrap()
                .insert(pod_id.into(), executor_id.into());
        }
    }
    async fn adopt(&self, before: &HashSet<String>) -> Option<Instance> {
        for n in 0..3 {
            if n > 0 {
                tokio::time::sleep(self.adopt_wait).await;
            }
            if let Ok(instances) = self.list().await
                && let Some(i) = instances.into_iter().find(|i| !before.contains(&i.id))
            {
                return Some(i);
            }
        }
        None
    }
}

#[async_trait]
impl Provider for LiumProvider {
    fn name(&self) -> &'static str {
        "lium"
    }
    fn replaceable(&self) -> bool {
        true
    }
    async fn rent(
        &self,
        o: &CreateOpts,
        cancel: CancellationToken,
        note: &(dyn Fn(String) + Sync),
    ) -> Result<Instance> {
        let max_dph = if self.max_dph <= 0.0 {
            1.20
        } else {
            self.max_dph
        };
        let executors = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            executors = self.client.search_executors(max_dph, o.min_mbps) => executors?,
        };
        let before: HashSet<_> = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            instances = self.list() => instances?,
        }
        .into_iter()
        .map(|i| i.id)
        .collect();
        let tmpl_body = template_body(o);
        let template_id = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            id = self.client.create_template(&tmpl_body) => id?,
        };
        let mut skipped = 0;
        for exec in executors {
            if cancel.is_cancelled() {
                let _ = self.client.delete_template(&template_id).await;
                return Err(Error::Cancelled);
            }
            if self.unready.lock().unwrap().contains(&exec.id) {
                skipped += 1;
                note(format!(
                    "executor {} skipped: did not reach Ready earlier in this session",
                    short_id(&exec.id)
                ));
                continue;
            }
            if !self.tried.lock().unwrap().insert(exec.id.clone()) {
                continue;
            }
            let price = exec.price_per_gpu.unwrap_or_default();
            let down = exec.effective_download_speed_mbps.unwrap_or_default();
            let detail = format!(
                "executor {}, {:.0} Mbps down, {}",
                short_id(&exec.id),
                down,
                exec.geo()
            );
            let body = rent_body(o, &template_id, price, Utc::now());
            let idem_key = format!("lobo-{}-{}", o.boot_id, short_id(&exec.id));
            match self.client.rent(&exec.id, &body, &idem_key).await {
                Ok(Some(pod_id)) => {
                    self.rented(&pod_id, &exec.id);
                    return Ok(on_domain(
                        Instance {
                            provider: "lium".into(),
                            id: pod_id,
                            status: "PENDING".into(),
                            cost_per_hr: price,
                            started_at: GoTime::from_utc(Utc::now()),
                            host_download_mbps: down as i64,
                            detail,
                            ..Default::default()
                        },
                        &self.domain,
                    ));
                }
                Ok(None) => {
                    if let Some(mut i) = self.adopt(&before).await {
                        i.detail = detail;
                        self.rented(&i.id, &exec.id);
                        return Ok(i);
                    }
                    return Err(Error::UnresolvedCreate {
                        provider: "lium".into(),
                        boot_id: o.boot_id.clone(),
                        detail: format!(
                            "lium rent executor {}: response had no pod id (check `lobo status`)",
                            short_id(&exec.id)
                        ),
                    });
                }
                Err(Error::NoCredit) => {
                    let _ = self.client.delete_template(&template_id).await;
                    return Err(Error::NoCredit);
                }
                Err(e @ Error::Rejected(_)) => {
                    note(format!("executor {} unavailable: {e}", short_id(&exec.id)));
                }
                Err(e) => {
                    if let Some(mut i) = self.adopt(&before).await {
                        i.detail = detail;
                        self.rented(&i.id, &exec.id);
                        return Ok(i);
                    }
                    return Err(Error::UnresolvedCreate {
                        provider: "lium".into(),
                        boot_id: o.boot_id.clone(),
                        detail: format!(
                            "lium rent executor {}: {e} (not retrying another executor: it may have been rented — check `lobo status`)",
                            short_id(&exec.id)
                        ),
                    });
                }
            }
        }
        let _ = self.client.delete_template(&template_id).await;
        let skipped = if skipped > 0 {
            format!(
                "; {skipped} executors skipped: they did not reach Ready earlier in this session"
            )
        } else {
            String::new()
        };
        Err(Error::NoCapacity(format!(
            "no untried 1× RTX 5090 executor on lium (reliability ≥{MIN_RELIABILITY_PCT:.0}%, ≤${max_dph:.2}/h){skipped}"
        )))
    }
    async fn list(&self) -> Result<Vec<Instance>> {
        Ok(self
            .client
            .list()
            .await?
            .into_iter()
            .filter(|p| p.pod_name == POD_NAME)
            .map(|p| on_domain(to_instance(p), &self.domain))
            .collect())
    }
    async fn get(&self, id: &str) -> Result<Instance> {
        Ok(on_domain(
            to_instance(self.client.get(id).await?),
            &self.domain,
        ))
    }
    async fn delete(&self, id: &str) -> Result<()> {
        self.client.delete(id).await
    }
    fn mark_ready(&self, id: &str) {
        if let Some(exec_id) = self.executors.lock().unwrap().get(id) {
            self.unready.lock().unwrap().remove(exec_id);
        }
    }
}

fn short_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn parse_time(raw: Option<&str>) -> GoTime {
    let Some(s) = raw.filter(|s| !s.is_empty()) else {
        return GoTime::ZERO;
    };
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return GoTime::from_utc(dt.with_timezone(&Utc));
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
        return GoTime::from_utc(ndt.and_utc());
    }
    GoTime::ZERO
}

pub fn mapped_port(ports_mapping: &Value, internal: u16) -> u16 {
    let owned;
    let obj = match ports_mapping {
        Value::Object(m) => m,
        Value::String(s) => {
            owned = serde_json::from_str::<Value>(s).ok();
            match owned.as_ref().and_then(Value::as_object) {
                Some(m) => m,
                None => return 0,
            }
        }
        _ => return 0,
    };
    let key = internal.to_string();
    let tcp_key = format!("{internal}/tcp");
    obj.get(&key)
        .or_else(|| obj.get(&tcp_key))
        .and_then(|v| {
            v.as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .or_else(|| v.as_str().and_then(|s| s.parse::<u16>().ok()))
        })
        .unwrap_or(0)
}

fn host_from_ssh_cmd(cmd: &str) -> String {
    for token in cmd.split_whitespace() {
        if let Some((_, host)) = token.split_once('@')
            && !host.is_empty()
        {
            return host.to_owned();
        }
    }
    String::new()
}

fn to_instance(p: Pod) -> Instance {
    let exec = p.executor.as_ref();
    let ssh_host = exec
        .map(|e| e.executor_ip_address.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| host_from_ssh_cmd(&p.ssh_connect_cmd));
    let ssh_port = mapped_port(&p.ports_mapping, 2222);
    let cost_per_hr = p
        .price
        .or_else(|| exec.and_then(|e| e.price_per_gpu))
        .unwrap_or_default();
    let down = exec
        .and_then(|e| e.effective_download_speed_mbps)
        .unwrap_or_default();
    let geo = exec
        .and_then(|e| e.location.as_ref())
        .map(Location::display)
        .unwrap_or_default();
    let detail = if geo.is_empty() {
        format!("{down:.0} Mbps down")
    } else {
        format!("{down:.0} Mbps down, {geo}")
    };
    Instance {
        ssh_host,
        ssh_port,
        provider: "lium".into(),
        id: p.id,
        status: p.status,
        cost_per_hr,
        host_download_mbps: down as i64,
        detail,
        started_at: parse_time(p.created_at.as_deref()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;
