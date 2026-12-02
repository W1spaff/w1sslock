#![recursion_limit = "512"]
#![allow(dead_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! W1ssLock — native macOS app (Rust + Tauri 2). Virtual money only: this program never places real orders.
//! The window shows the existing web interface from public/, served through the app's own w1ss:// address, so the
//! interface's fetch('/api/…') calls reach the Rust backend directly — no local server, no terminal.
mod analyzer;
mod api;
mod app;
mod auth;
mod broker;
mod feed;
mod finance;
mod i18n;
mod importer;
mod keychain;
mod learnlog;
mod ledger;
mod llm;
mod market;
mod monobank;
mod news;
mod notifier;
#[cfg(test)]
mod port_tests;
mod reader;
mod research;
mod shadow;
mod store;
mod strategies;
mod terminal;
#[cfg(test)]
mod testkit;
mod tls;
mod trader;
mod translator;
mod util;
mod verifier;

use api::{Api, Req};
use std::path::PathBuf;
use tauri::http::Response;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use util::*;

const START_URL: &str = "w1ss://localhost/";

fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("W1SS_DATA_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/com.w1sslock.app")
}

/// Runs before every page: keeps the interface language, opens web links in the default browser and saves CSV
/// exports to Downloads (a desktop window has no browser tabs or download bar).
fn init_script(lang: &str) -> String {
    format!(
        r#"(function () {{
  try {{ if (!localStorage.getItem('newslab-lang')) localStorage.setItem('newslab-lang', '{lang}'); }} catch (e) {{}}
  var post = function (url, data) {{
    return fetch(url, {{ method: 'POST', headers: {{ 'Content-Type': 'application/json' }}, body: JSON.stringify(data) }}).then(function (r) {{ return r.json(); }});
  }};
  var external = function (u) {{ return /^https?:\/\//i.test(u || ''); }};
  document.addEventListener('click', function (e) {{
    var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    if (!a) return;
    var href = a.getAttribute('href') || '';
    if (/^\/api\/export\//.test(href)) {{
      e.preventDefault();
      post('/api/download', {{ path: href }}).then(function (j) {{ if (j.error) alert(j.error); }});
      return;
    }}
    if (external(href)) {{ e.preventDefault(); post('/api/open-external', {{ url: a.href }}); }}
  }}, true);
  var open = window.open;
  window.open = function (u) {{
    if (external(u)) {{ post('/api/open-external', {{ url: u }}); return null; }}
    return open.apply(window, arguments);
  }};
}})();"#
    )
}

fn to_req(r: &tauri::http::Request<Vec<u8>>) -> Req {
    let uri = r.uri();
    let path = uri.path();
    Req {
        method: r.method().as_str().to_uppercase(),
        path: if path.is_empty() { "/".into() } else { urlencoding::decode(path).map(|p| p.into_owned()).unwrap_or_else(|_| path.to_string()) },
        query: api::parse_query(uri.query().unwrap_or("")),
        body: r.body().clone(),
        local: true, // the app's own window is always "this Mac"
        ip: "127.0.0.1".into(),
        agent: "W1ssLock app".into(),
        cookie: None,
    }
}

fn show_main(app: &tauri::AppHandle, path: Option<&str>) {
    if let Some(w) = app.get_webview_window("main") {
        if let Some(p) = path {
            if let Ok(u) = format!("w1ss://localhost{p}").parse() {
                let _ = w.navigate(u);
            }
        }
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn main() {
    let dir = data_dir();
    // bank transactions, keys and logs live here: only this user may open the folder
    make_private_dir(&dir);
    set_log_file(dir.join("w1sslock.log"));
    let core = app::App::new(dir.clone());
    let cfg = core.store.config();
    let lang = if cfg.s("language") == "en" { "en" } else { "ru" };
    i18n::set_language(lang);
    let api = Api::new(core.clone());
    core.start_workers();
    if cfg.b("lan_access") && core.auth.password_set() {
        if let Err(e) = api.start_lan() {
            log(tr!("Ошибка цикла: {e}", e = e));
        }
    }
    // developer check only, debug builds only: W1SS_DEBUG_HTTP=4610 serves the same handler on http://127.0.0.1:4610
    // (never on the network). Like the phone server it treats nobody as "this Mac", so it needs a login.
    #[cfg(debug_assertions)]
    if let Ok(port) = std::env::var("W1SS_DEBUG_HTTP").map(|p| p.parse::<u16>().unwrap_or(4610)) {
        if let Ok(server) = tiny_http::Server::http(("127.0.0.1", port)) {
            let api = api.clone();
            std::thread::spawn(move || {
                for rq in server.incoming_requests() {
                    let api = api.clone();
                    std::thread::spawn(move || api.serve_lan(rq));
                }
            });
        }
    }
    // keep the Mac from idle-sleeping while the app runs (news, AI and paper trades keep working); ends with the app
    let _ = std::process::Command::new("/usr/bin/caffeinate").args(["-i", "-w", &std::process::id().to_string()]).spawn();
    log(tr!("W1ssLock запущен → {url}  (только виртуальные деньги)", url = START_URL));

    let proto_api = api.clone();
    let save_core = core.clone();
    let app = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("w1ss", move |_ctx, request, responder| {
            let api = proto_api.clone();
            std::thread::spawn(move || {
                let r = api.handle(&to_req(&request));
                let mut b = Response::builder().status(r.status).header("Content-Type", r.content_type);
                for (k, v) in r.headers {
                    b = b.header(k, v);
                }
                responder.respond(b.body(r.body).unwrap_or_else(|_| Response::new(b"error".to_vec())));
            });
        })
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::CustomProtocol(START_URL.parse()?))
                .title("W1ssLock")
                .inner_size(1440.0, 920.0)
                .min_inner_size(900.0, 600.0)
                .initialization_script(init_script(lang))
                .build()?;
            let open = MenuItem::with_id(app, "open", tr!("Открыть W1ssLock"), true, None::<&str>)?;
            let trade = MenuItem::with_id(app, "trade", tr!("Демо-терминал"), true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", tr!("Выйти из W1ssLock"), true, Some("CmdOrCtrl+Q"))?;
            let menu = Menu::with_items(app, &[&open, &trade, &PredefinedMenuItem::separator(app)?, &quit])?;
            let mut tray = TrayIconBuilder::with_id("main").menu(&menu).show_menu_on_left_click(true).tooltip("W1ssLock");
            if let Some(icon) = app.default_window_icon().cloned() {
                tray = tray.icon(icon);
            }
            tray.on_menu_event(|app, e| match e.id().as_ref() {
                "open" => show_main(app, None),
                "trade" => show_main(app, Some("/trade")),
                "quit" => app.exit(0),
                _ => {}
            })
            .build(app)?;
            Ok(())
        })
        .on_window_event(|w, e| {
            // closing the window keeps the app (news, AI, paper trading) running in the menu bar
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("W1ssLock could not start");

    app.run(move |handle, event| match event {
        RunEvent::Reopen { .. } => show_main(handle, None),
        RunEvent::ExitRequested { .. } | RunEvent::Exit => {
            save_core.store.with(|s| s["clean_exit"] = serde_json::json!(true));
            save_core.store.save_if_dirty();
            save_core.feed.save_ticks();
        }
        _ => {}
    });
}
