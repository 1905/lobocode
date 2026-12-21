use super::testkit::*;
use super::*;
use crate::{
    clock::{FixedClock, StepClock},
    provider::{CreateOpts, runpod::Pod},
};
use lobo_proto::{Stage, UpEvent};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio_util::sync::CancellationToken;
fn test_deps(script: Vec<Option<Status>>) -> (Deps, Arc<FakeRunPod>) {
    let rp = Arc::new(FakeRunPod::default());
    let clock = Arc::new(StepClock::new(
        "2026-09-23T10:00:00Z".parse().unwrap(),
        Duration::from_secs(1),
    ));
    (
        deps(rp.clone(), Arc::new(FakeAgent::new(script)), clock),
        rp,
    )
}
async fn collect(d: Deps, o: UpOpts) -> (Vec<UpEvent>, Result<()>) {
    let mut op = up(d, o, CancellationToken::new());
    let mut receiver = op.take_events().unwrap();
    let mut events = vec![];
    while let Some(event) = receiver.recv().await {
        events.push(event);
    }
    (events, op.wait().await)
}
fn ready() -> Vec<Option<Status>> {
    vec![Some(Status {
        stage: Stage::Ready,
        ..Default::default()
    })]
}
#[tokio::test]
async fn bundled_verification_progress_reaches_clients() {
    let (d, _) = test_deps(vec![
        Some(Status {
            stage: Stage::Verify,
            download: lobo_proto::DownloadProgress {
                bytes: 123,
                total: 456,
                verifying: true,
                source: "https://models.example".into(),
                ..Default::default()
            },
            ..Default::default()
        }),
        ready().remove(0),
    ]);
    let (events, result) = collect(d, UpOpts::default()).await;
    result.unwrap();
    let progress = events
        .iter()
        .find(|e| e.phase == "verify")
        .unwrap()
        .download
        .as_ref()
        .unwrap();
    assert!(progress.verifying);
    assert_eq!((progress.bytes, progress.total), (123, 456));
    assert_eq!(progress.source, "https://models.example");
}
#[tokio::test]
async fn lifetime_limit_applies_while_image_is_still_pulling() {
    let (d, rp) = test_deps(vec![None]);
    let result = collect(
        d,
        UpOpts {
            max_life: Duration::from_secs(60),
            ..Default::default()
        },
    )
    .await
    .1;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("maximum lifetime reached")
    );
    let state = rp.state.lock().unwrap();
    assert_eq!(state.created.len(), 1);
    assert_eq!(state.deleted, ["pod1"]);
    assert!(state.pods.is_empty());
}
#[tokio::test]
async fn up_happy_and_events_helper() {
    let (d, rp) = test_deps(boot_script());
    let (events, result) = collect(d, UpOpts::default()).await;
    result.unwrap();
    assert_eq!(
        events.iter().map(|e| e.phase.as_str()).collect::<Vec<_>>(),
        vec!["create", "image", "tunnel", "download", "load", "ready"]
    );
    let r = events.last().unwrap().ready.as_ref().unwrap();
    assert_eq!(r.url, "https://lobo.example.com/v1");
    assert_eq!(r.git_sha, "abc1234");
    assert_eq!(r.attempts, 1);
    assert!(r.elapsed_ns > 0);
    assert_eq!(events[3].download.as_ref().unwrap().bytes, 12357400000);
    {
        let s = rp.state.lock().unwrap();
        assert_eq!(s.created.len(), 1);
        assert_eq!(s.created[0].cloud_type, "COMMUNITY");
        assert_eq!(s.created[0].opts.boot_id.len(), 16);
        assert!(s.deleted.is_empty());
    }
    assert_eq!(
        testkit::events(boot_script(), &[])
            .await
            .last()
            .unwrap()
            .phase,
        "ready"
    );
}
#[tokio::test]
async fn up_preflight_rejects_before_renting() {
    for case in [
        "running",
        "unconfigured",
        "image-release",
        "ctx",
        "idle",
        "life",
        "model",
    ] {
        let (mut d, rp) = test_deps(ready());
        let mut o = UpOpts::default();
        let want = match case {
            "running" => {
                rp.state.lock().unwrap().pods.push(Pod {
                    id: "existing".into(),
                    name: "lobo".into(),
                    ..Default::default()
                });
                "already running"
            }
            "unconfigured" => {
                o.provider = "vast".into();
                "not configured"
            }
            "image-release" => {
                o.image = "image".into();
                o.release = "release".into();
                "--release is no longer supported"
            }
            "ctx" => {
                o.ctx = 2;
                "bad options"
            }
            "idle" => {
                o.idle_min = -1;
                "bad options"
            }
            "life" => {
                o.max_life = Duration::from_secs(1);
                "bad options"
            }
            _ => {
                o.model = "q2".into();
                d.cfg.pod_image = "image".into();
                "unknown model"
            }
        };
        let (events, result) = collect(d, o).await;
        assert!(result.unwrap_err().to_string().contains(want), "{case}");
        assert!(events.last().unwrap().done);
        assert!(rp.state.lock().unwrap().created.is_empty());
    }
}
struct PanicImages;
#[async_trait]
impl crate::images::ImageResolver for PanicImages {
    async fn latest(&self, _: &str) -> Result<String> {
        panic!("must not resolve")
    }
}
#[tokio::test]
async fn up_baked_image_uses_builtin_defaults() {
    for from_config in [false, true] {
        let (mut d, rp) = test_deps(ready());
        let mut o = UpOpts::default();
        if from_config {
            d.cfg.pod_image = "baked".into();
        } else {
            o.image = "baked".into();
            d.images = Arc::new(PanicImages);
        }
        collect(d, o).await.1.unwrap();
        let s = rp.state.lock().unwrap();
        let o = &s.created[0].opts;
        assert_eq!(
            (o.model.as_str(), o.ctx, o.idle_min),
            ("qwen4-q4", 65536, 30)
        );
        assert_eq!(
            o.expires_at,
            "2026-09-23T22:00:01Z"
                .parse::<chrono::DateTime<chrono::Utc>>()
                .unwrap()
        );
        assert_eq!(
            o.image,
            if from_config {
                "public-image-qwen4-q4@sha256:fixture"
            } else {
                "baked"
            }
        );
        assert!(o.image_model);
        assert!(o.release_url.is_empty());
        assert!(o.release_sha256.is_empty());
    }
}
#[tokio::test]
async fn up_overrides() {
    let (d, rp) = test_deps(ready());
    collect(
        d,
        UpOpts {
            model: "qwen4-q4".into(),
            ctx: 4096,
            idle_min: 7,
            max_life: Duration::from_secs(3600),
            cloud: "secure".into(),
            ..Default::default()
        },
    )
    .await
    .1
    .unwrap();
    let s = rp.state.lock().unwrap();
    let o = &s.created[0].opts;
    assert_eq!(
        (o.model.as_str(), o.ctx, o.idle_min, o.cloud.as_str()),
        ("qwen4-q4", 4096, 7, "secure")
    );
}
#[tokio::test]
async fn up_agent_failed_and_expiry() {
    for (stage, reason, detail, want) in [
        (Stage::Failed, "", "download: sha256 mismatch", "sha256"),
        (Stage::Terminating, "expired", "", "watchdog: expired"),
    ] {
        let (d, _) = test_deps(vec![Some(Status {
            stage,
            kill_reason: reason.into(),
            stage_detail: detail.into(),
            ..Default::default()
        })]);
        let (events, result) = collect(d, UpOpts::default()).await;
        let error = result.unwrap_err().to_string();
        assert!(error.contains("gave up after 10 attempts"), "{error}");
        assert!(error.contains(want));
        assert!(error.contains("last log line"));
        assert_eq!(events.last().unwrap().phase, "failed");
        assert!(
            events
                .iter()
                .any(|e| e.detail.starts_with("attempt 1/10 failed: ") && e.detail.contains(want))
        );
    }
}
#[tokio::test]
async fn up_timeout_and_failed_polls_do_not_reset_stall() {
    let (d, rp) = test_deps(vec![
        Some(Status {
            stage: Stage::Download,
            ..Default::default()
        }),
        None,
    ]);
    let (events, result) = collect(
        d,
        UpOpts {
            timeout: Duration::from_secs(5),
            ..Default::default()
        },
    )
    .await;
    assert!(result.unwrap_err().to_string().contains("startup exceeded"));
    assert_eq!(events.last().unwrap().phase, "terminated");
    assert_eq!(rp.state.lock().unwrap().deleted, vec!["pod1"]);
}
#[tokio::test]
async fn up_capacity_and_network_tiers() {
    for (cloud, secure_missing, max_mbps, no_capacity, want_calls) in [
        ("", false, 5000.0, false, 2),
        ("secure", true, 5000.0, false, 7),
        // No capacity anywhere: every attempt tries all tiers, then retries.
        ("", true, 0.0, true, 50),
    ] {
        let (d, rp) = test_deps(ready());
        {
            let mut s = rp.state.lock().unwrap();
            s.max_mbps = max_mbps;
            if secure_missing {
                s.no_cap.insert("SECURE".into());
            }
            if no_capacity {
                s.no_cap.insert("COMMUNITY".into());
            }
        }
        let result = collect(
            d,
            UpOpts {
                cloud: cloud.into(),
                ..Default::default()
            },
        )
        .await
        .1;
        if no_capacity {
            assert!(result.unwrap_err().to_string().contains("no gpu capacity"));
        } else {
            result.unwrap();
        }
        let s = rp.state.lock().unwrap();
        assert_eq!(s.created.len(), want_calls);
        if cloud.is_empty() {
            assert!(s.created.iter().all(|c| c.cloud_type == "COMMUNITY"));
        }
        if cloud == "secure" {
            assert!(s.created[..5].iter().all(|c| c.cloud_type == "SECURE"));
        }
    }
}
#[tokio::test]
async fn up_replaces_bad_gpu_and_ignores_stale_status() {
    let bad = Status {
        stage: Stage::Failed,
        stage_detail: "gpu: no CUDA".into(),
        ..Default::default()
    };
    let stale = Status {
        uptime_s: 9999,
        ..bad.clone()
    };
    let (d, rp) = test_deps(vec![
        Some(bad),
        Some(stale),
        Some(Status {
            stage: Stage::Ready,
            ..Default::default()
        }),
    ]);
    let (events, result) = collect(d, UpOpts::default()).await;
    result.unwrap();
    assert_eq!(events.last().unwrap().ready.as_ref().unwrap().attempts, 2);
    let s = rp.state.lock().unwrap();
    assert_eq!(s.created.len(), 2);
    assert_eq!(s.deleted.len(), 1);
    assert_ne!(s.created[0].opts.boot_id, s.created[1].opts.boot_id);
}
struct ReadyProbe {
    inner: crate::provider::runpod::RunPodProvider,
    ready: Mutex<Vec<String>>,
}
#[async_trait]
impl Provider for ReadyProbe {
    fn name(&self) -> &'static str {
        "runpod"
    }
    fn replaceable(&self) -> bool {
        true
    }
    async fn rent(
        &self,
        o: &CreateOpts,
        c: CancellationToken,
        note: &(dyn Fn(String) + Sync),
    ) -> Result<Instance> {
        self.inner.rent(o, c, note).await
    }
    async fn list(&self) -> Result<Vec<Instance>> {
        self.inner.list().await
    }
    async fn get(&self, id: &str) -> Result<Instance> {
        self.inner.get(id).await
    }
    async fn delete(&self, id: &str) -> Result<()> {
        self.inner.delete(id).await
    }
    fn mark_ready(&self, id: &str) {
        self.ready.lock().unwrap().push(id.into());
    }
}
#[tokio::test]
async fn up_marks_only_the_pod_that_reached_ready() {
    let (mut d, rp) = test_deps(vec![
        Some(Status {
            stage: Stage::Failed,
            stage_detail: "gpu: no CUDA".into(),
            ..Default::default()
        }),
        Some(Status {
            stage: Stage::Ready,
            ..Default::default()
        }),
    ]);
    let probe = Arc::new(ReadyProbe {
        inner: crate::provider::runpod::RunPodProvider {
            api: rp.clone(),
            domain: "lobo.example.com".into(),
        },
        ready: Mutex::default(),
    });
    d.providers.insert("runpod".into(), probe.clone());
    let (_, result) = collect(d, UpOpts::default()).await;
    result.unwrap();
    assert_eq!(rp.state.lock().unwrap().created.len(), 2);
    assert_eq!(*probe.ready.lock().unwrap(), ["pod1"]);
}
fn gpu_at(stage: Stage, util_pct: i64) -> Option<Status> {
    Some(Status {
        stage,
        gpu: Some(lobo_proto::Gpu {
            util_pct,
            ..Default::default()
        }),
        ..Default::default()
    })
}
#[tokio::test]
async fn up_replaces_a_host_whose_gpu_is_busy_before_the_model_loads() {
    for (script, attempts) in [
        // Two agent samples over 35 s: someone else's work, rent another pod.
        (
            vec![
                gpu_at(Stage::Download, 100),
                gpu_at(Stage::Verify, 100),
                gpu_at(Stage::Ready, 0),
            ],
            2,
        ),
        // A brief spike and our own model load are not a busy host.
        (
            vec![
                gpu_at(Stage::Download, 100),
                gpu_at(Stage::Download, 0),
                gpu_at(Stage::Load, 100),
                gpu_at(Stage::Load, 100),
                gpu_at(Stage::Ready, 0),
            ],
            1,
        ),
    ] {
        let (mut d, rp) = test_deps(script);
        d.clock = Arc::new(StepClock::new(
            "2026-09-23T10:00:00Z".parse().unwrap(),
            GPU_BUSY_FOR,
        ));
        let (events, result) = collect(
            d,
            UpOpts {
                timeout: Duration::from_secs(20000),
                ..Default::default()
            },
        )
        .await;
        result.unwrap();
        assert_eq!(
            events.last().unwrap().ready.as_ref().unwrap().attempts,
            attempts
        );
        let busy = events.iter().any(|e| {
            e.detail.contains(
                "host: GPU busy with another workload: 100% while the model is not loaded",
            )
        });
        assert_eq!(busy, attempts == 2);
        assert_eq!(
            rp.state.lock().unwrap().deleted.len(),
            attempts as usize - 1
        );
    }
}
#[tokio::test]
async fn up_gives_up_after_ten_bad_hosts() {
    let (d, rp) = test_deps(vec![Some(Status {
        stage: Stage::Failed,
        stage_detail: "download: host: too slow".into(),
        ..Default::default()
    })]);
    assert!(
        collect(d, UpOpts::default())
            .await
            .1
            .unwrap_err()
            .to_string()
            .contains("gave up after 10 attempts; last: download: host: too slow")
    );
    let s = rp.state.lock().unwrap();
    assert_eq!(s.created.len(), 10);
    assert_eq!(s.deleted.len(), 10);
}
struct SlowProvider {
    running: Mutex<Vec<Instance>>,
    rents: AtomicUsize,
    deletes: AtomicUsize,
    delay: Duration,
    delete_fails: AtomicBool,
    panic_after_create: bool,
    notes: usize,
    cancel_on_delete: Option<CancellationToken>,
    gets: AtomicUsize,
    get_ids: Mutex<Vec<String>>,
    get_errors: AtomicUsize,
    hang_first_get: bool,
}
impl SlowProvider {
    fn new(delay: Duration) -> Self {
        Self {
            running: Mutex::new(vec![]),
            rents: AtomicUsize::new(0),
            deletes: AtomicUsize::new(0),
            delay,
            delete_fails: AtomicBool::new(false),
            panic_after_create: false,
            notes: 0,
            cancel_on_delete: None,
            gets: AtomicUsize::new(0),
            get_ids: Mutex::new(vec![]),
            get_errors: AtomicUsize::new(0),
            hang_first_get: false,
        }
    }
}
#[async_trait]
impl Provider for SlowProvider {
    fn name(&self) -> &'static str {
        "runpod"
    }
    fn replaceable(&self) -> bool {
        true
    }
    async fn rent(
        &self,
        _: &CreateOpts,
        _: CancellationToken,
        note: &(dyn Fn(String) + Sync),
    ) -> Result<Instance> {
        self.rents.fetch_add(1, Ordering::SeqCst);
        for n in 0..self.notes {
            note(format!("note {n}"));
        }
        tokio::time::sleep(self.delay).await;
        let i = Instance {
            provider: "runpod".into(),
            id: "slow".into(),
            ..Default::default()
        };
        self.running.lock().unwrap().push(i.clone());
        assert!(!self.panic_after_create, "worker exploded");
        Ok(i)
    }
    async fn list(&self) -> Result<Vec<Instance>> {
        Ok(self.running.lock().unwrap().clone())
    }
    async fn get(&self, id: &str) -> Result<Instance> {
        self.get_ids.lock().unwrap().push(id.into());
        let get = self.gets.fetch_add(1, Ordering::SeqCst);
        if self.hang_first_get && get == 0 {
            return std::future::pending().await;
        }
        if self
            .get_errors
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(Error::Api("HTTP 401: private-provider-body".into()));
        }
        self.running
            .lock()
            .unwrap()
            .iter()
            .find(|i| i.id == id)
            .cloned()
            .ok_or(Error::NotFound)
    }
    async fn delete(&self, _: &str) -> Result<()> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        if let Some(cancel) = &self.cancel_on_delete {
            cancel.cancel();
        }
        if self.delete_fails.load(Ordering::SeqCst) {
            return Err(Error::Other("delete denied".into()));
        }
        self.running.lock().unwrap().clear();
        Ok(())
    }
}
fn slow_deps(p: Arc<SlowProvider>) -> Deps {
    let (mut d, _) = test_deps(ready());
    d.providers.insert("runpod".into(), p);
    d.clock = Arc::new(FixedClock("2026-09-23T10:00:00Z".parse().unwrap()));
    d
}
async fn started(p: &SlowProvider) {
    while p.rents.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
}
#[tokio::test(start_paused = true)]
async fn up_cancel_during_121_second_rent_awaits_and_deletes_result() {
    let p = Arc::new(SlowProvider::new(Duration::from_secs(121)));
    let d = slow_deps(p.clone());
    let mut operation = up(d, UpOpts::default(), CancellationToken::new());
    let mut events = operation.take_events().unwrap();
    started(&p).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    operation.cancel();
    assert!(
        tokio::time::timeout(Duration::from_secs(119), operation.wait())
            .await
            .is_err()
    );
    assert_eq!(p.deletes.load(Ordering::SeqCst), 0);
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    assert!(matches!(operation.wait().await, Err(Error::Cancelled)));
    assert_eq!(p.deletes.load(Ordering::SeqCst), 1);
    assert_eq!(p.rents.load(Ordering::SeqCst), 1);
    assert_eq!(events.recv().await.unwrap().phase, "cancelled");
    assert!(events.recv().await.is_none());
}
#[tokio::test(start_paused = true)]
async fn up_full_and_closed_receivers_cannot_block_cleanup() {
    for closed in [false, true] {
        let mut provider = SlowProvider::new(Duration::from_secs(20));
        provider.notes = 1000;
        let p = Arc::new(provider);
        let mut op = up(
            slow_deps(p.clone()),
            UpOpts::default(),
            CancellationToken::new(),
        );
        let mut events = op.take_events();
        started(&p).await;
        if closed {
            drop(events.take());
        } else {
            op.cancel();
        }
        assert!(matches!(op.wait().await, Err(Error::Cancelled)));
        assert_eq!(p.deletes.load(Ordering::SeqCst), 1);
        if let Some(mut events) = events {
            let mut last = None;
            while let Some(e) = events.recv().await {
                last = Some(e);
            }
            assert_eq!(last.unwrap().phase, "cancelled");
        }
    }
}
#[tokio::test(start_paused = true)]
async fn up_failed_cleanup_stays_failed_and_recorded() {
    let p = Arc::new(SlowProvider::new(Duration::from_secs(20)));
    p.delete_fails.store(true, Ordering::SeqCst);
    let d = slow_deps(p.clone());
    let state = d.operations.clone();
    let mut op = up(d, UpOpts::default(), CancellationToken::new());
    let mut events = op.take_events().unwrap();
    started(&p).await;
    op.cancel();
    assert_eq!(op.wait().await.unwrap_err().kind(), "unresolved_create");
    assert_eq!(events.recv().await.unwrap().phase, "failed");
    assert!(
        state
            .acquire(&CancellationToken::new())
            .await
            .unwrap()
            .pending()
            .is_some()
    );
}
#[tokio::test(start_paused = true)]
async fn up_worker_panic_is_reported_and_created_instance_is_cleaned() {
    let mut p = SlowProvider::new(Duration::ZERO);
    p.panic_after_create = true;
    let p = Arc::new(p);
    let (events, result) = collect(slow_deps(p.clone()), UpOpts::default()).await;
    assert!(result.unwrap_err().to_string().contains("worker exploded"));
    assert_eq!(events.last().unwrap().phase, "failed");
    assert_eq!(p.deletes.load(Ordering::SeqCst), 1);
    assert!(p.running.lock().unwrap().is_empty());
}
#[tokio::test(start_paused = true)]
async fn unresolved_record_blocks_another_up_until_reconciled() {
    let p = Arc::new(SlowProvider::new(Duration::ZERO));
    let d = slow_deps(p.clone());
    {
        let mut guard = d
            .operations
            .acquire(&CancellationToken::new())
            .await
            .unwrap();
        guard
            .record(operation_state::PendingCreate {
                provider: "runpod".into(),
                boot_id: "old-boot".into(),
                before: vec![],
                instance_id: None,
            })
            .unwrap();
    }
    assert_eq!(
        collect(d.clone(), UpOpts::default())
            .await
            .1
            .unwrap_err()
            .kind(),
        "unresolved_create"
    );
    assert_eq!(p.rents.load(Ordering::SeqCst), 0);
    p.running.lock().unwrap().push(Instance {
        provider: "runpod".into(),
        id: "late".into(),
        ..Default::default()
    });
    collect(d, UpOpts::default()).await.1.unwrap();
    assert_eq!(p.deletes.load(Ordering::SeqCst), 1);
    assert_eq!(p.rents.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn up_ignores_private_sources_and_never_forwards_their_secrets() {
    let (mut d, rp) = test_deps(ready());
    d.cfg.feesh_http_url = "https://private-host/".into();
    d.cfg.model_source = "ssh://lobo@host:22/".into();
    d.cfg.model_ssh_key_file = "/missing-private-key".into();
    d.cfg.model_ssh_host_key = "pinned".into();
    d.cfg.runpod_api_key = "secret-runpod".into();
    d.cfg.vast_api_key = "secret-vast".into();
    d.cfg.r2.access_key = "secret-r2-access".into();
    d.cfg.r2.secret_key = "secret-r2-private".into();
    collect(d, UpOpts::default()).await.1.unwrap();
    let state = rp.state.lock().unwrap();
    let o = &state.created[0].opts;
    assert!(o.image_model);
    assert!(o.model_url.is_empty() && o.model_fallback.is_empty());
    assert!(o.model_ssh_key.is_empty() && o.model_host_key.is_empty());
    assert!(o.release_url.is_empty() && o.release_sha256.is_empty());
    assert_eq!(
        o.model_base_url,
        lobo_proto::release::DEFAULT_MODEL_BASE_URL
    );
    assert_eq!(o.dl_conns, 32);
    for payload in [
        crate::provider::runpod::build_create_payload(o, "COMMUNITY", 0.0).to_string(),
        crate::provider::vast::create_body(o).to_string(),
    ] {
        assert!(payload.contains("exec /lobo/start"));
        assert!(payload.contains("LOBO_MODEL_BASE_URL"));
        assert!(payload.contains("public-image-qwen4-q4@sha256:fixture"));
        for forbidden in [
            "secret-runpod",
            "secret-vast",
            "secret-r2-access",
            "secret-r2-private",
            "private-host",
            "LOBO_RELEASE_URL",
            "LOBO_MODEL_URL",
            "LOBO_MODEL_SSH_KEY",
            "apt-get",
        ] {
            assert!(!payload.contains(forbidden), "{forbidden}");
        }
    }
}
#[tokio::test]
async fn up_rejects_obsolete_explicit_source_before_renting() {
    for (opts, flag) in [
        (
            UpOpts {
                source: "r2".into(),
                ..Default::default()
            },
            "source",
        ),
        (
            UpOpts {
                ssh_key: "debug-key".into(),
                ..Default::default()
            },
            "ssh",
        ),
    ] {
        let (d, rp) = test_deps(ready());
        let error = collect(d, opts).await.1.unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("--{flag} is no longer supported"))
        );
        assert!(rp.state.lock().unwrap().created.is_empty());
    }
}
#[tokio::test]
async fn up_accepts_stream_cap_and_rejects_below_two() {
    let (d, rp) = test_deps(ready());
    let opts = UpOpts {
        conns: 16,
        ..Default::default()
    };
    collect(d, opts).await.1.unwrap();
    assert_eq!(rp.state.lock().unwrap().created[0].opts.dl_conns, 16);
    for n in [1, -3] {
        let (d, rp) = test_deps(ready());
        let opts = UpOpts {
            conns: n,
            ..Default::default()
        };
        let error = collect(d, opts).await.1.unwrap_err();
        assert!(error.to_string().contains("--conns"), "{n}: {error}");
        assert!(rp.state.lock().unwrap().created.is_empty());
    }
}
struct ChangingImages(AtomicUsize);
#[async_trait]
impl crate::images::ImageResolver for ChangingImages {
    async fn latest(&self, model: &str) -> Result<String> {
        assert_eq!(model, "qwen4-q4");
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        if n == 2 {
            Err(Error::Other("registry unavailable".into()))
        } else {
            Ok(format!("public@sha256:generation-{n}"))
        }
    }
}
#[tokio::test]
async fn each_new_start_resolves_again_and_registry_failure_never_rents() {
    let (mut d, rp) = test_deps(ready());
    let images = Arc::new(ChangingImages(AtomicUsize::new(0)));
    d.images = images.clone();
    d.cfg.pod_image = "stale:cached".into();
    for n in 0..3 {
        let result = collect(
            d.clone(),
            UpOpts {
                model: "qwen4-q4".into(),
                ..Default::default()
            },
        )
        .await
        .1;
        if n == 2 {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("registry unavailable")
            );
        } else {
            result.unwrap();
            // Simulate the user's completed Stop before their next Start.
            let mut state = rp.state.lock().unwrap();
            assert_eq!(
                state.created[n].opts.image,
                format!("public@sha256:generation-{n}")
            );
            state.pods.clear();
        }
    }
    assert_eq!(images.0.load(Ordering::SeqCst), 3);
    assert_eq!(rp.state.lock().unwrap().created.len(), 2);
}
#[tokio::test]
async fn up_min_mbps() {
    for (flag, config, want) in [
        (0, "", 100),
        (0, "200", 200),
        (50, "200", 50),
        (0, "bad", 100),
    ] {
        let (mut d, rp) = test_deps(ready());
        d.cfg.min_mbps = config.into();
        collect(
            d,
            UpOpts {
                min_mbps: flag,
                ..Default::default()
            },
        )
        .await
        .1
        .unwrap();
        assert_eq!(rp.state.lock().unwrap().created[0].opts.min_mbps, want);
    }
}
#[tokio::test]
async fn up_wrong_boot_status_is_ignored() {
    let (d, rp) = test_deps(vec![
        Some(Status {
            stage: Stage::Failed,
            boot_id: "other".into(),
            stage_detail: "gpu: broken".into(),
            ..Default::default()
        }),
        Some(Status {
            stage: Stage::Ready,
            ..Default::default()
        }),
    ]);
    let (events, result) = collect(d, UpOpts::default()).await;
    result.unwrap();
    assert_eq!(events[1].phase, "image");
    assert!(rp.state.lock().unwrap().deleted.is_empty());
}
#[tokio::test]
async fn up_replaces_container_that_never_starts() {
    let (mut d, rp) = test_deps(vec![
        None,
        None,
        None,
        Some(Status {
            stage: Stage::Ready,
            ..Default::default()
        }),
    ]);
    d.clock = Arc::new(StepClock::new(
        "2026-09-23T10:00:00Z".parse().unwrap(),
        Duration::from_secs(500),
    ));
    let (events, result) = collect(
        d,
        UpOpts {
            timeout: Duration::from_secs(20000),
            ..Default::default()
        },
    )
    .await;
    result.unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.detail.contains("container not started"))
    );
    assert!(!rp.state.lock().unwrap().deleted.is_empty());
}
struct AmbiguousProvider {
    inner: SlowProvider,
    visible_after: usize,
    lists: AtomicUsize,
    reported: AtomicBool,
}
#[async_trait]
impl Provider for AmbiguousProvider {
    fn name(&self) -> &'static str {
        "runpod"
    }
    fn replaceable(&self) -> bool {
        true
    }
    async fn rent(
        &self,
        o: &CreateOpts,
        c: CancellationToken,
        note: &(dyn Fn(String) + Sync),
    ) -> Result<Instance> {
        let _ = self.inner.rent(o, c, note).await?;
        self.reported.store(true, Ordering::SeqCst);
        Err(Error::UnresolvedCreate {
            provider: "runpod".into(),
            boot_id: o.boot_id.clone(),
            detail: "response lost".into(),
        })
    }
    async fn list(&self) -> Result<Vec<Instance>> {
        if self.reported.load(Ordering::SeqCst)
            && self.lists.fetch_add(1, Ordering::SeqCst) < self.visible_after
        {
            return Ok(vec![]);
        }
        self.inner.list().await
    }
    async fn get(&self, id: &str) -> Result<Instance> {
        self.inner.get(id).await
    }
    async fn delete(&self, id: &str) -> Result<()> {
        self.inner.delete(id).await
    }
}
#[tokio::test(start_paused = true)]
async fn uncertain_create_appears_during_reconciliation_without_second_rent() {
    let p = Arc::new(AmbiguousProvider {
        inner: SlowProvider::new(Duration::ZERO),
        visible_after: 2,
        lists: AtomicUsize::new(0),
        reported: AtomicBool::new(false),
    });
    let (mut d, _) = test_deps(ready());
    d.providers.insert("runpod".into(), p.clone());
    collect(d, UpOpts::default()).await.1.unwrap();
    assert_eq!(p.inner.rents.load(Ordering::SeqCst), 1);
    assert_eq!(p.inner.deletes.load(Ordering::SeqCst), 0);
}
#[tokio::test(start_paused = true)]
async fn cancelled_uncertain_create_is_adopted_then_deleted() {
    let p = Arc::new(AmbiguousProvider {
        inner: SlowProvider::new(Duration::from_secs(20)),
        visible_after: 2,
        lists: AtomicUsize::new(0),
        reported: AtomicBool::new(false),
    });
    let (mut d, _) = test_deps(ready());
    d.providers.insert("runpod".into(), p.clone());
    let mut op = up(d, UpOpts::default(), CancellationToken::new());
    let mut events = op.take_events().unwrap();
    started(&p.inner).await;
    op.cancel();
    assert!(matches!(op.wait().await, Err(Error::Cancelled)));
    assert_eq!(p.inner.rents.load(Ordering::SeqCst), 1);
    assert_eq!(p.inner.deletes.load(Ordering::SeqCst), 1);
    assert_eq!(events.recv().await.unwrap().phase, "cancelled");
}
#[tokio::test]
async fn ready_handoff_survives_operation_drop() {
    let p = Arc::new(SlowProvider::new(Duration::ZERO));
    let (events, result) = collect(slow_deps(p.clone()), UpOpts::default()).await;
    result.unwrap();
    assert_eq!(events.last().unwrap().phase, "ready");
    assert_eq!(p.deletes.load(Ordering::SeqCst), 0);
    assert_eq!(p.running.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn up_cancel_stops_replace_loop() {
    let cancel = CancellationToken::new();
    let mut p = SlowProvider::new(Duration::ZERO);
    p.cancel_on_delete = Some(cancel.clone());
    let p = Arc::new(p);
    let mut d = slow_deps(p.clone());
    let agent = Arc::new(FakeAgent::new(vec![Some(Status {
        stage: Stage::Failed,
        stage_detail: "gpu: broken".into(),
        ..Default::default()
    })]));
    d.new_agent = Arc::new(move |_| agent.clone());
    let mut op = up(d, UpOpts::default(), cancel);
    let mut events = op.take_events().unwrap();
    assert!(matches!(op.wait().await, Err(Error::Cancelled)));
    let mut last = None;
    while let Some(e) = events.recv().await {
        last = Some(e);
    }
    assert_eq!(last.unwrap().phase, "cancelled");
    assert_eq!(p.rents.load(Ordering::SeqCst), 1);
    assert_eq!(p.deletes.load(Ordering::SeqCst), 1);
}
struct GoneAgent {
    inner: FakeAgent,
    provider: Arc<SlowProvider>,
}
#[async_trait]
impl AgentApi for GoneAgent {
    async fn status(&self) -> Result<Status> {
        let result = self.inner.status().await;
        if result.is_err() {
            self.provider.running.lock().unwrap().clear();
        }
        result
    }
    async fn version(&self) -> Result<Manifest> {
        self.inner.version().await
    }
    async fn logs(&self, n: usize) -> Result<String> {
        self.inner.logs(n).await
    }
}
#[tokio::test]
async fn up_detects_pod_gone_while_agent_silent() {
    let p = Arc::new(SlowProvider::new(Duration::ZERO));
    let mut d = slow_deps(p.clone());
    d.clock = Arc::new(StepClock::new(
        "2026-09-23T10:00:00Z".parse().unwrap(),
        Duration::from_secs(20),
    ));
    let agent = Arc::new(GoneAgent {
        inner: FakeAgent::new(vec![
            Some(Status {
                stage: Stage::Download,
                ..Default::default()
            }),
            None,
        ]),
        provider: p,
    });
    d.new_agent = Arc::new(move |_| agent.clone());
    let (events, result) = collect(d, UpOpts::default()).await;
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("gave up after 10 attempts; last: pod slow disappeared"),
        "{error}"
    );
    assert_eq!(events.last().unwrap().phase, "failed");
}

#[tokio::test]
async fn up_detects_pod_gone_before_the_agent_ever_answers() {
    let p = Arc::new(SlowProvider::new(Duration::ZERO));
    let mut d = slow_deps(p.clone());
    let operations = d.operations.clone();
    d.clock = Arc::new(StepClock::new(
        "2026-09-23T10:00:00Z".parse().unwrap(),
        Duration::from_secs(20),
    ));
    let agent = Arc::new(GoneAgent {
        inner: FakeAgent::new(vec![None]),
        provider: p.clone(),
    });
    d.new_agent = Arc::new(move |_| agent.clone());
    let mut operation = up_app(
        d,
        UpOpts::default(),
        None,
        CancellationToken::new(),
        Arc::new(|_| Ok(())),
    );
    let mut receiver = operation.take_events().unwrap();
    let mut events = vec![];
    while let Some(event) = receiver.recv().await {
        events.push(event);
    }
    let result = operation.wait().await;
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("pod slow disappeared in phase image before it reported a reason"),
        "{error}"
    );
    assert_eq!(events.last().unwrap().phase, "failed");
    assert_eq!(p.rents.load(Ordering::SeqCst), 10);
    assert!(p.get_ids.lock().unwrap().iter().all(|id| id == "slow"));
    // Each vanished pod still gets its exact cleanup before the next rent.
    assert_eq!(p.deletes.load(Ordering::SeqCst), 10);
    assert!(
        operations
            .acquire(&CancellationToken::new())
            .await
            .unwrap()
            .pending()
            .is_none()
    );
}

