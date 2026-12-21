use super::*;
use crate::provider::fixture_opts;
use chrono::Timelike;
use std::sync::Mutex;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const FIXTURE: &str = include_str!("../../../fixtures/runpod/pod.json");

#[tokio::test]
async fn rejected_create_does_not_echo_connection_private_key() {
    let s = MockServer::start().await;
    Mock::given(|_: &Request| true)
        .respond_with(ResponseTemplate::new(400).set_body_string("invalid key secret-host-base64"))
        .mount(&s)
        .await;
    let mut opts = fixture_opts();
    opts.connection = "ssh".into();
    opts.connection_host_key = "secret-host-base64".into();
    let error = Client::with_base("key", &s.uri())
        .create(&opts, "COMMUNITY", 0.0)
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.contains("secret-host-base64"));
    assert!(error.contains("redacted host key"));
}

#[test]
fn pod_fixture_decodes() {
    let p: Pod = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(p.cost_per_hr, 0.69);
    assert_eq!(p.desired_status, "RUNNING");
    assert_eq!(p.last_started_at.0.unwrap().hour(), 8);
    assert_eq!(p.port_mappings["22"], 18180);
    assert_eq!(p.machine.unwrap().max_download_speed_mbps, 0);
    let p: Pod = serde_json::from_value(json!({"portMappings":null})).unwrap();
    assert!(p.port_mappings.is_empty());
}

#[test]
fn runpod_time_round_trip() {
    for src in [
        "2026-09-23 08:48:28.204 +0000 UTC",
        "2026-09-23 10:48:28.123456789 +0200 CEST",
        "2026-09-23T08:48:28Z",
    ] {
        let t: RunPodTime = serde_json::from_value(json!(src)).unwrap();
        let encoded = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<RunPodTime>(&encoded).unwrap(), t);
    }
    for v in [
        json!(""),
        Value::Null,
        json!(3),
        json!({}),
        json!("0001-01-01T00:00:00Z"),
    ] {
        let t: RunPodTime = serde_json::from_value(v).unwrap();
        assert_eq!(t, RunPodTime::default());
        assert_eq!(
            serde_json::to_value(t).unwrap(),
            json!("0001-01-01T00:00:00Z")
        );
    }
    assert!(
        serde_json::from_value::<RunPodTime>(json!("bad"))
            .unwrap_err()
            .to_string()
            .contains("runpod: time")
    );
}

#[test]
fn client_defaults_to_runpod_v2_api() {
    assert_eq!(Client::new("k").base_url, "https://api.runpod.io/v2");
}

#[test]
fn pod_v2_response_decodes_status_cost_times_and_ports() {
    let v2 = json!({
        "id": "pod-v2-1",
        "name": "lobo",
        "status": "RUNNING",
        "image": "ghcr.io/1905/lobocode:latest-qwen4-q4",
        "cost": 1.39,
        "createdAt": "2026-12-21T07:51:14.075Z",
        "startedAt": "2026-12-21T07:51:16.068Z",
        "gpu": {"id": "NVIDIA GeForce RTX 5090", "count": 1, "memory": 62, "vcpuCount": 32},
        "ports": ["22/tcp", "2222/tcp"],
        "ssh": {
            "direct": {
                "host": "45.143.122.40",
                "port": 12204,
                "username": "root",
                "command": "ssh root@45.143.122.40 -p 12204"
            },
            "proxy": null
        },
        "runtime": {
            "uptime": 12,
            "ports": [
                {"ip": "45.143.122.40", "private": 22, "public": 12204, "type": "tcp"},
                {"ip": "45.143.122.40", "private": 2222, "public": 30122, "type": "tcp"}
            ]
        }
    });
    let p: Pod = serde_json::from_value(v2).unwrap();
    assert_eq!(p.id, "pod-v2-1");
    assert_eq!(p.desired_status, "RUNNING");
    assert_eq!(p.cost_per_hr, 1.39);
    assert_eq!(p.image_name, "ghcr.io/1905/lobocode:latest-qwen4-q4");
    assert_eq!(p.gpu.as_ref().unwrap().count, 1);
    assert_eq!(p.ssh.as_ref().unwrap().direct.as_ref().unwrap().port, 12204);
    let inst = to_instance(p);
    assert_eq!(inst.status, "RUNNING");
    assert_eq!(inst.cost_per_hr, 1.39);
    // Must pick 2222/tcp mapping, not 22/tcp ssh.direct.
    assert_eq!(
        (inst.ssh_host.as_str(), inst.ssh_port),
        ("45.143.122.40", 30122)
    );
    assert_eq!(
        serde_json::to_value(inst.started_at).unwrap(),
        json!("2026-12-21T07:51:16.068Z")
    );
}

