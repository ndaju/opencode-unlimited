#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
#[cfg(feature = "gui")]
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PROXY_PORT: u16 = 8787;
const UI_PORT: u16 = 8790;
const AUTOSTART_NAME: &str = "OpenCodeUnlimited";
const AUTOSTART_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

const INDEX_HTML: &str = include_str!("../../ui-dist/index.html");
const APP_JS: &str = include_str!("../../ui-dist/app.js");
const STYLE_CSS: &str = include_str!("../../ui-dist/style.css");

struct ProxyProc {
    child: Option<Child>,
    pid: Option<u32>,
}

struct AppState {
    project_dir: PathBuf,
    proxy: Mutex<ProxyProc>,
    logs: Mutex<VecDeque<String>>,
}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn find_project_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("UNLIMITED_PROJECT_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..5 {
            if let Some(d) = cur.clone() {
                if d.join("opencode-limit-proxy.mjs").exists() {
                    return d;
                }
                cur = d.parent().map(|p| p.to_path_buf());
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn home_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return PathBuf::from(profile);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home);
    }
    PathBuf::from(".")
}

fn bun_command() -> Command {
    let local = home_dir().join(".bun").join("bin").join(if cfg!(windows) { "bun.exe" } else { "bun" });
    if local.exists() {
        return Command::new(local);
    }
    if !cfg!(windows) {
        let p = PathBuf::from("/usr/local/bin/bun");
        if p.exists() {
            return Command::new(p);
        }
    }
    Command::new("bun")
}

fn push_log(state: &AppState, line: impl Into<String>) {
    let mut logs = state.logs.lock().unwrap();
    logs.push_back(line.into());
    while logs.len() > 250 {
        logs.pop_front();
    }
}

fn append_stream(state: Arc<AppState>, reader: impl std::io::Read + Send + 'static) {
    std::thread::spawn(move || {
        let reader = BufReader::new(reader);
        for line in reader.lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                push_log(&state, line);
            }
        }
    });
}

fn port_open(port: u16) -> bool {
    let addr = format!("127.0.0.1:{port}");
    let sock = addr.parse().ok();
    match sock {
        Some(sa) => TcpStream::connect_timeout(&sa, Duration::from_millis(350)).is_ok(),
        None => false,
    }
}

async fn wait_proxy_ready() {
    for _ in 0..25 {
        if port_open(PROXY_PORT) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn spawn_proxy(state: &Arc<AppState>) -> Result<Option<u32>, String> {
    let mut guard = state.proxy.lock().unwrap();
    if let Some(child) = guard.child.as_mut() {
        match child.try_wait() {
            Ok(None) => return Ok(guard.pid),
            _ => {
                guard.child = None;
                guard.pid = None;
            }
        }
    }
    if port_open(PROXY_PORT) {
        push_log(state, format!("Proxy already listening on 127.0.0.1:{PROXY_PORT}"));
        return Ok(None);
    }

    let script = state.project_dir.join("opencode-limit-proxy.mjs");
    let mut cmd = bun_command();
    cmd.arg(&script)
        .current_dir(&state.project_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hidden(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start Bun proxy: {e}"))?;
    let pid = child.id();
    if let Some(out) = child.stdout.take() {
        append_stream(state.clone(), out);
    }
    if let Some(err) = child.stderr.take() {
        append_stream(state.clone(), err);
    }
    guard.child = Some(child);
    guard.pid = Some(pid);
    push_log(state, format!("Started Bun proxy (pid {pid}) on 127.0.0.1:{PROXY_PORT}"));
    Ok(Some(pid))
}

fn stop_proxy(state: &Arc<AppState>) -> Result<(), String> {
    let mut guard = state.proxy.lock().unwrap();
    if let Some(mut child) = guard.child.take() {
        let _ = child.kill();
        let _ = child.wait();
        push_log(state, "Stopped Bun proxy");
    } else {
        push_log(state, "Proxy stop requested (no managed process)");
    }
    guard.pid = None;
    Ok(())
}

fn proxy_alive(state: &AppState) -> (bool, Option<u32>) {
    let mut guard = state.proxy.lock().unwrap();
    let mut pid = guard.pid;
    if let Some(child) = guard.child.as_mut() {
        match child.try_wait() {
            Ok(None) => {}
            _ => {
                guard.child = None;
                guard.pid = None;
                pid = None;
            }
        }
    }
    let listening = port_open(PROXY_PORT);
    (listening, pid)
}

#[cfg(target_os = "linux")]
fn linux_autostart_file() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("autostart").join("opencode-unlimited.desktop")
}

fn autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("reg");
        cmd.args(["query", AUTOSTART_KEY, "/v", AUTOSTART_NAME]);
        hidden(&mut cmd);
        cmd.output().map(|o| o.status.success()).unwrap_or(false)
    }
    #[cfg(target_os = "linux")]
    {
        linux_autostart_file().exists()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

fn set_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("reg");
        if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let exe = exe.to_string_lossy().replace('/', "\\");
            cmd.args([
                "add",
                AUTOSTART_KEY,
                "/v",
                AUTOSTART_NAME,
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{exe}\""),
                "/f",
            ]);
        } else {
            cmd.args(["delete", AUTOSTART_KEY, "/v", AUTOSTART_NAME, "/f"]);
        }
        hidden(&mut cmd);
        let out = cmd.output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
    #[cfg(target_os = "linux")]
    {
        let path = linux_autostart_file();
        if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let exe = exe.to_string_lossy();
            let body = format!(
                "[Desktop Entry]\nType=Application\nName=OpenCode Unlimited\nComment=Local OpenCode Zen proxy panel\nExec=\"{exe}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
            );
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, body).map_err(|e| e.to_string())
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())
        } else {
            Ok(())
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = enabled;
        Ok(())
    }
}