#[tokio::test]
async fn provider_error_is_unknown_not_absent_and_can_recover_without_deletion() {
    let p = Arc::new(SlowProvider::new(Duration::ZERO));
    p.get_errors.store(2, Ordering::SeqCst);
    let mut d = slow_deps(p.clone());
    d.clock = Arc::new(StepClock::new(
        "2026-09-23T10:00:00Z".parse().unwrap(),
        Duration::from_secs(10),
    ));
    let mut script = vec![None; 10];
    script.extend(ready());
    let agent = Arc::new(FakeAgent::new(script));
    d.new_agent = Arc::new(move |_| agent.clone());
    let (events, result) = collect(d, UpOpts::default()).await;
    result.unwrap();
    assert!(events.iter().any(|e| {
        e.detail
            .contains("provider status unknown (authentication failed, HTTP 401)")
            && e.detail.contains("agent unreachable")
    }));
    assert!(events.iter().any(|e| {
        e.detail.contains("provider requests unknown") && e.detail.contains("ready unconfirmed")
    }));
    assert!(
        events
            .iter()
            .all(|e| !e.detail.contains("private-provider-body"))
    );
    assert_eq!(events.last().unwrap().phase, "ready");
    assert_eq!(p.rents.load(Ordering::SeqCst), 1);
    assert!(p.get_ids.lock().unwrap().iter().all(|id| id == "slow"));
    assert_eq!(p.deletes.load(Ordering::SeqCst), 0);
    assert_eq!(p.running.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn pre_agent_heartbeat_does_not_claim_requested_running_is_ready() {
    let mut script = vec![None; 12];
    script.extend(ready());
    let (mut d, rp) = test_deps(script);
    d.clock = Arc::new(StepClock::new(
        "2026-09-23T10:00:00Z".parse().unwrap(),
        Duration::from_secs(10),
    ));
    let (events, result) = collect(d, UpOpts::default()).await;
    result.unwrap();
    let heartbeats: Vec<_> = events
        .iter()
        .filter(|e| e.detail.starts_with("startup check:"))
        .collect();
    assert!(heartbeats.len() >= 2);
    for event in heartbeats {
        assert_eq!(event.phase, "image");
        assert!(event.detail.contains("provider requests RUNNING"));
        assert!(event.detail.contains("agent unreachable"));
        assert!(event.detail.contains("ready unconfirmed"));
        assert!(!event.done);
    }
    assert!(rp.state.lock().unwrap().deleted.is_empty());
}

struct ElapsedClock(tokio::time::Instant);
impl crate::clock::Clock for ElapsedClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        "2026-09-23T10:00:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
            + chrono::TimeDelta::from_std(self.0.elapsed()).unwrap()
    }
}
struct HungAgent;
#[async_trait]
impl AgentApi for HungAgent {
    async fn status(&self) -> Result<Status> {
        std::future::pending().await
    }
    async fn logs(&self, _: usize) -> Result<String> {
        std::future::pending().await
    }
    async fn version(&self) -> Result<Manifest> {
        std::future::pending().await
    }
}

