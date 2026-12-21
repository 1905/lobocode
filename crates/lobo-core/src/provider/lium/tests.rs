use super::*;
use crate::provider::fixture_opts;
use std::sync::atomic::{AtomicUsize, Ordering};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path, query_param},
};

fn exec(id: &str, price: f64, down_mbps: f64) -> Executor {
    Executor {
        id: id.into(),
        machine_name: GPU_TYPE.into(),
        gpu_class: GPU_TYPE.into(),
        price_per_gpu: Some(price),
        gpu_count: Some(1),
        available_gpu_count: Some(1),
        effective_download_speed_mbps: Some(down_mbps),
        disk_health_ok: Some(true),
        free_port_count: Some(20),
        node_reliability_pct: Some(98.5),
        location: Some(Location {
            city: "Austin".into(),
            country_code: "US".into(),
            country: "United States".into(),
        }),
        specs: Some(ExecutorSpecs {
            hard_disk: Some(HardDiskSpecs {
                free: Some(500 * 1024 * 1024),
            }),
        }),
        ..Default::default()
    }
}

fn pod_json(id: &str, name: &str, ports: Value) -> Value {
    json!({
        "id": id,
        "executor_id": "exec-1",
        "pod_name": name,
        "status": "RUNNING",
        "ssh_connect_cmd": "ssh root@203.0.113.10 -p 31022",
        "ports_mapping": ports,
        "price": 0.55,
        "created_at": "2026-12-20T08:00:00.123456",
        "executor": {
            "id": "exec-1",
            "executor_ip_address": "203.0.113.10",
            "price_per_gpu": 0.55,
            "effective_download_speed_mbps": 1200.0,
            "location": {"city": "Austin", "country_code": "US"}
        }
    })
}

#[test]
fn filter_executors_checks_gpu_price_speed_disk_ports_and_sorts() {
    let mut whole_8gpu = exec("whole8", 0.40, 2000.0);
    whole_8gpu.gpu_count = Some(8);
    whole_8gpu.available_gpu_count = Some(8);

    let mut splittable_4gpu = exec("split4", 0.50, 1500.0);
    splittable_4gpu.gpu_count = Some(4);
    splittable_4gpu.available_gpu_count = Some(2);
    splittable_4gpu.min_gpu_count_for_ssh_only_rental = Some(1);

    let mut slow = exec("slow", 0.45, 500.0);
    slow.effective_download_speed_mbps = Some(500.0);

    let mut small_disk = exec("small-disk", 0.45, 2000.0);
    small_disk.specs = Some(ExecutorSpecs {
        hard_disk: Some(HardDiskSpecs {
            free: Some(40 * 1024 * 1024),
        }),
    });

    let mut spot_only = exec("spot-only", 0.40, 2000.0);
    spot_only.spot_offer_only = true;

    let mut low_rel = exec("low-rel", 0.45, 2000.0);
    low_rel.node_reliability_pct = Some(80.0);

    let cheap_fast = exec("cheap", 0.50, 2200.0);
    let pricey = exec("pricey", 1.50, 3000.0);

    let kept = filter_executors(
        vec![
            whole_8gpu,
            splittable_4gpu,
            slow,
            small_disk,
            spot_only,
            low_rel,
            cheap_fast,
            pricey,
        ],
        1.20,
        100,
    );
    let ids: Vec<_> = kept.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["cheap", "split4"]);
}

#[test]
fn split_image_and_template_body_handle_digest_and_tag() {
    assert_eq!(
        split_image("ghcr.io/1905/lobocode@sha256:abc"),
        ("ghcr.io/1905/lobocode", "sha256:abc", None)
    );
    assert_eq!(
        split_image("ghcr.io/sandquattro/lobocode:latest-qwen4-q4"),
        ("ghcr.io/sandquattro/lobocode", "", Some("latest-qwen4-q4"))
    );

    let mut o = fixture_opts();
    o.image = "ghcr.io/sandquattro/lobocode@sha256:deadbeef".into();
    o.image_model = true;
    o.connection = "ssh".into();
    o.connection_public_key = "ssh-ed25519 AAAA".into();
    o.connection_host_key = "c2VjcmV0".into();
    o.boot_id = "0123456789abcdef".into();
    let body = template_body(&o);
    assert_eq!(body["docker_image"], "ghcr.io/sandquattro/lobocode");
    assert_eq!(body["docker_image_digest"], "sha256:deadbeef");
    assert!(body["docker_image_tag"].is_null());
    assert_eq!(body["internal_ports"], json!([22, 2222]));
    assert_eq!(body["volumes"], json!(["/workspace"]));
    assert_eq!(body["one_time_template"], true);
    assert_eq!(body["is_temporary"], true);
    assert_eq!(body["environment"]["LOBO_PROVIDER"], "lium");
    assert!(body["environment"].get("LIUM_API_KEY").is_none());
}