fn read_json_list(path: &PathBuf) -> Vec<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

fn write_json_list(path: &PathBuf, list: &[String]) -> Result<(), String> {
    let clean: Vec<String> = list
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let text = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct Status {
    proxy_running: bool,
    proxy_pid: Option<u32>,
    proxy_port: u16,
    ui_port: u16,
    upstream: String,
    project_dir: String,
    keys: usize,
    proxies: usize,
    autostart: bool,
    bun: bool,
}

fn status(state: &AppState) -> Status {
    let (proxy_running, proxy_pid) = proxy_alive(state);
    Status {
        proxy_running,
        proxy_pid,
        proxy_port: PROXY_PORT,
        ui_port: UI_PORT,
        upstream: "https://opencode.ai/inference/openai/v1".into(),
        project_dir: state.project_dir.to_string_lossy().to_string(),
        keys: read_json_list(&state.project_dir.join("keys.json")).len(),
        proxies: read_json_list(&state.project_dir.join("proxies.json")).len(),
        autostart: autostart_enabled(),
        bun: bun_command_available(),
    }
}

fn bun_command_available() -> bool {
    let mut c = bun_command();
    c.arg("--version");
    hidden(&mut c);
    c.output().map(|o| o.status.success()).unwrap_or(false)
}

async fn api_status(State(state): State<Arc<AppState>>) -> Json<Status> {
    Json(status(&state))
}

async fn api_logs(State(state): State<Arc<AppState>>) -> Json<Vec<String>> {
    let logs = state.logs.lock().unwrap();
    Json(logs.iter().cloned().collect())
}

async fn api_start(State(state): State<Arc<AppState>>) -> Result<Json<Status>, (StatusCode, String)> {
    spawn_proxy(&state).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    wait_proxy_ready().await;
    Ok(Json(status(&state)))
}

async fn api_stop(State(state): State<Arc<AppState>>) -> Result<Json<Status>, (StatusCode, String)> {
    stop_proxy(&state).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(status(&state)))
}

async fn api_restart(State(state): State<Arc<AppState>>) -> Result<Json<Status>, (StatusCode, String)> {
    stop_proxy(&state).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    std::thread::sleep(Duration::from_millis(350));
    spawn_proxy(&state).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    wait_proxy_ready().await;
    Ok(Json(status(&state)))
}

#[derive(Serialize, Deserialize)]
struct ConfigPayload {
    keys: Vec<String>,
    proxies: Vec<String>,
}

async fn api_get_config(State(state): State<Arc<AppState>>) -> Json<ConfigPayload> {
    Json(ConfigPayload {
        keys: read_json_list(&state.project_dir.join("keys.json")),
        proxies: read_json_list(&state.project_dir.join("proxies.json")),
    })
}