#[test]
fn pod_v2_waiting_for_2222_does_not_misuse_port_22_direct_ssh() {
    let waiting: Pod = serde_json::from_value(json!({
        "id": "pod-wait",
        "name": "lobo",
        "status": "STARTING",
        "ports": ["22/tcp", "2222/tcp"],
        "ssh": {"direct": {"host": "45.143.122.40", "port": 12204, "username": "root", "command": "ssh"}},
        "runtime": {"ports": [{"ip": "45.143.122.40", "private": 22, "public": 12204, "type": "tcp"}]}
    }))
    .unwrap();
    assert_eq!(to_instance(waiting).ssh_port, 0);

    let direct_only: Pod = serde_json::from_value(json!({
        "id": "pod-direct",
        "name": "lobo",
        "status": "RUNNING",
        "ports": ["22/tcp"],
        "ssh": {"direct": {"host": "45.143.122.40", "port": 12204, "username": "root", "command": "ssh"}}
    }))
    .unwrap();
    let i = to_instance(direct_only);
    assert_eq!((i.ssh_host.as_str(), i.ssh_port), ("45.143.122.40", 12204));
}

#[test]
fn create_payload() {
    let p = build_create_payload(&fixture_opts(), "COMMUNITY", 0.0);
    assert_eq!(p["disk"], 80);
    assert_eq!(p["ports"], json!([]));
    assert_eq!(p["cloud"], "COMMUNITY");
    assert_eq!(p["name"], "lobo");
    assert_eq!(p["image"], "img");
    assert_eq!(
        p["gpu"],
        json!({"id": GPU_TYPE, "count": 1, "minRamPerGpu": 32})
    );
    assert_eq!(p["entrypoint"], json!(["bash", "-c"]));
    assert_eq!(p["env"].as_object().unwrap().len(), 11);
    assert_eq!(p["env"]["LOBO_EXPIRES_AT"], "2026-09-23T22:00:00Z");
    assert!(!p["env"].as_object().unwrap().contains_key("RUNPOD_API_KEY"));
    assert!(!p.to_string().contains("R2_"));
    // RunPod REST v2 rejects unknown v1 keys with HTTP 422.
    for forbidden in [
        "cloudType",
        "imageName",
        "gpuTypeIds",
        "gpuCount",
        "containerDiskInGb",
        "volumeInGb",
        "dockerEntrypoint",
        "dockerStartCmd",
        "minDownloadMbps",
        "supportPublicIp",
    ] {
        assert!(p.get(forbidden).is_none(), "forbidden v1 key {forbidden}");
    }
    for s in [
        "sha256sum -c",
        "exec /lobo/lobo-agent",
        "trap die ERR",
        "podTerminate",
        "$LOBO_RELEASE_URL",
    ] {
        assert!(p["cmd"][0].as_str().unwrap().contains(s));
    }
    assert_eq!(
        build_create_payload(&fixture_opts(), "", 0.0)["cloud"],
        "SECURE"
    );
}

#[test]
fn payload_v2_omits_unsupported_min_download_field() {
    for mbps in [0.0, 5000.0, 10000.0] {
        let p = build_create_payload(&fixture_opts(), "SECURE", mbps);
        assert!(p.get("minDownloadMbps").is_none());
        assert_eq!(p["cloud"], "SECURE");
    }
}

#[test]
fn payload_matches_v2_fixtures() {
    let mut o = fixture_opts();
    let mut expected: Value = serde_json::from_str(include_str!(
        "../../../fixtures/runpod/payload_community.json"
    ))
    .unwrap();
    expected["env"]["LOBO_MODEL"] = json!(lobo_proto::DEFAULT_MODEL);
    assert_eq!(build_create_payload(&o, "COMMUNITY", 0.0), expected);
    o.ssh_pub_key = "ssh-ed25519 AAAATEST".into();
    let mut expected: Value = serde_json::from_str(include_str!(
        "../../../fixtures/runpod/payload_secure_5000_ssh.json"
    ))
    .unwrap();
    expected["env"]["LOBO_MODEL"] = json!(lobo_proto::DEFAULT_MODEL);
    assert_eq!(build_create_payload(&o, "SECURE", 5000.0), expected);
}

