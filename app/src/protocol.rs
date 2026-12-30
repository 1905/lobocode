use crate::{
    backend::Result,
    types::{AppError, PanelState},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const VIEW_SOCKET: &str = "app://view";
pub const BUNDLE_ID: &str = "io.github.1905.lobocode";
pub const ZGX_APP_ID: &str = "io.github.lobocode.app";
pub const PANEL_WIDTH: f64 = 340.0;
pub const SETTINGS_WIDTH: f64 = 520.0;
pub const MIN_HEIGHT: f64 = 160.0;
pub const MAX_HEIGHT: f64 = 900.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Panel,
    Settings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    #[default]
    Cloud,
    Defaults,
    Clients,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Nav {
    pub mode: Mode,
    pub tab: Tab,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub panel: PanelState,
    pub nav: Nav,
    pub notice: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Clock {
    pub snap_at_ms: Option<i64>,
    pub pod_started_ms: Option<i64>,
}

pub fn clock(panel: &PanelState) -> Clock {
    Clock {
        snap_at_ms: panel
            .snap
            .as_ref()
            .and_then(|s| s.at.0)
            .map(|t| t.timestamp_millis()),
        pod_started_ms: panel
            .snap
            .as_ref()
            .and_then(|s| s.pod.as_ref())
            .and_then(|p| p.started_at.0)
            .map(|t| t.timestamp_millis()),
    }
}

pub fn view_json(model: &Model) -> serde_json::Value {
    serde_json::json!({
        "panel": &model.panel,
        "clock": clock(&model.panel),
        "nav": &model.nav,
        "notice": &model.notice,
    })
}

pub fn view_text(model: &Model) -> String {
    view_json(model).to_string()
}

#[derive(Default, Debug, PartialEq)]
pub struct LaunchFlags {
    pub background: bool,
    pub settings: bool,
}

pub fn launch_flags(args: &[String]) -> LaunchFlags {
    LaunchFlags {
        background: args.iter().any(|a| a == "--background"),
        settings: args.iter().any(|a| a == "--settings"),
    }
}

pub fn envelope<T: Serialize>(result: &Result<T>) -> serde_json::Value {
    match result {
        Ok(value) => match serde_json::to_value(value) {
            Ok(value) => serde_json::json!({ "ok": true, "value": value }),
            Err(e) => serde_json::json!({
                "ok": false,
                "error": { "kind": "app", "message": e.to_string() },
            }),
        },
        Err(error) => serde_json::json!({
            "ok": false,
            "error": { "kind": error.kind, "message": error.message },
        }),
    }
}

pub fn invalid(action: &str) -> AppError {
    AppError {
        kind: "invalid".into(),
        message: format!("Invalid {action} request."),
    }
}

pub fn decode_string(action: &str, arg: &serde_json::Value) -> Result<String> {
    arg.as_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid(action))
}

pub fn decode_opt_string(action: &str, arg: &serde_json::Value) -> Result<Option<String>> {
    match arg {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s) => Ok(Some(s.clone())),
        _ => Err(invalid(action)),
    }
}

pub fn decode_set(action: &str, arg: &serde_json::Value) -> Result<BTreeMap<String, String>> {
    match arg {
        serde_json::Value::Array(items) if items.is_empty() => Ok(BTreeMap::new()),
        serde_json::Value::Object(map) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                let v = v.as_str().ok_or_else(|| invalid(action))?;
                out.insert(k.clone(), v.to_owned());
            }
            Ok(out)
        }
        _ => Err(invalid(action)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configure {
    pub path: String,
    pub make_default: bool,
}

pub fn decode_configure(arg: &serde_json::Value) -> Result<Configure> {
    let obj = arg
        .as_object()
        .ok_or_else(|| invalid("configure_opencode"))?;
    let path = obj
        .get("path")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| invalid("configure_opencode"))?
        .to_owned();
    let make_default = obj
        .get("make_default")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| invalid("configure_opencode"))?;
    Ok(Configure { path, make_default })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Navigated {
    pub nav: Nav,
    pub ignored_tab: bool,
}

pub fn apply_navigate(current: Nav, arg: &serde_json::Value) -> Result<Navigated> {
    let obj = arg.as_object().ok_or_else(|| invalid("navigate"))?;
    let mode = match obj.get("mode").and_then(serde_json::Value::as_str) {
        Some("panel") => Mode::Panel,
        Some("settings") => Mode::Settings,
        _ => return Err(invalid("navigate")),
    };
    let (tab, ignored_tab) = match obj.get("tab") {
        None | Some(serde_json::Value::Null) => (current.tab, false),
        Some(serde_json::Value::String(s)) => match s.as_str() {
            "cloud" => (Tab::Cloud, false),
            "defaults" => (Tab::Defaults, false),
            "clients" => (Tab::Clients, false),
            _ => (current.tab, true),
        },
        Some(_) => (current.tab, true),
    };
    Ok(Navigated {
        nav: Nav { mode, tab },
        ignored_tab,
    })
}

