use chrono::{DateTime, TimeDelta, Utc};
use lobo_proto::*;
use lobocode_app::store::Store;
use std::collections::BTreeMap;
fn now() -> DateTime<Utc> {
    "2026-09-29T12:00:00Z".parse().unwrap()
}
fn config() -> (ConfigShow, Readiness) {
    let values: BTreeMap<String, String> = [
        ("RUNPOD_API_KEY", "rpa_…a1b2"),
        ("VASTAI_API_KEY", "3f9c…c0de"),
        ("LOBO_CONNECTION", "ssh"),
        ("LOBO_CLOUD_PORT", "8933"),
        ("LOBO_API_KEY", "sk-9…7e4d"),
        ("LOBO_PROVIDER", "vast"),
        ("LOBO_MODEL", "qwen4-q4"),
        ("LOBO_IMAGE", "ghcr.io/1905/lobocode:latest-qwen4-q4"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    let c = ConfigShow {
        path: "/Users/you/.config/lobo/config.env".into(),
        exists: true,
        set: values.keys().map(|k| (k.clone(), true)).collect(),
        values,
    };
    let r = Readiness {
        exists: true,
        cloud_ready: true,
        ready: true,
        providers: vec!["runpod".into(), "vast".into()],
        default_provider: "vast".into(),
        default_model: "qwen4-q4".into(),
        ..Default::default()
    };
    (c, r)
}
fn base() -> Store {
    let mut s = Store::new();
    let (c, r) = config();
    s.apply_config(c, r);
    s.apply_snap(
        Snap {
            down: true,
            at: GoTime::from_utc(now()),
            ..Default::default()
        },
        now(),
    );
    s
}
fn running() -> Snap {
    Snap {
        pod: Some(Instance {
            provider: "runpod".into(),
            id: "rysv8058qqhsqc".into(),
            status: "RUNNING".into(),
            detail: "COMMUNITY, ≥5000 Mbps".into(),
            cost_per_hr: 0.69,
            started_at: GoTime::from_utc(now() - TimeDelta::seconds(8342)),
            host_download_mbps: 5000,
            api_url: "http://127.0.0.1:8933/v1".into(),
            ..Default::default()
        }),
        version: Some(Manifest {
            version: "2026.09.25-10".into(),
            git_sha: "4b513b3".into(),
            ..Default::default()
        }),
        status: Some(Status {
            stage: Stage::Ready,
            uptime_s: 8342,
            idle_s: 180,
            kill_in_s: 1634,
            kill_reason: "idle".into(),
            gpu: Some(Gpu {
                name: "NVIDIA GeForce RTX 5090".into(),
                vram_used_mb: 23347,
                vram_total_mb: 32607,
                util_pct: 87,
            }),
            llama: Some(Llama {
                requests_processing: 1,
                gen_tps: 45.1,
                prompt_tps: 503.9,
                prompt_tokens_total: 857350,
                gen_tokens_total: 115498,
                ..Default::default()
            }),
            model: "qwen4-q4".into(),
            ctx: 65536,
            ..Default::default()
        }),
        down: false,
        at: GoTime::from_utc(now()),
    }
}
fn boot() -> Store {
    let mut s = base();
    let t0 = now() - TimeDelta::seconds(72);
    s.begin_up(t0);
    for (phase, seconds) in [
        ("create", 8),
        ("image", 41),
        ("tunnel", 43),
        ("gpu", 44),
        ("download", 45),
    ] {
        s.handle_event(
            &UpEvent {
                phase: phase.into(),
                ..Default::default()
            },
            t0 + TimeDelta::seconds(seconds),
        );
    }
    s.handle_event(
        &UpEvent {
            phase: "download".into(),
            detail: "vast 26461230, offer 51401937, 18877 Mbps down, California, US, $0.73/h"
                .into(),
            download: Some(DownloadProgress {
                bytes: 12_400_000_000,
                total: 22_082_528_352,
                verifying: true,
                source: "https://models.stealthcopilot.io".into(),
                ..Default::default()
            }),
            ..Default::default()
        },
        now(),
    );
    s.apply_snap(
        Snap {
            pod: Some(Instance {
                provider: "vast".into(),
                id: "26461230".into(),
                status: "running".into(),
                detail: "offer 51401937, 18877 Mbps down, California, US".into(),
                cost_per_hr: 0.73,
                started_at: GoTime::from_utc(t0),
                host_download_mbps: 18877,
                ..Default::default()
            }),
            at: GoTime::from_utc(now()),
            ..Default::default()
        },
        now(),
    );
    s
}
fn fixtures() -> Vec<(&'static str, Store)> {
    let mut ready = base();
    ready.apply_snap(running(), now());
    let mut fail = base();
    fail.begin_up(now());
    for detail in [
        "Model chunk failed SHA-256 verification; instance deleted",
        "create: bad host, renting another pod (4/4)",
        "vast 26461301, offer 51399812, 9129 Mbps down, Quebec, CA",
    ] {
        fail.handle_event(
            &UpEvent {
                phase: "failed".into(),
                detail: detail.into(),
                ..Default::default()
            },
            now(),
        );
    }
    fail.up_ended(None);
    fail.stop_failed("Startup failed on four GPU hosts. All four instances were deleted.".into());
    let mut stopping = base();
    stopping.begin_stop();
    let mut out = vec![
        ("off", base()),
        ("boot", boot()),
        ("loading", Store::new()),
        ("ready", ready),
        ("fail", fail),
        ("stopping", stopping),
    ];
    let mut setup = Store::new();
    setup.apply_config(
        ConfigShow {
            path: "/Users/you/.config/lobo/config.env".into(),
            ..Default::default()
        },
        Readiness {
            default_provider: "runpod".into(),
            default_model: lobo_proto::DEFAULT_CLOUD_MODEL.into(),
            ..Default::default()
        },
    );
    setup.needs_setup();
    out.push(("setup", setup));
    for (name, providers) in [
        ("off_nokeys", vec![]),
        ("off_one_provider", vec!["runpod".to_string()]),
    ] {
        let mut s = base();
        let (mut c, mut r) = config();
        r.providers = providers;
        r.cloud_ready = !r.providers.is_empty();
        r.ready = r.cloud_ready;
        r.default_provider = "runpod".into();
        c.values.insert("LOBO_PROVIDER".into(), "runpod".into());
        c.set.insert("VASTAI_API_KEY".into(), false);
        c.set.insert("RUNPOD_API_KEY".into(), r.cloud_ready);
        s.apply_config(c, r);
        out.push((name, s));
    }
    let mut sha = boot();
    sha.handle_event(
        &UpEvent {
            phase: "verify".into(),
            download: Some(DownloadProgress {
                bytes: 12_400_000_000,
                total: 22_082_528_352,
                verifying: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        now(),
    );
    out.push(("boot_verify_sha", sha));
    let mut fail = base();
    fail.apply_snap(running(), now());
    fail.stop_failed("down: delete denied".into());
    out.push(("fail_pod", fail));
    let mut warning = base();
    warning.apply_snap(running(), now());
    warning.set_warning(Some("status: connection timed out".into()));
    out.push(("ready_warning", warning));
    let mut soon = base();
    let mut snap = running();
    let st = snap.status.as_mut().unwrap();
    st.kill_in_s = 240;
    st.llama.as_mut().unwrap().requests_processing = 0;
    soon.apply_snap(snap, now());
    out.push(("ready_kill_soon", soon));
    out
}
fn luau_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                use std::fmt::Write;
                write!(out, "\\{:03}", c as u32).unwrap();
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn luau_literal(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "nil".into(),
        serde_json::Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        serde_json::Value::Number(n) => {
            assert!(
                n.as_f64().is_some_and(f64::is_finite),
                "non-finite number in Luau fixture: {n}"
            );
            n.to_string()
        }
        serde_json::Value::String(s) => luau_string(s),
        serde_json::Value::Array(items) => {
            if items.is_empty() {
                return "{}".into();
            }
            let parts: Vec<String> = items
                .iter()
                .map(|item| {
                    assert!(!item.is_null(), "null element in Luau array fixture");
                    luau_literal(item)
                })
                .collect();
            format!("{{ {} }}", parts.join(", "))
        }
        serde_json::Value::Object(map) => {
            if map.is_empty() {
                return "{}".into();
            }
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("[{}] = {}", luau_string(k), luau_literal(v)))
                .collect();
            format!("{{ {} }}", parts.join(", "))
        }
    }
}

fn render_fixtures() -> Vec<(String, String)> {
    const HEADER: &str = "-- Generated by tests/fixtures.rs (make app-fixtures). Do not edit.";
    let mut out = Vec::new();
    for (name, store) in fixtures() {
        let model = lobocode_app::protocol::Model {
            panel: store.view(now()),
            nav: lobocode_app::protocol::Nav::default(),
            notice: None,
        };
        let view = lobocode_app::protocol::view_json(&model);
        let content = format!(
            "{HEADER}\nreturn ({{ name = {}, now_ms = {}, view = {} }} :: any)\n",
            luau_string(name),
            now().timestamp_millis(),
            luau_literal(&view)
        );
        out.push((format!("panel_{name}.luau"), content));
    }
    let (c, r) = config();
    let settings = serde_json::json!({
        "config": c,
        "readiness": r,
        "catalog": Store::new().view(now()).catalog
    });
    out.push((
        "settings.luau".into(),
        format!("{HEADER}\nreturn ({} :: any)\n", luau_literal(&settings)),
    ));
    let time_cases_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/time_cases.json");
    let time_cases: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(time_cases_path).unwrap()).unwrap();
    out.push((
        "time_cases.luau".into(),
        format!("{HEADER}\nreturn ({} :: any)\n", luau_literal(&time_cases)),
    ));
    out
}

#[allow(dead_code)]
pub fn write_render_fixtures() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/tests/fixtures");
    std::fs::create_dir_all(&dir).unwrap();
    let generated = render_fixtures();
    let expected: std::collections::BTreeSet<&str> =
        generated.iter().map(|(n, _)| n.as_str()).collect();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("panel_")
            && name.ends_with(".luau")
            && !expected.contains(name.as_ref())
        {
            std::fs::remove_file(entry.path()).unwrap();
        }
    }
    for (name, content) in generated {
        std::fs::write(dir.join(name), content).unwrap();
    }
}