async fn server() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(|_: &Request| true)
        .respond_with(|r: &Request| {
            if r.headers.get("Authorization").unwrap() != "Bearer key" {
                return ResponseTemplate::new(401);
            }
            if r.url.path() == "/pods/gone" {
                return ResponseTemplate::new(404);
            }
            match r.method.as_str() {
                "POST" => {
                    if r.body_json::<Value>().unwrap()["cloud"] == "SECURE" {
                        ResponseTemplate::new(200).set_body_string(FIXTURE)
                    } else {
                        ResponseTemplate::new(500).set_body_string(
                            "create pod: There are no instances currently available",
                        )
                    }
                }
                "GET" if r.url.path() == "/pods" => {
                    let query = r.url.query().unwrap_or_default();
                    if query.contains("cursor=page2") {
                        ResponseTemplate::new(200).set_body_json(json!({
                            "pods": [{
                                "id": "pod-page-2",
                                "name": "lobo",
                                "status": "RUNNING",
                                "cost": 1.39,
                                "createdAt": "2026-12-21T07:51:14Z"
                            }],
                            "pagination": {"nextCursor": null, "hasNextPage": false}
                        }))
                    } else {
                        let first: Value = serde_json::from_str(FIXTURE).unwrap();
                        ResponseTemplate::new(200).set_body_json(json!({
                            "pods": [first],
                            "pagination": {"nextCursor": "page2", "hasNextPage": true}
                        }))
                    }
                }
                "GET" => ResponseTemplate::new(200).set_body_string(FIXTURE),
                "DELETE" => ResponseTemplate::new(204),
                _ => ResponseTemplate::new(200),
            }
        })
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn client_rest_calls() {
    let s = server().await;
    let c = Client::with_base("key", &s.uri());
    assert!(matches!(
        c.create(&fixture_opts(), "COMMUNITY", 0.0).await,
        Err(Error::NoCapacity(_))
    ));
    assert!(
        !c.create(&fixture_opts(), "SECURE", 0.0)
            .await
            .unwrap()
            .id
            .is_empty()
    );
    let pods = c.list().await.unwrap();
    assert_eq!(pods.len(), 2);
    assert_eq!(pods[1].id, "pod-page-2");
    assert!(!c.get("x").await.unwrap().id.is_empty());
    assert!(matches!(c.get("gone").await, Err(Error::NotFound)));
    c.delete("gone").await.unwrap();
    c.delete("x").await.unwrap();
    let e = Client::with_base("wrong", &s.uri())
        .list()
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(e, "runpod GET /pods: HTTP 401: ");
}

