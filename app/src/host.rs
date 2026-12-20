use crate::{
    backend::{Backend, CoreBackend, Result},
    commands::Desktop,
    controller::Controller,
    notify::Notifier,
    prefs::Prefs,
    protocol::{self, Model, VIEW_SOCKET},
    types::Note,
};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
    sync::Arc,
};
use tokio::sync::watch;
use zgx_desktop::{Application, WindowContext, WindowFactory, WindowHandle, WindowOptions};
use zgx_script::{Message, ScriptHost, Socket, SocketRequest};

const ENTRY: &str = "app.luau";

#[cfg(not(debug_assertions))]
static UI: zgx_script::Bundle = zgx_script::include_bundle!("app");

struct Silent;
impl Notifier for Silent {
    fn send(&self, _n: &Note) {}
}

struct NoopDesktop;
impl Desktop for NoopDesktop {
    fn copy_text(&self, _text: &str) -> Result<()> {
        Ok(())
    }

    fn reveal(&self, _path: &Path) -> Result<()> {
        Ok(())
    }

    fn open(&self, _path: &Path) -> Result<()> {
        Ok(())
    }
}

pub struct ViewHub {
    tx: watch::Sender<Arc<Model>>,
}

impl ViewHub {
    pub fn new() -> Arc<Self> {
        let (tx, _rx) = watch::channel(Arc::new(Model::default()));
        Arc::new(Self { tx })
    }

    pub fn update(&self, change: impl FnOnce(&mut Model)) {
        self.tx.send_modify(|model| {
            change(Arc::make_mut(model));
        });
    }

    pub fn current(&self) -> Arc<Model> {
        self.tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Model>> {
        self.tx.subscribe()
    }
}

pub struct Core {
    pub controller: Arc<Controller>,
    pub hub: Arc<ViewHub>,
}

pub fn start_core(
    backend: Arc<dyn Backend>,
    notifier: Arc<dyn Notifier>,
    prefs_dir: Option<PathBuf>,
    runtime: tokio::runtime::Handle,
) -> Core {
    let prefs = prefs_dir.as_deref().map(Prefs::load).unwrap_or_default();
    let hub = ViewHub::new();
    let emit_hub = Arc::clone(&hub);
    let emit = Arc::new(move |s| {
        emit_hub.update(|m| m.panel = s);
    });
    let controller = Controller::new(
        backend,
        notifier,
        Arc::new(lobo_core::clock::SystemClock),
        prefs,
        prefs_dir,
        runtime,
        emit,
    );
    hub.update(|m| m.panel = controller.state());
    controller.install_panic_hook();
    controller.spawn_loops();
    Core { controller, hub }
}

pub struct Ctx {
    hub: Arc<ViewHub>,
}

impl Ctx {
    pub fn new(
        core: &Core,
        _desktop: Arc<dyn Desktop>,
        _runtime: tokio::runtime::Handle,
        _window: Option<WindowHandle>,
        _windows: Option<WindowFactory>,
    ) -> Rc<Ctx> {
        Rc::new(Ctx {
            hub: Arc::clone(&core.hub),
        })
    }
}

pub fn register(host: &ScriptHost, ctx: Rc<Ctx>) {
    let hub = Arc::clone(&ctx.hub);
    host.socket_connector(move |request, socket| send_view(hub.subscribe(), request, socket));
}

async fn send_view(
    mut view: watch::Receiver<Arc<Model>>,
    request: SocketRequest,
    socket: Socket,
) -> std::result::Result<(), String> {
    if request.url != VIEW_SOCKET {
        return Err(format!("{}: the host has no such socket", request.url));
    }
    socket.opened();
    loop {
        let shown = protocol::view_text(&view.borrow_and_update());
        socket.receive(Message::Text(shown));
        loop {
            tokio::select! {
                said = socket.next() => if said.is_none() {
                    return Ok(());
                },
                changed = view.changed() => match changed {
                    Ok(()) => break,
                    Err(_) => return Err("the view is not kept any more".into()),
                },
            }
        }
    }
}

pub fn prefs_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| {
        PathBuf::from(h)
            .join("Library")
            .join("Application Support")
            .join(protocol::BUNDLE_ID)
    })
}