async fn api_save_config(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ConfigPayload>,
) -> Result<Json<Status>, (StatusCode, String)> {
    write_json_list(&state.project_dir.join("keys.json"), &payload.keys)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    write_json_list(&state.project_dir.join("proxies.json"), &payload.proxies)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    push_log(&state, "Saved keys.json and proxies.json");
    stop_proxy(&state).ok();
    std::thread::sleep(Duration::from_millis(350));
    spawn_proxy(&state).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    wait_proxy_ready().await;
    Ok(Json(status(&state)))
}

#[derive(Deserialize)]
struct AutostartPayload {
    enabled: bool,
}

async fn api_autostart(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<AutostartPayload>,
) -> Result<Json<Status>, (StatusCode, String)> {
    set_autostart(payload.enabled).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    push_log(
        &state,
        if payload.enabled {
            "Auto-launch at Windows sign-in enabled"
        } else {
            "Auto-launch at Windows sign-in disabled"
        },
    );
    Ok(Json(status(&state)))
}

async fn index() -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        INDEX_HTML,
    )
}

async fn app_js() -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        APP_JS,
    )
}

async fn style_css() -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLE_CSS,
    )
}

fn serve_ui(state: Arc<AppState>) {
    let app = Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/api/status", get(api_status))
        .route("/api/logs", get(api_logs))
        .route("/api/start", post(api_start))
        .route("/api/stop", post(api_stop))
        .route("/api/restart", post(api_restart))
        .route("/api/config", get(api_get_config).post(api_save_config))
        .route("/api/autostart", post(api_autostart))
        .with_state(state);

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], UI_PORT));
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(_) => return,
    };
    let _ = rt.block_on(async move {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => {
                let _ = axum::serve(listener, app).await;
            }
            Err(_) => {}
        }
    });
}

fn open_in_browser(url: &str) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", "", url]);
        hidden(&mut cmd);
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
}

/// Draws the app/tray icon: rounded gradient tile with a dark infinity mark.
#[cfg(feature = "gui")]
fn make_icon(size: u32) -> (Vec<u8>, u32, u32) {
    let f = size as f32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let radius = f * 0.22;
    let ring_r = f * 0.19;
    let stroke = f * 0.062;
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let qx = (px - f / 2.0).abs() - (f / 2.0 - radius);
            let qy = (py - f / 2.0).abs() - (f / 2.0 - radius);
            let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt()
                + qx.max(qy).min(0.0)
                - radius;
            if d > 0.6 {
                continue;
            }
            let alpha = ((0.6 - d).clamp(0.0, 1.0) * 255.0) as u8;
            let t = ((px / f) + (py / f)) * 0.5;
            let mut r = 94.0 + (129.0 - 94.0) * t;
            let mut g = 234.0 + (140.0 - 234.0) * t;
            let mut b = 212.0 + (248.0 - 212.0) * t;

            // Infinity glyph = two outlined rings side by side.
            let c1 = ((px - f * 0.31).powi(2) + (py - f * 0.5).powi(2)).sqrt() - ring_r;
            let c2 = ((px - f * 0.69).powi(2) + (py - f * 0.5).powi(2)).sqrt() - ring_r;
            if c1.abs().min(c2.abs()) < stroke {
                r = 7.0;
                g = 18.0;
                b = 28.0;
            }
            let i = ((y * size + x) * 4) as usize;
            rgba[i] = r as u8;
            rgba[i + 1] = g as u8;
            rgba[i + 2] = b as u8;
            rgba[i + 3] = alpha;
        }
    }
    (rgba, size, size)
}

#[cfg(feature = "gui")]
fn show_window(window: &tao::window::Window) {
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
}