#[tokio::test(start_paused = true)]
async fn hung_agent_and_provider_checks_cannot_bypass_startup_timeout() {
    let mut provider = SlowProvider::new(Duration::ZERO);
    provider.hang_first_get = true;
    let p = Arc::new(provider);
    let mut d = slow_deps(p.clone());
    let started = tokio::time::Instant::now();
    d.clock = Arc::new(ElapsedClock(started));
    d.new_agent = Arc::new(|_| Arc::new(HungAgent));
    let (events, result) = tokio::time::timeout(
        Duration::from_secs(80),
        collect(
            d,
            UpOpts {
                timeout: Duration::from_secs(45),
                ..Default::default()
            },
        ),
    )
    .await
    .expect("hung probes must return to the startup deadline");
    assert!(result.unwrap_err().to_string().contains("startup exceeded"));
    assert!(events.iter().any(|e| {
        e.detail.contains("provider status unknown (timed out)")
            && e.detail.contains("agent unreachable (timed out)")
    }));
    assert_eq!(events.last().unwrap().phase, "terminated");
    assert_eq!(p.rents.load(Ordering::SeqCst), 1);
    assert!(p.get_ids.lock().unwrap().iter().all(|id| id == "slow"));
    assert_eq!(p.deletes.load(Ordering::SeqCst), 1);
    assert!(p.running.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn cancellation_interrupts_a_hung_provider_check_and_cleans_the_exact_pod() {
    let mut provider = SlowProvider::new(Duration::ZERO);
    provider.hang_first_get = true;
    let p = Arc::new(provider);
    let mut d = slow_deps(p.clone());
    d.clock = Arc::new(StepClock::new(
        "2026-09-23T10:00:00Z".parse().unwrap(),
        Duration::from_secs(20),
    ));
    d.new_agent = Arc::new(|_| Arc::new(FakeAgent::new(vec![None])));
    let mut operation = up(d, UpOpts::default(), CancellationToken::new());
    let _events = operation.take_events().unwrap();
    while p.gets.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    operation.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), operation.wait())
        .await
        .expect("cancellation must not await the provider read timeout");
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(p.rents.load(Ordering::SeqCst), 1);
    assert!(p.get_ids.lock().unwrap().iter().all(|id| id == "slow"));
    assert_eq!(p.deletes.load(Ordering::SeqCst), 1);
    assert!(p.running.lock().unwrap().is_empty());
}
#[tokio::test]
async fn up_rejects_retired_models_before_renting() {
    for model in ["q6", "q8"] {
        let (d, rp) = test_deps(ready());
        let opts = UpOpts {
            model: model.into(),
            ..Default::default()
        };
        let error = collect(d, opts).await.1.unwrap_err().to_string();
        assert!(error.contains("unknown model"), "{model}: {error}");
        assert!(rp.state.lock().unwrap().created.is_empty());
    }
}

#[test]
fn ssh_helper_gone_error_is_retried_but_other_connection_errors_are_not() {
    assert!(super::up::instance_gone(&Error::Other(
        crate::connection::INSTANCE_GONE.into()
    )));
    assert!(!super::up::instance_gone(&Error::Other(
        "Host key verification failed".into()
    )));
    assert!(!super::up::instance_gone(&Error::NotFound));
}
