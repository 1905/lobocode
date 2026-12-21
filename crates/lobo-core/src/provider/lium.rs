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
use crate::{Error, Result, bootstrap};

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
    code: Option<String>,
    error: Error,
}
impl RequestFailure {
    fn transport(status: u16, e: reqwest::Error) -> Self {
        Self {
            status,
            code: None,
            error: e.into(),
        }
    }
}

fn error_code(bytes: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    v.get("error")
        .and_then(|e| e.get("code"))
        .or_else(|| v.get("code"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn scrub_detail(bytes: &[u8], body: Option<&Value>, api_key: &str) -> String {
    let mut detail = String::from_utf8_lossy(bytes).trim().to_owned();
    if !api_key.is_empty() {
        detail = detail.replace(api_key, "[redacted api key]");
    }
    if let Some(env) = body.and_then(|b| b.get("environment")) {
        for (field, marker) in [
            ("LOBO_CONNECTION_HOST_KEY", "[redacted host key]"),
            ("LOBO_API_KEY", "[redacted lobo key]"),
        ] {
            if let Some(secret) = env.get(field).and_then(Value::as_str)
                && !secret.is_empty()
            {
                detail = detail.replace(secret, marker);
            }
        }
    }
    if detail.chars().count() > 300 {
        let cut = detail
            .char_indices()
            .nth(300)
            .map_or(detail.len(), |(idx, _)| idx);
        detail.truncate(cut);
        detail.push_str("...");
    }
    detail
}

impl Client {
    pub fn new(key: &str) -> Self {
        Self::with_base(key, DEFAULT_BASE_URL)
    }
    pub fn with_base(key: &str, base: &str) -> Self {
        let hc = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("lium http client");
        Self {
            base_url: base.trim_end_matches('/').into(),
            key: key.into(),
            hc,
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
        let code = error_code(&bytes);
        let detail = scrub_detail(&bytes, body, &self.key);
        let error = match status {
            404 => Error::NotFound,
            402 => Error::NoCredit,
            403 if code.as_deref() == Some("insufficient_balance") => Error::NoCredit,
            401 | 403 => Error::Api(format!(
                "lium {method} {path}: HTTP {status} (check LIUM_API_KEY)"
            )),
            300.. => Error::Api(format!("lium {method} {path}: HTTP {status}: {detail}")),
            _ => return Ok(bytes.to_vec()),
        };
        Err(RequestFailure {
            status,
            code,
            error,
        })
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
            .ok_or_else(|| {
                Error::Api("lium POST /templates: missing template id in response".into())
            })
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
        if !valid_id(executor_id) {
            return Err(Error::Rejected(format!(
                "invalid executor id {:?}",
                short_id(executor_id)
            )));
        }
        let path = format!("/executors/{executor_id}/rent");
        let bytes = match self
            .request(Method::POST, &path, Some(body), Some(idempotency_key))
            .await
        {
            Ok(bytes) => bytes,
            Err(e) if matches!(e.error, Error::NoCredit) => return Err(Error::NoCredit),
            Err(e)
                if matches!(
                    (e.status, e.code.as_deref()),
                    (
                        409,
                        Some("idempotency_outcome_unknown" | "idempotency_in_progress")
                    ) | (400, Some("own_rent_in_progress"))
                ) =>
            {
                // Uncertain outcome: caller must reconcile instead of renting another executor.
                return Err(e.error);
            }
            Err(e) if e.status == 422 => {
                return Err(Error::CreateRejected(e.error.to_string()));
            }
            Err(e) if matches!(e.status, 400 | 404 | 409) => {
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
    pub async fn delete_with_name(&self, id: &str, expected_name: &str) -> Result<()> {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("expected_name", expected_name)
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
    pub async fn delete(&self, id: &str) -> Result<()> {
        self.delete_with_name(id, POD_NAME).await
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

pub fn pod_name_for_boot(boot_id: &str) -> String {
    let suffix = short_id(boot_id);
    if suffix.is_empty() {
        POD_NAME.to_owned()
    } else {
        format!("{POD_NAME}-{suffix}")
    }
}

pub fn is_lobo_pod_name(name: &str) -> bool {
    name == POD_NAME
        || name
            .strip_prefix(POD_NAME)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|suffix| !suffix.is_empty())
}

pub fn template_body(o: &CreateOpts) -> Value {
    let (docker_image, docker_image_digest, docker_image_tag) = split_image(&o.image);
    let env = bootstrap::env(o, "lium");
    let ports: Vec<u16> = if o.connection == "ssh" {
        vec![22, 2222]
    } else {
        vec![22]
    };
    let name = pod_name_for_boot(&o.boot_id);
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
        "pod_name": pod_name_for_boot(&o.boot_id),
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
    pod_names: Mutex<HashMap<String, String>>,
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
            pod_names: Mutex::new(HashMap::new()),
        }
    }
    fn rented(&self, pod_id: &str, executor_id: &str, pod_name: &str) {
        if !executor_id.is_empty() {
            self.unready.lock().unwrap().insert(executor_id.into());
            self.executors
                .lock()
                .unwrap()
                .insert(pod_id.into(), executor_id.into());
        }
        if !pod_name.is_empty() {
            self.pod_names
                .lock()
                .unwrap()
                .insert(pod_id.into(), pod_name.into());
        }
    }
    async fn cleanup_template(&self, template_id: &str, note: &(dyn Fn(String) + Sync)) {
        if let Err(e) = self.client.delete_template(template_id).await {
            note(format!(
                "lium: failed to delete unused template {}: {e}",
                short_id(template_id)
            ));
        }
    }
    async fn adopt(
        &self,
        before: &HashSet<String>,
        expected_pod_name: &str,
        executor_id: &str,
    ) -> Option<Instance> {
        for n in 0..3 {
            if n > 0 {
                tokio::time::sleep(self.adopt_wait).await;
            }
            if let Ok(pods) = self.client.list().await {
                let mut matches: Vec<Pod> = pods
                    .into_iter()
                    .filter(|p| {
                        let exec_matches = p.executor_id == executor_id
                            || p.executor.as_ref().is_some_and(|e| e.id == executor_id);
                        !before.contains(&p.id) && p.pod_name == expected_pod_name && exec_matches
                    })
                    .collect();
                if matches.len() == 1 {
                    let pod = matches.pop().unwrap();
                    return Some(on_domain(to_instance(pod), &self.domain));
                }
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
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let tmpl_body = template_body(o);
        // Do not drop an in-flight template POST on cancellation: it holds pod secrets.
        let template_id = self.client.create_template(&tmpl_body).await?;
        if cancel.is_cancelled() {
            self.cleanup_template(&template_id, note).await;
            return Err(Error::Cancelled);
        }
        let expected_pod_name = pod_name_for_boot(&o.boot_id);
        let mut skipped = 0;
        for exec in executors {
            if cancel.is_cancelled() {
                self.cleanup_template(&template_id, note).await;
                return Err(Error::Cancelled);
            }
            if !valid_id(&exec.id) {
                continue;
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
            let idem_key = format!("lobo-{}-{}", o.boot_id, exec.id);
            match self.client.rent(&exec.id, &body, &idem_key).await {
                Ok(Some(pod_id)) => {
                    self.rented(&pod_id, &exec.id, &expected_pod_name);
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
                    if let Some(mut i) = self.adopt(&before, &expected_pod_name, &exec.id).await {
                        i.detail = detail;
                        self.rented(&i.id, &exec.id, &expected_pod_name);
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
                    self.cleanup_template(&template_id, note).await;
                    return Err(Error::NoCredit);
                }
                Err(e @ Error::CreateRejected(_)) => {
                    self.cleanup_template(&template_id, note).await;
                    return Err(e);
                }
                Err(e @ Error::Rejected(_)) => {
                    note(format!("executor {} unavailable: {e}", short_id(&exec.id)));
                }
                Err(e) => {
                    if let Some(mut i) = self.adopt(&before, &expected_pod_name, &exec.id).await {
                        i.detail = detail;
                        self.rented(&i.id, &exec.id, &expected_pod_name);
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
        self.cleanup_template(&template_id, note).await;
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
        let pods = self.client.list().await?;
        let mut names = self.pod_names.lock().unwrap();
        let mut out = Vec::new();
        for p in pods {
            if is_lobo_pod_name(&p.pod_name) {
                names.insert(p.id.clone(), p.pod_name.clone());
                out.push(on_domain(to_instance(p), &self.domain));
            }
        }
        Ok(out)
    }
    async fn get(&self, id: &str) -> Result<Instance> {
        let p = self.client.get(id).await?;
        if is_lobo_pod_name(&p.pod_name) {
            self.pod_names
                .lock()
                .unwrap()
                .insert(p.id.clone(), p.pod_name.clone());
        }
        Ok(on_domain(to_instance(p), &self.domain))
    }
    async fn delete(&self, id: &str) -> Result<()> {
        let cached = self.pod_names.lock().unwrap().get(id).cloned();
        let expected = match cached {
            Some(name) => name,
            None => match self.client.get(id).await {
                Ok(pod) if is_lobo_pod_name(&pod.pod_name) => pod.pod_name,
                Ok(pod) => {
                    return Err(Error::Other(format!(
                        "lium: refusing to delete pod {id} with non-lobo name {:?}",
                        pod.pod_name
                    )));
                }
                Err(Error::NotFound) => return Ok(()),
                Err(e) => return Err(e),
            },
        };
        self.client.delete_with_name(id, &expected).await
    }
    async fn delete_owned(&self, id: &str, boot_id: &str) -> Result<()> {
        if boot_id.is_empty() {
            return Err(Error::Other("runtime identity cannot be verified".into()));
        }
        self.client
            .delete_with_name(id, &pod_name_for_boot(boot_id))
            .await
    }
    fn mark_ready(&self, id: &str) {
        if let Some(exec_id) = self.executors.lock().unwrap().get(id) {
            self.unready.lock().unwrap().remove(exec_id);
        }
    }
}

fn valid_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty() && !id.contains(['/', '?', '#', '\\']) && !id.chars().any(char::is_whitespace)
}

fn short_id(id: &str) -> &str {
    match id.char_indices().nth(8) {
        Some((idx, _)) => &id[..idx],
        None => id,
    }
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