#[test]
fn luau_fixtures_are_current() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/tests/fixtures");
    let generated = render_fixtures();
    let expected: std::collections::BTreeSet<&str> =
        generated.iter().map(|(n, _)| n.as_str()).collect();
    let mut stale = Vec::new();
    for (name, content) in &generated {
        match std::fs::read_to_string(dir.join(name)) {
            Ok(existing) if existing == *content => {}
            _ => stale.push(name.clone()),
        }
    }
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("panel_")
                && name.ends_with(".luau")
                && !expected.contains(name.as_str())
            {
                stale.push(name);
            }
        }
    }
    assert!(
        stale.is_empty(),
        "stale Luau fixtures ({}): run make app-fixtures",
        stale.join(", ")
    );
}
#[test]
fn render_fixtures_cover_inventory() {
    let fixtures = fixtures();
    let names: std::collections::BTreeSet<_> = fixtures.iter().map(|(n, _)| *n).collect();
    assert_eq!(
        names,
        [
            "off",
            "boot",
            "ready",
            "fail",
            "setup",
            "loading",
            "stopping",
            "off_nokeys",
            "off_one_provider",
            "boot_verify_sha",
            "fail_pod",
            "ready_warning",
            "ready_kill_soon"
        ]
        .into_iter()
        .collect()
    );
    for phase in ["SCAN", "SETUP", "OFF", "BOOT", "RUN", "STOP", "FAIL"] {
        assert!(
            fixtures
                .iter()
                .any(|(_, s)| s.view(now()).phase.word() == phase),
            "{phase}"
        );
    }
    for (_, store) in fixtures {
        let value = serde_json::to_value(store.view(now())).unwrap();
        for field in ["target", "is_local", "models", "local_memory"] {
            assert!(value.get(field).is_none(), "{field}");
        }
    }
}