pub fn decode_fit_value(arg: &zgx_script::Value) -> Result<(f64, f64)> {
    match (arg.field("w"), arg.field("h")) {
        (Some(zgx_script::Value::Num(w)), Some(zgx_script::Value::Num(h))) => Ok((*w, *h)),
        _ => Err(invalid("fit")),
    }
}

pub fn fit_size(mode: Mode, _w: f64, h: f64) -> (f64, f64) {
    let width = match mode {
        Mode::Panel => PANEL_WIDTH,
        Mode::Settings => SETTINGS_WIDTH,
    };
    let height = if h.is_finite() {
        h.clamp(MIN_HEIGHT, MAX_HEIGHT)
    } else {
        MIN_HEIGHT
    };
    (width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backend::{Backend, CoreBackend},
        store::Store,
        types::{Phase, Step, StepMark},
    };
    use chrono::{DateTime, Utc};
    use lobo_proto::{DownloadProgress, GoTime, Instance, Llama, Snap, Stage, Status};

    #[test]
    fn view_keeps_panel_state_keys() {
        let mut store = Store::new();
        let now = Utc::now();
        store.apply_snap(
            Snap {
                down: true,
                at: GoTime::from_utc(now),
                ..Default::default()
            },
            now,
        );
        let model = Model {
            panel: store.view(now),
            nav: Nav {
                mode: Mode::Settings,
                tab: Tab::Defaults,
            },
            notice: Some("note".into()),
        };
        let view = view_json(&model);
        let expected_panel = serde_json::to_value(&model.panel).unwrap();
        assert_eq!(view["panel"], expected_panel);
        assert_eq!(
            view["nav"],
            serde_json::json!({"mode": "settings", "tab": "defaults"})
        );
        assert_eq!(view["notice"], serde_json::json!("note"));
        assert!(view.get("clock").is_some());
    }

    #[test]
    fn clock_ms_from_gotime_and_zero_is_null() {
        let zero_model = Model {
            panel: PanelState {
                snap: Some(Snap {
                    at: GoTime::ZERO,
                    pod: Some(Instance {
                        started_at: GoTime::ZERO,
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        let zero_clock = clock(&zero_model.panel);
        assert_eq!(
            zero_clock,
            Clock {
                snap_at_ms: None,
                pod_started_ms: None,
            }
        );
        let zero_view = view_json(&zero_model);
        assert_eq!(
            zero_view["clock"],
            serde_json::json!({"snap_at_ms": null, "pod_started_ms": null})
        );

        let snap_at = DateTime::parse_from_rfc3339("2026-10-01T12:00:00.123Z").unwrap();
        let pod_started = DateTime::parse_from_rfc3339("2026-10-01T11:50:00+02:00").unwrap();
        let live_panel = PanelState {
            snap: Some(Snap {
                at: GoTime(Some(snap_at)),
                pod: Some(Instance {
                    started_at: GoTime(Some(pod_started)),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            clock(&live_panel),
            Clock {
                snap_at_ms: Some(snap_at.timestamp_millis()),
                pod_started_ms: Some(pod_started.timestamp_millis()),
            }
        );
    }

    #[test]
    fn numbers_fit_luau() {
        fn check_numbers(v: &serde_json::Value, count: &mut usize) {
            const MAX_SAFE_INT: i64 = 1_i64 << 53;
            match v {
                serde_json::Value::Number(n) => {
                    *count += 1;
                    if let Some(i) = n.as_i64() {
                        assert!(
                            i > -MAX_SAFE_INT && i < MAX_SAFE_INT,
                            "integer out of Luau safe range: {i}"
                        );
                    } else if let Some(u) = n.as_u64() {
                        assert!(
                            u < (1_u64 << 53),
                            "unsigned integer out of Luau safe range: {u}"
                        );
                    } else {
                        assert!(
                            n.as_f64().is_some_and(f64::is_finite),
                            "non-finite number: {n}"
                        );
                    }
                }
                serde_json::Value::Array(items) => {
                    for item in items {
                        check_numbers(item, count);
                    }
                }
                serde_json::Value::Object(map) => {
                    for value in map.values() {
                        check_numbers(value, count);
                    }
                }
                _ => {}
            }
        }

        let now = DateTime::parse_from_rfc3339("2026-10-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let store = Store::new();
        let panel = PanelState {
            phase: Phase::Ready,
            snap: Some(Snap {
                down: false,
                at: GoTime::from_utc(now),
                pod: Some(Instance {
                    provider: "runpod".into(),
                    id: "pod-1".into(),
                    cost_per_hr: 1.49,
                    started_at: GoTime::from_utc(now),
                    host_download_mbps: 1200,
                    ..Default::default()
                }),
                status: Some(Status {
                    stage: Stage::Ready,
                    ctx: 65536,
                    kill_in_s: 1800,
                    download: DownloadProgress {
                        bytes: 1_000_000,
                        total: 2_000_000,
                        mbps: 250.5,
                        ..Default::default()
                    },
                    llama: Some(Llama {
                        requests_processing: 1,
                        gen_tps: 42.5,
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            steps: vec![StepMark {
                step: Step::Rent,
                at_s: 1.25,
            }],
            boot_start_ms: Some(now.timestamp_millis()),
            last_update_ms: Some(now.timestamp_millis()),
            boot_progress: 1.0,
            ..store.view(now)
        };
        let model = Model {
            panel,
            nav: Nav::default(),
            notice: None,
        };
        let view = view_json(&model);
        let mut count = 0;
        check_numbers(&view, &mut count);
        assert!(count > 0, "expected numeric fields in view_json");
    }

    #[tokio::test]
    async fn view_holds_no_raw_secret() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.env");
        let lobo_secret = "sk-raw-secret-0123456789";
        let runpod_secret = "rpa_RAWSECRET0123456789";
        std::fs::write(
            &path,
            format!("LOBO_API_KEY={lobo_secret}\nRUNPOD_API_KEY={runpod_secret}\n"),
        )
        .unwrap();
        let backend = CoreBackend::new(path).unwrap();
        let (cfg, readiness) = backend.config().await.unwrap();
        let mut store = Store::new();
        store.apply_config(cfg, readiness);
        let model = Model {
            panel: store.view(Utc::now()),
            nav: Nav::default(),
            notice: None,
        };
        let text = view_text(&model);
        assert!(text.contains("LOBO_API_KEY"));
        assert!(!text.contains(lobo_secret));
        assert!(!text.contains(runpod_secret));
    }

    #[test]
    fn nav_defaults_to_panel_cloud() {
        let nav = Nav::default();
        assert_eq!(
            nav,
            Nav {
                mode: Mode::Panel,
                tab: Tab::Cloud,
            }
        );
        assert_eq!(
            serde_json::to_value(nav).unwrap(),
            serde_json::json!({"mode": "panel", "tab": "cloud"})
        );
    }

    #[test]
    fn navigate_validates_mode_and_ignores_unknown_tab() {
        let start = Nav {
            mode: Mode::Panel,
            tab: Tab::Defaults,
        };
        assert_eq!(
            apply_navigate(
                start,
                &serde_json::json!({"mode": "settings", "tab": "clients"})
            ),
            Ok(Navigated {
                nav: Nav {
                    mode: Mode::Settings,
                    tab: Tab::Clients,
                },
                ignored_tab: false,
            })
        );
        assert_eq!(
            apply_navigate(start, &serde_json::json!({"mode": "settings"})),
            Ok(Navigated {
                nav: Nav {
                    mode: Mode::Settings,
                    tab: Tab::Defaults,
                },
                ignored_tab: false,
            })
        );
        assert_eq!(
            apply_navigate(
                start,
                &serde_json::json!({"mode": "settings", "tab": "unknown"})
            ),
            Ok(Navigated {
                nav: Nav {
                    mode: Mode::Settings,
                    tab: Tab::Defaults,
                },
                ignored_tab: true,
            })
        );
        assert_eq!(
            apply_navigate(start, &serde_json::json!({"mode": "settings", "tab": 123})),
            Ok(Navigated {
                nav: Nav {
                    mode: Mode::Settings,
                    tab: Tab::Defaults,
                },
                ignored_tab: true,
            })
        );
        assert_eq!(
            apply_navigate(start, &serde_json::json!({"tab": "cloud"})),
            Err(invalid("navigate"))
        );
        assert_eq!(
            apply_navigate(start, &serde_json::json!({"mode": "bogus"})),
            Err(invalid("navigate"))
        );
    }

    #[test]
    fn argv_flags() {
        assert_eq!(
            super::launch_flags(&["--background".into(), "--settings".into()]),
            super::LaunchFlags {
                background: true,
                settings: true
            }
        );
        assert_eq!(super::launch_flags(&[]), super::LaunchFlags::default());
    }

    #[test]
    fn envelope_keeps_app_error_kind() {
        let ok: Result<i32> = Ok(7);
        assert_eq!(envelope(&ok), serde_json::json!({"ok": true, "value": 7}));
        let err: Result<i32> = Err(AppError {
            kind: "opencode".into(),
            message: "Choose an existing JSON or JSONC configuration file.".into(),
        });
        assert_eq!(
            envelope(&err),
            serde_json::json!({
                "ok": false,
                "error": {
                    "kind": "opencode",
                    "message": "Choose an existing JSON or JSONC configuration file."
                }
            })
        );
        let invalid_err: Result<()> = Err(invalid("config_save"));
        assert_eq!(
            envelope(&invalid_err),
            serde_json::json!({
                "ok": false,
                "error": {
                    "kind": "invalid",
                    "message": "Invalid config_save request."
                }
            })
        );
    }

    #[test]
    fn decoding_rejects_wrong_types_without_echo() {
        let sentinel = "SECRET_INPUT_98765";

        let assert_invalid = |action: &str, err: AppError| {
            assert_eq!(err.kind, "invalid");
            assert_eq!(err.message, format!("Invalid {action} request."));
            assert!(!err.message.contains(sentinel));
        };

        assert_eq!(
            decode_string("set_provider", &serde_json::json!("runpod")),
            Ok("runpod".into())
        );
        assert_invalid(
            "set_provider",
            decode_string("set_provider", &serde_json::json!([sentinel])).unwrap_err(),
        );

        assert_eq!(
            decode_opt_string("opencode_info", &serde_json::Value::Null),
            Ok(None)
        );
        assert_eq!(
            decode_opt_string("opencode_info", &serde_json::json!("/a.json")),
            Ok(Some("/a.json".into()))
        );
        assert_invalid(
            "opencode_info",
            decode_opt_string("opencode_info", &serde_json::json!({"k": sentinel})).unwrap_err(),
        );

        assert_eq!(
            decode_set("config_save", &serde_json::json!([])),
            Ok(BTreeMap::new())
        );
        assert_eq!(
            decode_set("config_save", &serde_json::json!({"LOBO_CTX": "65536"})),
            Ok(BTreeMap::from([("LOBO_CTX".into(), "65536".into())]))
        );
        assert_invalid(
            "config_save",
            decode_set("config_save", &serde_json::json!([sentinel])).unwrap_err(),
        );
        assert_invalid(
            "config_save",
            decode_set("config_save", &serde_json::json!({sentinel: 42})).unwrap_err(),
        );

        assert_eq!(
            decode_configure(&serde_json::json!({"path": "/tmp/a.json", "make_default": true})),
            Ok(Configure {
                path: "/tmp/a.json".into(),
                make_default: true,
            })
        );
        assert_invalid(
            "configure_opencode",
            decode_configure(&serde_json::json!({"path": sentinel, "make_default": "yes"}))
                .unwrap_err(),
        );
        assert_invalid(
            "navigate",
            apply_navigate(Nav::default(), &serde_json::json!({"mode": sentinel})).unwrap_err(),
        );
        assert_invalid(
            "fit",
            decode_fit_value(&zgx_script::Value::Str(sentinel.into())).unwrap_err(),
        );
    }

    #[test]
    fn fit_clamps_width_by_mode_and_height() {
        assert_eq!(fit_size(Mode::Panel, 999.0, 260.0), (PANEL_WIDTH, 260.0));
        // grow
        assert_eq!(fit_size(Mode::Panel, 100.0, 640.0), (PANEL_WIDTH, 640.0));
        // shrink
        assert_eq!(fit_size(Mode::Panel, 100.0, 200.0), (PANEL_WIDTH, 200.0));
        // clamp min and max
        assert_eq!(
            fit_size(Mode::Settings, 10.0, 20.0),
            (SETTINGS_WIDTH, MIN_HEIGHT)
        );
        assert_eq!(
            fit_size(Mode::Settings, 10.0, 2000.0),
            (SETTINGS_WIDTH, MAX_HEIGHT)
        );

        let nan_val = zgx_script::Value::record([
            ("w", zgx_script::Value::Num(500.0)),
            ("h", zgx_script::Value::Num(f64::NAN)),
        ]);
        let (w, h) = decode_fit_value(&nan_val).unwrap();
        assert!(h.is_nan());
        assert_eq!(fit_size(Mode::Panel, w, h), (PANEL_WIDTH, MIN_HEIGHT));

        let inf_val = zgx_script::Value::record([
            ("w", zgx_script::Value::Num(100.0)),
            ("h", zgx_script::Value::Num(f64::INFINITY)),
        ]);
        let (w, h) = decode_fit_value(&inf_val).unwrap();
        assert!(h.is_infinite());
        assert_eq!(fit_size(Mode::Settings, w, h), (SETTINGS_WIDTH, MIN_HEIGHT));
    }

    #[test]
    fn zgx_application_id_is_valid() {
        assert!(
            zgx_desktop::Application::new()
                .application_id(ZGX_APP_ID)
                .is_ok()
        );
    }
}