#[test]
fn mapped_port_parses_object_and_string_json() {
    assert_eq!(
        mapped_port(&json!({"22": 30001, "2222": 30002}), 2222),
        30002
    );
    assert_eq!(mapped_port(&json!({"2222": "30003"}), 2222), 30003);
    assert_eq!(
        mapped_port(&json!("{\"22\": 30001, \"2222\": 30004}"), 2222),
        30004
    );
    assert_eq!(mapped_port(&json!({"22": 30001}), 2222), 0);
}

#[test]
fn to_instance_extracts_ssh_host_port_and_naive_utc_time() {
    let pod: Pod = serde_json::from_value(pod_json(
        "pod-uuid-1",
        POD_NAME,
        json!({"22": 31022, "2222": 31222}),
    ))
    .unwrap();
    let inst = to_instance(pod);
    assert_eq!(inst.provider, "lium");
    assert_eq!(inst.id, "pod-uuid-1");
    assert_eq!(inst.ssh_host, "203.0.113.10");
    assert_eq!(inst.ssh_port, 31222);
    assert_eq!(inst.cost_per_hr, 0.55);
    assert_eq!(inst.host_download_mbps, 1200);
    assert_eq!(inst.detail, "1200 Mbps down, Austin, US");
    assert!(!inst.started_at.is_zero());
}

#[tokio::test]
async fn list_filters_pod_name_and_delete_sends_expected_name() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/pods"))
        .and(header("X-API-Key", "lium-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pod_json("p1", POD_NAME, json!({"2222": 40001})),
            pod_json("p2", "other-app", json!({"2222": 40002})),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/pods/p1"))
        .and(query_param("expected_name", POD_NAME))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let p = LiumProvider::new(Client::with_base("lium-key", &server.uri()), 1.2, "");
    let list = p.list().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "p1");
    assert_eq!(list[0].ssh_port, 40001);
    p.delete("p1").await.unwrap();
    server.verify().await;
}

