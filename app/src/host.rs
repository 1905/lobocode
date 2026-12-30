use crate::{
    backend::{Backend, CoreBackend, Result},
    commands::{self, Desktop},
    controller::Controller,
    macos,
    notify::Notifier,
    prefs::Prefs,
    protocol::{self, Mode, Model, VIEW_SOCKET},
    types::AppError,
};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    path::PathBuf,
    process::ExitCode,
    rc::Rc,
    sync::Arc,
};
use tokio::sync::watch;
use zgx::{input::Key, theme::Appearance};
use zgx_desktop::{
    APPLICATION_MENU, AppMenu, AppMenuEntry, Application, ApplicationEvent, MenuAccelerator,
    StandardItem, WindowContext, WindowFactory, WindowHandle, WindowOptions,
};
use zgx_script::{Command, Message, ScriptHost, Socket, SocketRequest, Value};

const ENTRY: &str = "app.luau";
const MENU_CLOSE_WINDOW: &str = "lobo:close-window";

#[cfg(not(debug_assertions))]
static UI: zgx_script::Bundle = zgx_script::include_bundle!("app");

fn window_title(mode: Mode) -> &'static str {
    match mode {
        Mode::Panel => "lobocode",
        Mode::Settings => "lobocode · config",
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
    controller: Arc<Controller>,
    desktop: Arc<dyn Desktop>,
    hub: Arc<ViewHub>,
    runtime: tokio::runtime::Handle,
    window: Option<WindowHandle>,
    windows: Option<WindowFactory>,
    visible: Cell<bool>,
    minimized: Cell<bool>,
    size: Cell<Option<(f64, f64)>>,
}

impl Ctx {
    pub fn new(
        core: &Core,
        desktop: Arc<dyn Desktop>,
        runtime: tokio::runtime::Handle,
        window: Option<WindowHandle>,
        windows: Option<WindowFactory>,
    ) -> Rc<Ctx> {
        Rc::new(Ctx {
            controller: Arc::clone(&core.controller),
            desktop,
            hub: Arc::clone(&core.hub),
            runtime,
            window,
            windows,
            visible: Cell::new(true),
            minimized: Cell::new(false),
            size: Cell::new(None),
        })
    }

    pub fn last_fit_size(&self) -> Option<(f64, f64)> {
        self.size.get()
    }

    fn is_visible(&self) -> bool {
        self.visible.get() && !self.minimized.get() && !macos::window_is_miniaturized()
    }

    fn show(&self) {
        if let Some(window) = self.window.as_ref() {
            window.set_visible(true);
            window.set_minimized(false);
            macos::activate_app();
            window.request_focus();
        }
        self.visible.set(true);
        self.minimized.set(false);
        let mode = self.hub.current().nav.mode;
        self.controller.panel_shown(mode == Mode::Panel);
    }

    fn hide(&self) {
        if let Some(window) = self.window.as_ref() {
            window.set_visible(false);
        }
        self.visible.set(false);
        self.controller.panel_shown(false);
    }

    fn set_minimized_state(&self, minimized: bool) {
        self.minimized.set(minimized);
        self.controller.panel_shown(
            self.visible.get() && !minimized && self.hub.current().nav.mode == Mode::Panel,
        );
    }