#[tokio::test]
async fn v2_client_rent_makes_single_create_per_cloud() {
    let s = MockServer::start().await;
    Mock::given(|_: &Request| true)
        .respond_with(|r: &Request| {
            let body: Value = r.body_json().unwrap();
            if body["cloud"] == "COMMUNITY" {
                ResponseTemplate::new(200).set_body_json(json!({
                    "id": "p-comm",
                    "name": "lobo",
                    "status": "PROVISIONING",
                    "cost": 0.69
                }))
            } else {
                ResponseTemplate::new(500).set_body_string("no gpu capacity")
            }
        })
        .mount(&s)
        .await;
    let p = RunPodProvider {
        api: Arc::new(Client::with_base("key", &s.uri())),
        domain: "lobo.test".into(),
    };
    let mut o = fixture_opts();
    o.cloud = "secure".into();
    let inst = p.rent(&o, CancellationToken::new(), &|_| {}).await.unwrap();
    assert_eq!(inst.id, "p-comm");
    assert_eq!(inst.detail, "COMMUNITY");
    // Exactly 1 SECURE call + 1 COMMUNITY call (no redundant 5x tier loop).
    assert_eq!(s.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn client_sends_user_agent() {
    let s = server().await;
    let c = Client::with_base("key", &s.uri());
    c.create(&fixture_opts(), "SECURE", 0.0).await.unwrap();
    c.list().await.unwrap();
    c.get("x").await.unwrap();
    c.delete("x").await.unwrap();
    for r in s.received_requests().await.unwrap() {
        assert_eq!(r.headers["user-agent"], http::USER_AGENT);
        assert_eq!(r.headers["content-type"], "application/json");
    }
}

#[test]
fn is_no_capacity_table() {
    for text in [
        "No instances",
        "no longer any instances",
        "no instances available",
        "not enough memory",
        "NO GPU",
    ] {
        assert!(is_no_capacity(text));
    }
    for text in ["unauthorized", "bad key", "internal error"] {
        assert!(!is_no_capacity(text));
    }
}

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<(String, f64)>>,
    succeed_at: usize,
    pods: Vec<Pod>,
    cancel: Option<CancellationToken>,
}
#[async_trait]
impl RunPodApi for Fake {
    async fn create(&self, _: &CreateOpts, cloud: &str, tier: f64) -> Result<Pod> {
        let mut calls = self.calls.lock().unwrap();
        calls.push((cloud.into(), tier));
        if let Some(c) = &self.cancel {
            c.cancel();
        }
        if calls.len() == self.succeed_at {
            Ok(Pod {
                id: "p1".into(),
                ..Default::default()
            })
        } else {
            Err(Error::NoCapacity("sold out".into()))
        }
    }
    async fn list(&self) -> Result<Vec<Pod>> {
        Ok(self.pods.clone())
    }
    async fn get(&self, _: &str) -> Result<Pod> {
        Ok(self.pods[0].clone())
    }
    async fn delete(&self, _: &str) -> Result<()> {
        Ok(())
    }
}
fn provider(api: Arc<Fake>) -> RunPodProvider {
    RunPodProvider {
        api,
        domain: "lobo.test".into(),
    }
}

#[tokio::test]
async fn rent_walks_tiers_and_notes() {
    let api = Arc::new(Fake {
        succeed_at: 7,
        ..Default::default()
    });
    let p = provider(api.clone());
    let notes = Mutex::new(Vec::new());
    let mut o = fixture_opts();
    o.cloud = "secure".into();
    let i = p
        .rent(&o, CancellationToken::new(), &|s| {
            notes.lock().unwrap().push(s)
        })
        .await
        .unwrap();
    assert_eq!(
        *api.calls.lock().unwrap(),
        vec![
            ("SECURE".into(), 10000.0),
            ("SECURE".into(), 5000.0),
            ("SECURE".into(), 2500.0),
            ("SECURE".into(), 1000.0),
            ("SECURE".into(), 0.0),
            ("COMMUNITY".into(), 10000.0),
            ("COMMUNITY".into(), 5000.0)
        ]
    );
    assert_eq!(
        *notes.lock().unwrap(),
        ["no 5090 in SECURE at any network speed"]
    );
    assert_eq!(i.detail, "COMMUNITY, host ≥5000 Mbps");
    assert_eq!(i.api_url, "https://lobo.test/v1");
    let api = Arc::new(Fake::default());
    let p = provider(api.clone());
    assert!(
        p.rent(&fixture_opts(), CancellationToken::new(), &|_| {})
            .await
            .unwrap_err()
            .is_no_capacity()
    );
    assert_eq!(api.calls.lock().unwrap().len(), 5);
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|(c, _)| c == "COMMUNITY")
    );
}

#[tokio::test]
async fn get_terminated_is_not_found() {
    let p = provider(Arc::new(Fake {
        pods: vec![Pod {
            desired_status: "terminated".into(),
            ..Default::default()
        }],
        ..Default::default()
    }));
    assert!(p.get("x").await.unwrap_err().is_not_found());
}