fn mount(host: &ScriptHost, cx: &mut WindowContext) {
    #[cfg(feature = "devtools")]
    {
        let asked = zgx_script::inspect::asked();
        if asked {
            zgx_script::inspect::prepare();
        }
        let handle = cx.render(host.view());
        let devtools = if asked {
            #[cfg(debug_assertions)]
            let script_label = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("ui")
                .join(ENTRY)
                .display()
                .to_string();
            #[cfg(not(debug_assertions))]
            let script_label = Path::new(UI.root).join(ENTRY).display().to_string();

            let session =
                zgx_script::inspect::Session::new(&cx.ui, handle, host, Some(cx.inspector.clone()));
            let tasks = cx.tasks.clone();
            zgx_script::inspect::serve(session, &script_label, move |task| tasks.spawn(task))
                .map_err(|error| eprintln!("lobocode: devtools: {error}"))
                .ok()
        } else {
            None
        };
        cx.on_closed(move || drop(devtools));
    }
    #[cfg(not(feature = "devtools"))]
    {
        let _ = cx.render(host.view());
    }
}

pub fn run() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("lobocode: runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let backend = match CoreBackend::new(CoreBackend::configured_path()) {
        Ok(b) => Arc::new(b),
        Err(e) => {
            eprintln!("lobocode: backend: {e}");
            return ExitCode::FAILURE;
        }
    };
    let runtime_handle = runtime.handle().clone();
    let core = start_core(
        backend,
        Arc::new(Silent),
        prefs_dir(),
        runtime_handle.clone(),
    );
    let desktop: Arc<dyn Desktop> = Arc::new(NoopDesktop);
    let result = Application::new()
        .window(WindowOptions {
            title: "lobocode".into(),
            width: 340.0,
            height: 420.0,
            resizable: false,
            ..Default::default()
        })
        .run(move |cx| {
            #[cfg(debug_assertions)]
            let host = {
                let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui").join(ENTRY);
                ScriptHost::new(&cx.ui.runtime, path)
            };
            #[cfg(not(debug_assertions))]
            let host = ScriptHost::bundled(&cx.ui.runtime, &UI, ENTRY);

            let err_controller = Arc::clone(&core.controller);
            host.on_error(move |message| {
                let scrubbed = err_controller.scrub(message);
                eprintln!("lobocode: script: {scrubbed}");
                #[cfg(not(debug_assertions))]
                err_controller.record_host_event("script_error", message);
            });

            register(
                &host,
                Ctx::new(
                    &core,
                    Arc::clone(&desktop),
                    runtime_handle.clone(),
                    Some(cx.window.clone()),
                    Some(cx.windows.clone()),
                ),
            );
            if let Err(e) = host.reload() {
                eprintln!(
                    "lobocode: reload: {}",
                    core.controller.scrub(&e.to_string())
                );
            }
            #[cfg(debug_assertions)]
            cx.tasks
                .spawn(host.watch(std::time::Duration::from_millis(250)));
            mount(&host, cx);
        });
    runtime.shutdown_background();
    if let Err(e) = result {
        eprintln!("lobocode: app: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobo_core::clock::SystemClock;

    #[tokio::test(flavor = "multi_thread")]
    async fn record_host_event_scrubs_post_startup_secret() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.env");
        std::fs::write(&config_path, "").expect("write empty config");
        let backend = Arc::new(CoreBackend::new(config_path.clone()).expect("backend"));
        let controller = Controller::new(
            backend,
            Arc::new(Silent),
            Arc::new(SystemClock),
            Prefs::default(),
            None,
            tokio::runtime::Handle::current(),
            Arc::new(|_| {}),
        );

        let key = "unprefixed_vast_synthetic_secret_9876543210";
        std::fs::write(&config_path, format!("VASTAI_API_KEY={key}\n"))
            .expect("write vastai secret");
        controller.load_config().await;

        let scrubbed = controller.scrub(&format!("boom {key}"));
        assert!(
            !scrubbed.contains(key),
            "expected scrubbed text to omit raw secret, got {scrubbed:?}"
        );

        controller.record_host_event("script_error", &format!("boom {key}"));
        let log_path = controller.log_path().expect("log path");
        let log_text = std::fs::read_to_string(&log_path).expect("read app.jsonl");
        assert!(
            log_text.contains("\"script_error\""),
            "expected script_error event in log"
        );
        assert!(
            !log_text.contains(key),
            "expected app.jsonl to omit raw secret"
        );
    }
}