    fn open_settings(&self) {
        self.hub.update(|m| {
            m.nav.mode = Mode::Settings;
            m.notice = None;
        });
        if let Some(window) = self.window.as_ref() {
            window.set_title(window_title(Mode::Settings));
        }
        self.show();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuitOrigin {
    Script,
    Native,
}

fn arg_json(action: &str, arg: &Value) -> Result<serde_json::Value> {
    serde_json::from_str(&arg.to_json()).map_err(|_| protocol::invalid(action))
}

fn script_value(v: &serde_json::Value) -> std::result::Result<Value, String> {
    Value::from_json(&v.to_string()).ok_or_else(|| "lobocode: invalid JSON value".to_string())
}

async fn run_on<T, F>(runtime: &tokio::runtime::Handle, fut: F) -> Result<T>
where
    T: Send + 'static,
    F: Future<Output = Result<T>> + Send + 'static,
{
    match runtime.spawn(fut).await {
        Ok(result) => result,
        Err(e) => Err(AppError {
            kind: "app".into(),
            message: e.to_string(),
        }),
    }
}

async fn run_blocking<T, F>(runtime: &tokio::runtime::Handle, f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    match runtime.spawn_blocking(f).await {
        Ok(result) => result,
        Err(_) => Err(AppError {
            kind: "app".into(),
            message: "lobocode: host worker failed".into(),
        }),
    }
}

async fn request_quit(ctx: Rc<Ctx>, origin: QuitOrigin) -> Result<()> {
    let controller = Arc::clone(&ctx.controller);
    let result = run_on(
        &ctx.runtime,
        async move { commands::quit(&controller).await },
    )
    .await;
    match &result {
        Ok(()) => {
            macos::approve_quit();
            if let Some(windows) = ctx.windows.as_ref() {
                windows.quit();
            }
        }
        Err(err) => {
            if origin == QuitOrigin::Native {
                let notice = format!("Quit failed: {}", err.message);
                ctx.hub.update(|m| m.notice = Some(notice));
                ctx.show();
            }
        }
    }
    result
}

pub fn register(host: &ScriptHost, ctx: Rc<Ctx>) {
    let hub = Arc::clone(&ctx.hub);
    host.socket_connector(move |request, socket| send_view(hub.subscribe(), request, socket));

    {
        let c = Arc::clone(&ctx.controller);
        let rt = ctx.runtime.clone();
        host.async_action("start", move |_| {
            let submitted = commands::submit_start(&c);
            let rt = rt.clone();
            async move {
                let result = match submitted {
                    Ok(reply) => run_on(&rt, commands::start(reply)).await,
                    Err(err) => Err(err),
                };
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        host.action("stop", move |_| commands::stop(&c));
    }

    {
        let c = Arc::clone(&ctx.controller);
        host.action("dismiss", move |_| commands::dismiss(&c));
    }

    {
        let c = Arc::clone(&ctx.controller);
        let rt = ctx.runtime.clone();
        host.async_action("set_provider", move |arg| {
            let c = Arc::clone(&c);
            let rt = rt.clone();
            async move {
                let result = match arg_json("set_provider", &arg)
                    .and_then(|v| protocol::decode_string("set_provider", &v))
                {
                    Ok(provider) => {
                        run_on(&rt, async move { commands::set_provider(&c, provider) }).await
                    }
                    Err(err) => Err(err),
                };
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Rc::clone(&ctx);
        host.action("navigate", move |arg| {
            let Ok(json) = arg_json("navigate", &arg) else {
                return;
            };
            let current = c.hub.current().nav;
            if let Ok(navigated) = protocol::apply_navigate(current, &json) {
                c.hub.update(|m| {
                    m.nav = navigated.nav;
                    m.notice = None;
                });
                if navigated.nav.mode != current.mode {
                    if let Some(window) = c.window.as_ref() {
                        window.set_title(window_title(navigated.nav.mode));
                    }
                    if c.is_visible() {
                        c.controller.panel_shown(navigated.nav.mode == Mode::Panel);
                    }
                }
            }
        });
    }

    {
        let c = Rc::clone(&ctx);
        host.action("fit", move |arg| {
            let Ok((w, h)) = protocol::decode_fit_value(&arg) else {
                return;
            };
            let mode = c.hub.current().nav.mode;
            let next = protocol::fit_size(mode, w, h);
            if c.size.get() != Some(next) {
                c.size.set(Some(next));
                if let Some(window) = c.window.as_ref() {
                    window.set_inner_size(next.0, next.1);
                }
            }
        });
    }

    {
        let c = Rc::clone(&ctx);
        host.async_action("quit", move |_| {
            let c = Rc::clone(&c);
            async move {
                let result = request_quit(c, QuitOrigin::Script).await;
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let rt = ctx.runtime.clone();
        host.async_action("config_show", move |_| {
            let c = Arc::clone(&c);
            let rt = rt.clone();
            async move {
                let result = run_on(&rt, async move { commands::config_show(&c).await }).await;
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let rt = ctx.runtime.clone();
        host.async_action("config_save", move |arg| {
            let c = Arc::clone(&c);
            let rt = rt.clone();
            async move {
                let result = match arg_json("config_save", &arg)
                    .and_then(|v| protocol::decode_set("config_save", &v))
                {
                    Ok(set) => {
                        run_on(&rt, async move { commands::config_save(&c, set).await }).await
                    }
                    Err(err) => Err(err),
                };
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        host.async_action("gen_api_key", move |_| async move {
            let result: Result<String> = Ok(commands::gen_api_key());
            script_value(&protocol::envelope(&result))
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let d = Arc::clone(&ctx.desktop);
        let rt = ctx.runtime.clone();
        host.async_action("copy_api_key", move |_| {
            let c = Arc::clone(&c);
            let d = Arc::clone(&d);
            let rt = rt.clone();
            async move {
                let result = run_on(
                    &rt,
                    async move { commands::copy_api_key(&c, d.as_ref()).await },
                )
                .await;
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let d = Arc::clone(&ctx.desktop);
        let rt = ctx.runtime.clone();
        host.async_action("copy_endpoint", move |_| {
            let c = Arc::clone(&c);
            let d = Arc::clone(&d);
            let rt = rt.clone();
            async move {
                let result =
                    run_on(&rt, async move { commands::copy_endpoint(&c, d.as_ref()) }).await;
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let d = Arc::clone(&ctx.desktop);
        let rt = ctx.runtime.clone();
        host.async_action("reveal_config", move |_| {
            let c = Arc::clone(&c);
            let d = Arc::clone(&d);
            let rt = rt.clone();
            async move {
                let result =
                    run_on(&rt, async move { commands::reveal_config(&c, d.as_ref()) }).await;
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let d = Arc::clone(&ctx.desktop);
        let rt = ctx.runtime.clone();
        host.async_action("open_config", move |_| {
            let c = Arc::clone(&c);
            let d = Arc::clone(&d);
            let rt = rt.clone();
            async move {
                let result =
                    run_on(&rt, async move { commands::open_config(&c, d.as_ref()) }).await;
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let d = Arc::clone(&ctx.desktop);
        let rt = ctx.runtime.clone();
        host.async_action("open_logs", move |_| {
            let c = Arc::clone(&c);
            let d = Arc::clone(&d);
            let rt = rt.clone();
            async move {
                let result = run_on(&rt, async move { commands::open_logs(&c, d.as_ref()) }).await;
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let rt = ctx.runtime.clone();
        host.async_action("opencode_info", move |arg| {
            let c = Arc::clone(&c);
            let rt = rt.clone();
            async move {
                let result = match arg_json("opencode_info", &arg)
                    .and_then(|v| protocol::decode_opt_string("opencode_info", &v))
                {
                    Ok(path) => run_blocking(&rt, move || commands::opencode_info(&c, path)).await,
                    Err(err) => Err(err),
                };
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let rt = ctx.runtime.clone();
        host.async_action("check_opencode_config", move |arg| {
            let rt = rt.clone();
            async move {
                let result = match arg_json("check_opencode_config", &arg)
                    .and_then(|v| protocol::decode_string("check_opencode_config", &v))
                {
                    Ok(path) => {
                        run_blocking(&rt, move || commands::check_opencode_config(path)).await
                    }
                    Err(err) => Err(err),
                };
                script_value(&protocol::envelope(&result))
            }
        });
    }

    {
        let c = Arc::clone(&ctx.controller);
        let rt = ctx.runtime.clone();
        host.async_action("configure_opencode", move |arg| {
            let c = Arc::clone(&c);
            let rt = rt.clone();
            async move {
                let result = match arg_json("configure_opencode", &arg)
                    .and_then(|v| protocol::decode_configure(&v))
                {
                    Ok(cfg) => {
                        run_on(&rt, async move {
                            commands::configure_opencode(&c, cfg.path, cfg.make_default).await
                        })
                        .await
                    }
                    Err(err) => Err(err),
                };
                script_value(&protocol::envelope(&result))
            }
        });
    }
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

fn build_menus(commands: &[Command]) -> Vec<AppMenu> {
    let script_menus = zgx_run::menus(commands);
    let mut app_entries = Vec::new();
    let mut file_entries = Vec::new();
    let mut extra_menus = Vec::new();

    for menu in script_menus {
        if menu.label == APPLICATION_MENU {
            app_entries.extend(menu.entries);
        } else if menu.label == "File" {
            file_entries.extend(menu.entries);
        } else {
            extra_menus.push(menu);
        }
    }

    if !file_entries.is_empty() {
        file_entries.push(AppMenuEntry::Separator);
    }
    file_entries.push(
        AppMenuEntry::item("Close Window", MENU_CLOSE_WINDOW)
            .accelerator(MenuAccelerator::primary(Key::Character("w".into()))),
    );

    let mut menus = vec![
        AppMenu::new(APPLICATION_MENU, app_entries),
        AppMenu::new("File", file_entries),
        AppMenu::new(
            "Edit",
            [
                AppMenuEntry::Standard(StandardItem::Undo),
                AppMenuEntry::Standard(StandardItem::Redo),
                AppMenuEntry::Separator,
                AppMenuEntry::Standard(StandardItem::Cut),
                AppMenuEntry::Standard(StandardItem::Copy),
                AppMenuEntry::Standard(StandardItem::Paste),
                AppMenuEntry::Standard(StandardItem::SelectAll),
            ],
        ),
    ];
    menus.extend(extra_menus);
    menus
}

fn serve_commands(
    host: &ScriptHost,
    ctx: Rc<Ctx>,
    cx: &mut WindowContext,
) -> zgx::reactive::Effect {
    let (commands, reserved) = (host.commands(), host.reserved_keys());
    let windows = cx.windows.clone();
    let follow = cx.ui.runtime.effect(move || {
        let menus = build_menus(&commands.get());
        if let Err(error) = windows.set_menus(menus) {
            eprintln!("lobocode: menus: {error}");
        }
        let keys = reserved
            .get()
            .iter()
            .filter_map(|key| zgx_run::accelerator(key))
            .collect();
        if let Err(error) = windows.set_reserved_shortcuts(keys) {
            eprintln!("lobocode: reserved shortcuts: {error}");
        }
    });
    let (run, window) = (host.clone(), cx.window.clone());
    cx.on_menu_action(move |action| {
        if action.0 == MENU_CLOSE_WINDOW {
            window.request_close();
        } else if action.0 == "settings" {
            ctx.open_settings();
        } else {
            run.run_command(&action.0);
        }
    });
    follow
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
            let script_label = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("ui")
                .join(ENTRY)
                .display()
                .to_string();
            #[cfg(not(debug_assertions))]
            let script_label = std::path::Path::new(UI.root)
                .join(ENTRY)
                .display()
                .to_string();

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

async fn watch_menu_bar(mut rx: watch::Receiver<Arc<Model>>, bar: Rc<macos::MenuBar>) {
    loop {
        let model = rx.borrow_and_update().clone();
        bar.update(&model.panel);
        if rx.changed().await.is_err() {
            break;
        }
    }
}

pub fn run() -> ExitCode {
    let flags = protocol::launch_flags(&std::env::args().collect::<Vec<_>>());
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
        macos::Notifications::init(),
        prefs_dir(),
        runtime_handle.clone(),
    );
    if flags.settings {
        core.hub.update(|m| m.nav.mode = Mode::Settings);
    }
    let desktop: Arc<dyn Desktop> = Arc::new(macos::NativeDesktop);
    let initial_visible = !flags.background || flags.settings;
    let window_options = WindowOptions {
        title: if flags.settings {
            "lobocode · config".into()
        } else {
            "lobocode".into()
        },
        width: if flags.settings {
            protocol::SETTINGS_WIDTH
        } else {
            protocol::PANEL_WIDTH
        },
        height: 420.0,
        resizable: false,
        decorations: true,
        visible: initial_visible,
        frame_autosave: Some("lobocode".into()),
        ..Default::default()
    };

    let app = match Application::new().application_id(protocol::ZGX_APP_ID) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("lobocode: application_id: {e}");
            return ExitCode::FAILURE;
        }
    };

    let active_ctx: Rc<RefCell<Option<Rc<Ctx>>>> = Rc::new(RefCell::new(None));
    let reopen_ctx = Rc::clone(&active_ctx);

    let result = app
        .window(window_options)
        .quit_on_last_window_close(false)
        .on_application_event(move |event, _| {
            if matches!(event, ApplicationEvent::Reopen)
                && let Some(ctx) = reopen_ctx.borrow().as_ref()
            {
                ctx.show();
            }
        })
        .run(move |cx| {
            cx.window.set_theme(Some(Appearance::Dark));

            #[cfg(debug_assertions)]
            let host = {
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("ui")
                    .join(ENTRY);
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

            let ctx = Ctx::new(
                &core,
                Arc::clone(&desktop),
                runtime_handle.clone(),
                Some(cx.window.clone()),
                Some(cx.windows.clone()),
            );
            ctx.visible.set(initial_visible);
            core.controller
                .panel_shown(initial_visible && core.hub.current().nav.mode == Mode::Panel);

            *active_ctx.borrow_mut() = Some(Rc::clone(&ctx));
            let clear_ctx = Rc::clone(&active_ctx);
            cx.on_closed(move || {
                *clear_ctx.borrow_mut() = None;
            });

            let hide_ctx = Rc::clone(&ctx);
            cx.on_close_requested(move || {
                hide_ctx.hide();
                false
            });

            let (notify_tx, mut notify_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
            macos::Notifications::install_delegate(Arc::new(move || {
                let _ = notify_tx.send(());
            }));
            let notify_ctx = Rc::clone(&ctx);
            cx.tasks.spawn(async move {
                while notify_rx.recv().await.is_some() {
                    notify_ctx.show();
                }
            });

            let menu_tasks = cx.tasks.clone();
            if let Some(bar) = macos::MenuBar::install(macos::MenuActions {
                show: {
                    let c = Rc::clone(&ctx);
                    Rc::new(move || c.show())
                },
                hide: {
                    let c = Rc::clone(&ctx);
                    Rc::new(move || c.hide())
                },
                is_visible: {
                    let c = Rc::clone(&ctx);
                    Rc::new(move || c.is_visible())
                },
                settings: {
                    let c = Rc::clone(&ctx);
                    Rc::new(move || c.open_settings())
                },
                quit: {
                    let c = Rc::clone(&ctx);
                    Rc::new(move || {
                        let c = Rc::clone(&c);
                        menu_tasks.spawn(async move {
                            let _ = request_quit(c, QuitOrigin::Native).await;
                        });
                    })
                },
            })
            .map(Rc::new)
            {
                bar.update(&core.hub.current().panel);
                cx.tasks
                    .spawn(watch_menu_bar(core.hub.subscribe(), Rc::clone(&bar)));
                cx.on_closed(move || drop(bar));
            }

            let quit_tasks = cx.tasks.clone();
            let quit_ctx = Rc::clone(&ctx);
            if let Err(msg) = macos::install_terminate_hook(Rc::new(move || {
                let c = Rc::clone(&quit_ctx);
                quit_tasks.spawn(async move {
                    let _ = request_quit(c, QuitOrigin::Native).await;
                });
            })) {
                eprintln!("lobocode: terminate hook: {msg}");
                core.controller.record_host_event("quit_hook_failed", msg);
            }

            let min_ctx = Rc::clone(&ctx);
            if let Some(guard) = macos::watch_miniaturize(Rc::new(move |minimized| {
                min_ctx.set_minimized_state(minimized);
            })) {
                cx.on_closed(move || drop(guard));
            }

            register(&host, Rc::clone(&ctx));
            if let Err(e) = host.reload() {
                eprintln!(
                    "lobocode: reload: {}",
                    core.controller.scrub(&e.to_string())
                );
            }
            let menus_follow = serve_commands(&host, ctx, cx);
            cx.on_closed(move || drop(menus_follow));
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
    use crate::types::Note;
    use lobo_core::clock::SystemClock;

    struct Silent;
    impl Notifier for Silent {
        fn send(&self, _n: &Note) {}
    }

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

    struct DummyDesktop;
    impl Desktop for DummyDesktop {
        fn copy_text(&self, _text: &str) -> Result<()> {
            Ok(())
        }
        fn reveal(&self, _path: &std::path::Path) -> Result<()> {
            Ok(())
        }
        fn open(&self, _path: &std::path::Path) -> Result<()> {
            Ok(())
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn open_settings_clears_notice_and_minimized_state_updates_visibility() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.env");
        std::fs::write(&config_path, "").expect("write empty config");
        let core = start_core(
            Arc::new(CoreBackend::new(config_path).expect("backend")),
            Arc::new(Silent),
            None,
            tokio::runtime::Handle::current(),
        );
        let ctx = Ctx::new(
            &core,
            Arc::new(DummyDesktop),
            tokio::runtime::Handle::current(),
            None,
            None,
        );

        assert!(ctx.is_visible());
        ctx.set_minimized_state(true);
        assert!(!ctx.is_visible());
        ctx.set_minimized_state(false);
        assert!(ctx.is_visible());

        ctx.hide();
        assert!(!ctx.is_visible());
        core.hub.update(|m| m.notice = Some("Quit failed".into()));
        ctx.open_settings();
        let model = core.hub.current();
        assert_eq!(model.nav.mode, Mode::Settings);
        assert_eq!(model.notice, None);
        assert!(ctx.is_visible());
    }
}