#[tokio::test]
async fn list_filters_by_name() {
    let p = provider(Arc::new(Fake {
        pods: vec![
            Pod {
                name: "lobo".into(),
                id: "ours".into(),
                ..Default::default()
            },
            Pod {
                name: "other".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    }));
    let list = p.list().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "ours");
}

#[test]
fn started_at_falls_back_to_created() {
    let t = "2026-09-23T08:00:00Z".parse().unwrap();
    let i = to_instance(Pod {
        created_at: RunPodTime(Some(t)),
        ..Default::default()
    });
    assert_eq!(i.started_at, GoTime::from_utc(t));
}

#[tokio::test]
async fn cancellation_prevents_next_create_and_preserves_success() {
    for succeed_at in [0, 1] {
        let cancel = CancellationToken::new();
        let api = Arc::new(Fake {
            cancel: Some(cancel.clone()),
            succeed_at,
            ..Default::default()
        });
        let p = provider(api.clone());
        let result = p.rent(&fixture_opts(), cancel, &|_| {}).await;
        if succeed_at == 1 {
            assert_eq!(result.unwrap().id, "p1");
        } else {
            assert!(matches!(result, Err(Error::Cancelled)));
        }
        assert_eq!(api.calls.lock().unwrap().len(), 1);
    }
    let cancel = CancellationToken::new();
    cancel.cancel();
    let api = Arc::new(Fake::default());
    assert!(matches!(
        provider(api.clone())
            .rent(&fixture_opts(), cancel, &|_| {})
            .await,
        Err(Error::Cancelled)
    ));
    assert!(api.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn create_rejection_is_distinct_from_ambiguous_response() {
    for (status, body, kind) in [
        (401, "unauthorized", "rejected"),
        (500, "upstream failed", "provider_api"),
        (200, "broken json", "json"),
    ] {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(status).set_body_string(body))
            .mount(&server)
            .await;
        let client = Client::with_base("k", &server.uri());
        assert_eq!(
            client
                .create(&fixture_opts(), "COMMUNITY", 0.0)
                .await
                .unwrap_err()
                .kind(),
            kind
        );
    }
}
#[test]
fn private_connection_requests_tcp_and_reads_late_mapping() {
    use super::*;
    let mut opts = crate::provider::fixture_opts();
    opts.connection = "ssh".into();
    opts.connection_public_key = "ssh-ed25519 public".into();
    opts.connection_host_key = "private-base64".into();
    let body = build_create_payload(&opts, "COMMUNITY", 0.0);
    assert_eq!(body["ports"], serde_json::json!(["2222/tcp"]));
    assert!(body.get("supportPublicIp").is_none());
    assert!(body["env"].get("CF_TUNNEL_TOKEN").is_none());
    assert_eq!(body["env"]["LOBO_CONNECTION"], "ssh");
    let waiting: Pod = serde_json::from_value(
        serde_json::json!({"id":"p","publicIp":null,"portMappings":null,"runtime":null}),
    )
    .unwrap();
    assert_eq!(to_instance(waiting).ssh_port, 0);
    let running_v1: Pod = serde_json::from_value(
        serde_json::json!({"id":"p","publicIp":"203.0.113.7","portMappings":{"2222":30122}}),
    )
    .unwrap();
    let i = to_instance(running_v1);
    assert_eq!((i.ssh_host.as_str(), i.ssh_port), ("203.0.113.7", 30122));
    let running_v2: Pod = serde_json::from_value(serde_json::json!({
        "id": "p",
        "status": "RUNNING",
        "ports": ["2222/tcp"],
        "runtime": {"ports": [{"ip": "203.0.113.8", "private": 2222, "public": 30222, "type": "tcp"}]}
    }))
    .unwrap();
    let i = to_instance(running_v2);
    assert_eq!((i.ssh_host.as_str(), i.ssh_port), ("203.0.113.8", 30222));
}

#[tokio::test]
#[ignore = "live read-only RunPod v2 API check requiring RUNPOD_API_KEY"]
async fn live_runpod_v2_list_read_only() {
    let key = std::env::var("RUNPOD_API_KEY").expect("RUNPOD_API_KEY must be set");
    let client = Client::new(&key);
    assert_eq!(client.base_url, "https://api.runpod.io/v2");
    let pods = client.list().await.expect("GET /v2/pods failed");
    eprintln!("live RunPod v2 list returned {} pod(s)", pods.len());
    for p in &pods {
        assert!(!p.id.is_empty());
        assert!(!p.desired_status.is_empty());
        eprintln!(
            "  pod id={} status={} cost={:.2}",
            p.id, p.desired_status, p.cost_per_hr
        );
    }
}