#[cfg(feature = "gui")]
fn run_window(state: Arc<AppState>) -> bool {
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        window::WindowBuilder,
    };
    use tray_icon::{
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
        MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
    };
    use wry::WebViewBuilder;

    let event_loop = EventLoop::new();

    // Tray menu: Show window / Restart proxy / Quit.
    let show_item = MenuItem::with_id("show", "Show window", true, None);
    let restart_item = MenuItem::with_id("restart", "Restart proxy", true, None);
    let quit_item = MenuItem::with_id("quit", "Quit", true, None);
    let separator = PredefinedMenuItem::separator();
    let tray_menu = match Menu::with_items(&[&show_item, &separator, &restart_item, &quit_item]) {
        Ok(m) => m,
        Err(e) => {
            push_log(&state, format!("Tray menu error: {e}"));
            return false;
        }
    };

    let (icon_rgba, iw, ih) = make_icon(64);
    let window_icon = tao::window::Icon::from_rgba(icon_rgba.clone(), iw, ih).ok();
    let mut window_builder = WindowBuilder::new()
        .with_title("OpenCode Unlimited")
        .with_inner_size(LogicalSize::new(1180.0_f64, 860.0_f64))
        .with_min_inner_size(LogicalSize::new(720.0_f64, 560.0_f64));
    if let Some(icon) = window_icon {
        window_builder = window_builder.with_window_icon(Some(icon));
    }
    let window = match window_builder.build(&event_loop) {
        Ok(w) => w,
        Err(e) => {
            push_log(&state, format!("Window error: {e}"));
            return false;
        }
    };

    let url = format!("http://127.0.0.1:{UI_PORT}");
    let webview = match WebViewBuilder::new().with_url(&url).build(&window) {
        Ok(v) => v,
        Err(e) => {
            push_log(&state, format!("WebView error: {e}"));
            return false;
        }
    };

    let tray_icon = match tray_icon::Icon::from_rgba(icon_rgba, iw, ih) {
        Ok(icon) => {
            let mut builder = TrayIconBuilder::new()
                .with_menu(Box::new(tray_menu))
                .with_tooltip("OpenCode Unlimited")
                .with_icon(icon);
            #[cfg(windows)]
            {
                builder = builder.with_menu_on_left_click(false);
            }
            #[cfg(target_os = "linux")]
            {
                builder = builder.with_menu_on_left_click(true);
            }
            match builder.build() {
                Ok(t) => Some(t),
                Err(e) => {
                    push_log(&state, format!("Tray icon error: {e}"));
                    None
                }
            }
        }
        Err(e) => {
            push_log(&state, format!("Tray icon error: {e}"));
            None
        }
    };

    let loop_state = state.clone();
    event_loop.run(move |event, _, control_flow| {
        let mut quit = false;

        while let Ok(menu_event) = MenuEvent::receiver().try_recv() {
            match menu_event.id.0.as_str() {
                "show" => show_window(&window),
                "restart" => {
                    stop_proxy(&loop_state).ok();
                    std::thread::sleep(Duration::from_millis(350));
                    if let Err(e) = spawn_proxy(&loop_state) {
                        push_log(&loop_state, format!("Restart error: {e}"));
                    }
                }
                "quit" => {
                    stop_proxy(&loop_state).ok();
                    quit = true;
                }
                _ => {}
            }
        }

        while let Ok(tray_event) = TrayIconEvent::receiver().try_recv() {
            match tray_event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => show_window(&window),
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => show_window(&window),
                _ => {}
            }
        }

        if quit {
            *control_flow = ControlFlow::Exit;
            return;
        }

        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            // Closing the window keeps the app alive in the tray.
            window.set_visible(false);
        }

        // Keep webview / tray icon / menu item handles alive for the whole loop.
        let _ = (&webview, &tray_icon, &show_item, &restart_item, &quit_item);
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(80));
    });
}

fn main() {
    let project_dir = find_project_dir();
    let state = Arc::new(AppState {
        project_dir,
        proxy: Mutex::new(ProxyProc { child: None, pid: None }),
        logs: Mutex::new(VecDeque::new()),
    });

    push_log(&state, "Unlimited UI starting");

    if let Err(e) = spawn_proxy(&state) {
        push_log(&state, format!("Startup error: {e}"));
    }

    // Backend (Rust) serves the Bun-built UI on localhost in its own thread.
    let server_state = state.clone();
    std::thread::spawn(move || serve_ui(server_state));
    for _ in 0..40 {
        if port_open(UI_PORT) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let headless = std::env::args().any(|a| a == "--no-window" || a == "--server");
    if headless {
        if !std::env::args().any(|a| a == "--no-browser") {
            open_in_browser(&format!("http://127.0.0.1:{UI_PORT}"));
        }
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }

    // Default: native window using the OS WebView (wry + tao) and a tray icon.
    #[cfg(feature = "gui")]
    if !run_window(state.clone()) {
        open_in_browser(&format!("http://127.0.0.1:{UI_PORT}"));
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    stop_proxy(&state).ok();
}