#[tokio::test]
async fn rent_retries_rejected_executor_and_tracks_unready_until_ready() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/executors"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            exec("exec-bad-1", 0.50, 1200.0),
            exec("exec-good-2", 0.60, 1400.0),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/pods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/templates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "tmpl-1"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/executors/exec-bad-1/rent"))
        .respond_with(ResponseTemplate::new(409).set_body_string("already rented"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/executors/exec-good-2/rent"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"pod_id": "pod-2"})))
        .mount(&server)
        .await;

    let p = LiumProvider::new(Client::with_base("lium-key", &server.uri()), 1.2, "");
    let mut o = fixture_opts();
    o.connection = "ssh".into();
    o.connection_public_key = "ssh-ed25519 AAAA".into();
    o.boot_id = "boot1234".into();
    let notes = Mutex::new(Vec::new());
    let inst = p
        .rent(&o, CancellationToken::new(), &|n| {
            notes.lock().unwrap().push(n);
        })
        .await
        .unwrap();
    assert_eq!(inst.id, "pod-2");
    assert_eq!(inst.provider, "lium");
    assert!(
        notes
            .lock()
            .unwrap()
            .iter()
            .any(|n| n.contains("unavailable"))
    );
    assert!(p.unready.lock().unwrap().contains("exec-good-2"));
    p.mark_ready("pod-2");
    assert!(!p.unready.lock().unwrap().contains("exec-good-2"));
}

#[tokio::test]
async fn rent_402_stops_immediately_and_cleans_template() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/executors"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            exec("exec-1", 0.50, 1200.0),
            exec("exec-2", 0.60, 1400.0),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/pods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/templates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "tmpl-2"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/executors/exec-1/rent"))
        .respond_with(ResponseTemplate::new(402).set_body_string("insufficient balance"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/templates/tmpl-2"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let p = LiumProvider::new(Client::with_base("lium-key", &server.uri()), 1.2, "");
    let err = p
        .rent(&fixture_opts(), CancellationToken::new(), &|_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, Error::NoCredit));
    server.verify().await;
}

#[tokio::test]
async fn uncertain_rent_adopts_only_matching_pod() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/executors"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([exec("exec-1", 0.50, 1200.0)])),
        )
        .mount(&server)
        .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    Mock::given(method("GET"))
        .and(path("/pods"))
        .respond_with(move |_: &wiremock::Request| {
            if calls_c.fetch_add(1, Ordering::SeqCst) == 0 {
                ResponseTemplate::new(200).set_body_json(json!([]))
            } else {
                ResponseTemplate::new(200).set_body_json(json!([
                    pod_json("pod-other-laptop", "lobo-other999", json!({"2222": 41001})),
                    pod_json("pod-adopted", "lobo-boot1234", json!({"2222": 41000})),
                ]))
            }
        })
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/templates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "tmpl-3"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/executors/exec-1/rent"))
        .respond_with(ResponseTemplate::new(502).set_body_string("bad gateway"))
        .mount(&server)
        .await;

    let mut p = LiumProvider::new(Client::with_base("lium-key", &server.uri()), 1.2, "");
    p.adopt_wait = Duration::from_millis(10);
    let mut o = fixture_opts();
    o.boot_id = "boot1234567890ab".into();
    let inst = p.rent(&o, CancellationToken::new(), &|_| {}).await.unwrap();
    assert_eq!(inst.id, "pod-adopted");
}

#[tokio::test]
async fn delete_owned_uses_boot_specific_expected_name_and_error_codes_classify() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/pods/p-own"))
        .and(query_param("expected_name", "lobo-deadbeef"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let p = LiumProvider::new(Client::with_base("lium-key", &server.uri()), 1.2, "");
    p.delete_owned("p-own", "deadbeef01234567").await.unwrap();
    assert!(p.delete_owned("p-own", "").await.is_err());

    // 403 insufficient_balance -> NoCredit
    Mock::given(method("POST"))
        .and(path("/executors/exec-bal/rent"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({"error": {"code": "insufficient_balance"}})),
        )
        .mount(&server)
        .await;
    let err = p
        .client
        .rent("exec-bal", &json!({}), "k1")
        .await
        .unwrap_err();
    assert!(matches!(err, Error::NoCredit));

    // 404 node_not_found -> Rejected (skippable)
    Mock::given(method("POST"))
        .and(path("/executors/exec-404/rent"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"error": {"code": "node_not_found"}})),
        )
        .mount(&server)
        .await;
    let err = p
        .client
        .rent("exec-404", &json!({}), "k2")
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Rejected(_)));

    // 409 idempotency_outcome_unknown -> Api (uncertain, not Rejected)
    Mock::given(method("POST"))
        .and(path("/executors/exec-idem/rent"))
        .respond_with(
            ResponseTemplate::new(409)
                .set_body_json(json!({"error": {"code": "idempotency_outcome_unknown"}})),
        )
        .mount(&server)
        .await;
    let err = p
        .client
        .rent("exec-idem", &json!({}), "k3")
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Api(_)));

    // 422 validation_error -> CreateRejected (fatal, stops loop)
    Mock::given(method("POST"))
        .and(path("/executors/exec-422/rent"))
        .respond_with(
            ResponseTemplate::new(422)
                .set_body_json(json!({"error": {"code": "validation_error"}})),
        )
        .mount(&server)
        .await;
    let err = p
        .client
        .rent("exec-422", &json!({}), "k4")
        .await
        .unwrap_err();
    assert!(matches!(err, Error::CreateRejected(_)));

    // Redirects are never followed (prevents X-API-Key leak) and secrets are scrubbed.
    Mock::given(method("GET"))
        .and(path("/pods"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "https://evil.example/"))
        .mount(&server)
        .await;
    assert!(p.client.list().await.is_err());

    assert_eq!(short_id("αβγδεζηθικ"), "αβγδεζηθ");
    server.verify().await;
}
