//! Request routing. One handler serves both the
//! app window (custom w1ss:// scheme — always "this Mac") and the optional HTTPS server for the phone on the home
//! network (port 4601, password + session cookie).
use crate::app::App;
use crate::auth::COOKIE;
use crate::importer::b64decode;
use crate::tls;
use crate::tr;
use crate::util::*;
use chrono::Local;
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

pub const LAN_PORT: u16 = 4601;
const MAX_BODY_SESSION: usize = 1024 * 1024;
const MAX_BODY_NO_SESSION: usize = 64 * 1024;

pub struct Req {
    pub method: String,
    pub path: String,
    pub query: Value,
    pub body: Vec<u8>,
    pub local: bool,
    pub ip: String,
    pub agent: String,
    pub cookie: Option<String>,
}

pub struct Resp {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl Resp {
    fn json(status: u16, v: &Value) -> Resp {
        Resp {
            status,
            content_type: "application/json; charset=utf-8".into(),
            body: v.to_string().into_bytes(),
            headers: vec![("Cache-Control".into(), "no-store".into())],
        }
    }
    fn ok() -> Resp {
        Resp::json(200, &json!({ "ok": true }))
    }
    fn err(status: u16, msg: &str) -> Resp {
        Resp::json(status, &json!({ "error": msg }))
    }
}

pub fn parse_query(q: &str) -> Value {
    let mut m = Map::new();
    for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
        m.insert(k.into_owned(), json!(v.into_owned()));
    }
    Value::Object(m)
}

pub fn cookie_value(header: &str, name: &str) -> Option<String> {
    header.split(';').map(|c| c.trim()).find_map(|c| c.strip_prefix(&format!("{name}=")).map(String::from))
}

macro_rules! asset {
    ($f:literal, $t:literal) => {
        (include_bytes!(concat!("../../../public/", $f)) as &[u8], $t)
    };
}

pub fn static_file(path: &str) -> Option<(&'static [u8], &'static str)> {
    Some(match path {
        "/" | "/index.html" => asset!("index.html", "text/html"),
        "/app.js" => asset!("app.js", "application/javascript"),
        "/app.css" => asset!("app.css", "text/css"),
        "/finance.js" => asset!("finance.js", "application/javascript"),
        "/market.js" => asset!("market.js", "application/javascript"),
        "/stats.js" => asset!("stats.js", "application/javascript"),
        "/i18n.js" => asset!("i18n.js", "application/javascript"),
        "/news.js" => asset!("news.js", "application/javascript"),
        "/search.js" => asset!("search.js", "application/javascript"),
        "/terminal.js" => asset!("terminal.js", "application/javascript"),
        "/trade" => asset!("mt.html", "text/html"),
        "/mt.js" => asset!("mt.js", "application/javascript"),
        "/mtchart.js" => asset!("mtchart.js", "application/javascript"),
        "/mt.css" => asset!("mt.css", "text/css"),
        "/login" => asset!("login.html", "text/html"),
        "/access.js" => asset!("access.js", "application/javascript"),
        "/books.js" => asset!("books.js", "application/javascript"),
        "/lab.js" => asset!("lab.js", "application/javascript"),
        "/strategies.js" => asset!("strategies.js", "application/javascript"),
        _ => return None,
    })
}

const PUBLIC_PATHS: &[&str] = &["/login", "/i18n.js", "/api/login", "/api/auth/state", "/w1sslock-ca.crt"];

// ---------------------------------------------------------------- the HTTPS server for the home network
#[derive(Default)]
pub struct Lan {
    server: Mutex<Option<Arc<tiny_http::Server>>>,
    error: Mutex<Option<String>>,
    cert_pem: Mutex<Option<String>>,
}

pub struct Api {
    pub app: Arc<App>,
    pub lan: Lan,
}

impl Api {
    pub fn new(app: Arc<App>) -> Arc<Api> {
        Arc::new(Api { app, lan: Lan::default() })
    }

    pub fn lan_running(&self) -> bool {
        self.lan.server.lock().unwrap().is_some()
    }

    pub fn start_lan(self: &Arc<Self>) -> Result<(), String> {
        if self.lan_running() {
            return Ok(());
        }
        let res = (|| {
            let (cert, key) = self.app.tls.ensure_cert()?;
            let cfg = tiny_http::SslConfig { certificate: cert.clone().into_bytes(), private_key: key.into_bytes() };
            let server = Arc::new(tiny_http::Server::https(("0.0.0.0", LAN_PORT), cfg).map_err(|e| e.to_string())?);
            *self.lan.cert_pem.lock().unwrap() = Some(cert);
            *self.lan.server.lock().unwrap() = Some(server.clone());
            let me = self.clone();
            std::thread::Builder::new()
                .name("lan".into())
                .spawn(move || {
                    for rq in server.incoming_requests() {
                        let me = me.clone();
                        std::thread::spawn(move || me.serve_lan(rq));
                    }
                })
                .map_err(|e| e.to_string())?;
            let urls: Vec<String> = tls::local_ips().iter().map(|ip| format!("https://{ip}:{LAN_PORT}")).collect();
            log(tr!("Доступ из домашней сети включён: {u}", u = urls.join(", ")));
            Ok(())
        })();
        *self.lan.error.lock().unwrap() = res.as_ref().err().cloned();
        res
    }

    pub fn stop_lan(&self) {
        if let Some(s) = self.lan.server.lock().unwrap().take() {
            s.unblock();
            log(tr!("Доступ из домашней сети выключен"));
        }
    }

    pub fn serve_lan(self: &Arc<Self>, mut rq: tiny_http::Request) {
        let ip = rq.remote_addr().map(|a| a.ip().to_string()).unwrap_or_default();
        let ip = ip.strip_prefix("::ffff:").map(String::from).unwrap_or(ip);
        let (path, query) = match rq.url().split_once('?') {
            Some((p, q)) => (p.to_string(), q.to_string()),
            None => (rq.url().to_string(), String::new()),
        };
        let header = |n: &str| rq.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(n)).map(|h| h.value.as_str().to_string());
        let cookie = header("Cookie").and_then(|c| cookie_value(&c, COOKIE));
        let agent = header("User-Agent").unwrap_or_default();
        // Nothing a phone sends is large (bank imports are Mac-only), and before login only the password is.
        // The limit is enforced while reading, so a chunked upload (no length header) cannot grow without bound.
        let max = if cookie.as_deref().is_some_and(|t| self.app.auth.valid(t)) { MAX_BODY_SESSION } else { MAX_BODY_NO_SESSION };
        let mut body = vec![];
        let read = std::io::Read::read_to_end(&mut std::io::Read::take(rq.as_reader(), max as u64 + 1), &mut body);
        let refuse = |status: u16, msg: &str| tiny_http::Response::from_string(msg).with_status_code(status);
        if rq.body_length().unwrap_or(0) > max || read.as_ref().is_ok_and(|n| *n > max) {
            let _ = rq.respond(refuse(413, "Too large"));
            return;
        }
        if read.is_err() {
            let _ = rq.respond(refuse(400, "Bad request")); // never act on a body that was cut off
            return;
        }
        let req = Req {
            method: rq.method().as_str().to_uppercase(),
            path,
            query: parse_query(&query),
            body,
            // Never "this Mac": the app window uses the w1ss:// scheme. A browser on the Mac reaching this
            // server through localhost must log in like a phone, so a web page there can't act as the Mac.
            local: false,
            ip,
            agent,
            cookie,
        };
        let r = self.handle(&req);
        let mut resp = tiny_http::Response::from_data(r.body).with_status_code(r.status);
        let mut hs = r.headers;
        hs.push(("Content-Type".into(), r.content_type));
        for (k, v) in hs {
            if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
                resp.add_header(h);
            }
        }
        let _ = rq.respond(resp);
    }

    // ---------------------------------------------------------------- one request
    pub fn handle(self: &Arc<Self>, req: &Req) -> Resp {
        let mut r = self.guarded(req);
        r.headers.push(("X-Frame-Options".into(), "DENY".into()));
        r.headers.push(("X-Content-Type-Options".into(), "nosniff".into()));
        r.headers.push(("Referrer-Policy".into(), "no-referrer".into()));
        r
    }

    fn guarded(self: &Arc<Self>, req: &Req) -> Resp {
        let allowed =
            req.local || PUBLIC_PATHS.contains(&req.path.as_str()) || req.cookie.as_deref().map(|t| self.app.auth.valid(t)).unwrap_or(false);
        if !allowed {
            if req.path.starts_with("/api") {
                return Resp::json(401, &json!({ "error": tr!("Нужно войти"), "login": true }));
            }
            let mut r = Resp { status: 303, content_type: "text/plain".into(), body: vec![], headers: vec![] };
            r.headers.push(("Location".into(), format!("/login?next={}", urlencoding::encode(&req.path))));
            return r;
        }
        if req.path.starts_with("/api/") {
            return match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.api(req))) {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => Resp::err(400, &e),
                Err(p) => {
                    // the details go to the log on the Mac, never to the client
                    let detail = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                    log(format!("internal error in {} {}: {detail}", req.method, req.path));
                    Resp::err(500, "internal error")
                }
            };
        }
        if req.path == "/w1sslock-ca.crt" {
            // public root certificate (no secret) to install on the phone once
            return match self.app.tls.ca_pem() {
                Ok(pem) => {
                    let der = b64decode(&pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>());
                    Resp { status: 200, content_type: "application/x-x509-ca-cert".into(), body: der, headers: vec![] }
                }
                Err(e) => Resp::err(500, &e),
            };
        }
        match static_file(&req.path) {
            Some((bytes, t)) => Resp {
                status: 200,
                content_type: format!("{t}; charset=utf-8"),
                body: bytes.to_vec(),
                headers: vec![("Cache-Control".into(), "no-cache".into())],
            },
            None => Resp { status: 404, content_type: "text/plain".into(), body: b"Not found".to_vec(), headers: vec![] },
        }
    }

    fn mac_only(&self, req: &Req) -> Result<(), String> {
        if req.local {
            Ok(())
        } else {
            Err(tr!("Это можно сделать только на самом Mac"))
        }
    }

    fn api(self: &Arc<Self>, req: &Req) -> Result<Resp, String> {
        let app = &self.app;
        let body: Value = if req.body.is_empty() { json!({}) } else { serde_json::from_slice(&req.body).map_err(|e| format!("JSON: {e}"))? };
        let q = &req.query;
        let j = |v: Value| Ok(Resp::json(200, &v));
        let csv = |name: String, text: String| {
            Ok(Resp {
                status: 200,
                content_type: "text/csv; charset=utf-8".into(),
                body: text.into_bytes(),
                headers: vec![("Content-Disposition".into(), format!("attachment; filename=\"{name}\""))],
            })
        };
        let today = Local::now().format("%Y-%m-%d").to_string();
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/api/dashboard") => j(app.dashboard()),
            ("GET", "/api/news") => j(app.news_payload()),
            ("GET", "/api/article") => j(app.reader.article(&q.s("id"))?),
            ("POST", "/api/translate") => j(app.translate_first(&body)),
            ("GET", "/api/translator") => j(app.translator_status()),
            ("GET", "/api/terminal") => j(app.terminal_payload()),
            // ---- demo trading terminal (/trade). Orders: preview → confirmed one-time ticket → execute
            ("GET", "/api/mt/symbols") => j(app.mt_symbols()),
            ("GET", "/api/mt/quotes") => j(app.mt_quotes(&q.s("symbols"), &q.s("focus"))),
            ("GET", "/api/mt/candles") => {
                let limit = q.s("limit").parse::<usize>().unwrap_or(300);
                j(app.feed.candles(&q.s("symbol"), &q.s("tf"), limit)?)
            }
            ("GET", "/api/mt/account") => j(app.broker.snapshot(None)),
            ("POST", "/api/mt/preview") => j(app.broker.preview(&body)),
            ("POST", "/api/mt/execute") => j(app.broker.execute(&body.s("ticket"))?),
            ("POST", "/api/mt/modify") => j(json!({ "ok": app.broker.modify(&body)? })),
            ("POST", "/api/mt/cancel") => j(json!({ "ok": app.broker.cancel(&body)? })),
            ("GET", "/api/mt/history") => j(app.broker.history(q)),
            ("GET", "/api/mt/messages") => j(json!(app.broker.messages(q.s("read") == "1"))),
            ("POST", "/api/mt/reset") => {
                if body.s("confirm") != "RESET" {
                    return Err(tr!("Для сброса подтвердите действие"));
                }
                app.broker.reset();
                Ok(Resp::ok())
            }
            ("GET", "/api/analytics") => j(app.analytics()),
            ("GET", "/api/ledger") => j(app.ledger_payload(q)),
            ("GET", "/api/strategies") => j(app.strategies.payload()),
            ("GET", "/api/manual-assets") => j(app.manual.list()),
            ("POST", "/api/manual-assets") => j(app.manual.add(&body)?),
            ("POST", "/api/manual-assets/delete") => {
                app.manual.delete(&body.s("id"));
                Ok(Resp::ok())
            }
            ("GET", "/api/experiments") => j(app.experiments_payload(q)),
            ("GET", "/api/library") => j(app.library_payload(q)),
            ("GET", "/api/learnlog") => j(json!(app.learnlog.list(300))),
            ("GET", "/api/export/ledger-auto.csv") => csv(format!("w1sslock-ledger-auto-{today}.csv"), app.ledger.csv("auto")),
            ("GET", "/api/export/ledger-demo.csv") => csv(format!("w1sslock-ledger-demo-{today}.csv"), app.ledger.csv("demo")),
            ("GET", "/api/alerts") => j(app.alerts_payload()),
            ("POST", "/api/alerts") => j(app.add_alert(&body)?),
            ("POST", "/api/alerts/delete") => {
                app.delete_alert(&body);
                Ok(Resp::ok())
            }
            ("GET", "/api/export/trades.csv") => csv(format!("w1sslock-trades-{today}.csv"), app.export_csv("trades")),
            ("GET", "/api/export/news.csv") => csv(format!("w1sslock-news-{today}.csv"), app.export_csv("news")),
            ("GET", "/api/search") => j(app.search(&q.s("q"), &if q.s("scope").is_empty() { "all".into() } else { q.s("scope") })),
            ("GET", "/api/learning") => j(app.learning_payload()),
            ("GET", "/api/portfolio") => j(app.portfolio_payload()),
            ("POST", "/api/portfolio") => {
                app.add_holding(&body)?;
                Ok(Resp::ok())
            }
            ("DELETE", "/api/portfolio") => {
                app.delete_holding(&body.s("id"));
                Ok(Resp::ok())
            }
            // ---- login for devices on the home network (this Mac needs no login)
            ("GET", "/api/auth/state") => {
                let logged = req.local || req.cookie.as_deref().map(|t| app.auth.valid(t)).unwrap_or(false);
                j(json!({ "local": req.local, "password_set": app.auth.password_set(), "logged_in": logged }))
            }
            ("POST", "/api/login") => {
                let token = app.auth.login(&body.s("password"), &req.ip, &req.agent)?;
                let mut r = Resp::ok();
                r.headers
                    .push(("Set-Cookie".into(), format!("{COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={}", 30 * 86_400)));
                Ok(r)
            }
            ("POST", "/api/logout") => {
                if let Some(t) = &req.cookie {
                    app.auth.logout(t);
                }
                let mut r = Resp::ok();
                r.headers.push(("Set-Cookie".into(), format!("{COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0")));
                Ok(r)
            }
            ("GET", "/api/auth/status") => {
                self.mac_only(req)?;
                let cfg = app.store.config();
                let mut urls: Vec<String> = tls::local_ips().iter().map(|ip| format!("https://{ip}:{LAN_PORT}/trade")).collect();
                urls.push(format!("https://{}.local:{LAN_PORT}/trade", tls::host_name()));
                let running = self.lan_running();
                j(json!({ "password_set": app.auth.password_set(), "lan_access": cfg["lan_access"], "running": running,
                          "error": *self.lan.error.lock().unwrap(), "port": LAN_PORT, "urls": urls,
                          "fingerprint": if running { self.lan.cert_pem.lock().unwrap().as_deref().map(tls::fingerprint_pem) } else { None },
                          "ca_fingerprint": if running { app.tls.ca_fingerprint() } else { None }, "sessions": app.auth.sessions(),
                          "root_constrained": app.tls.root_constrained() }))
            }
            ("POST", "/api/auth/password") => {
                self.mac_only(req)?;
                app.auth.set_password(&body.s("password"), &body.s("confirm"))?;
                Ok(Resp::ok())
            }
            ("POST", "/api/auth/lan") => {
                self.mac_only(req)?;
                let enable = body.b("enable");
                if enable {
                    if !app.auth.password_set() {
                        return Err(tr!("Сначала задайте пароль"));
                    }
                    self.start_lan()?;
                } else {
                    self.stop_lan();
                }
                let mut m = Map::new();
                m.insert("lan_access".into(), json!(enable));
                app.store.update_config(&m);
                Ok(Resp::ok())
            }
            ("POST", "/api/auth/revoke") => {
                self.mac_only(req)?;
                app.auth.revoke_all(); // also lifts login lockouts, so a flood of wrong passwords can't keep the phone out
                Ok(Resp::ok())
            }
            ("POST", "/api/auth/new-root") => {
                // a fresh root certificate (limited to home-network names); the phone must install it again
                self.mac_only(req)?;
                if body.s("confirm") != "NEW" {
                    return Err(tr!("Для замены сертификата подтвердите действие"));
                }
                let lan = self.lan_running();
                self.stop_lan();
                let made = app.tls.new_root();
                if let Err(e) = &made {
                    *self.lan.error.lock().unwrap() = Some(e.clone()); // shown on the Mac; the old root is kept if it survived
                }
                if lan {
                    // the old listener may need a moment to let go of the port
                    let mut res = self.start_lan();
                    for _ in 0..10 {
                        if res.is_ok() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        res = self.start_lan();
                    }
                    res?;
                }
                made?; // phone access is back on either way; now report the failure
                Ok(Resp::ok())
            }
            ("GET", "/api/settings") => j(app.settings_payload()),
            ("POST", "/api/settings") => {
                let ignored = app.save_settings(&body, req.local);
                j(json!({ "ok": true, "ignored": ignored }))
            }
            ("POST", "/api/reset") => {
                self.mac_only(req)?;
                app.store.reset_account();
                log(tr!("Виртуальный счёт сброшен пользователем"));
                Ok(Resp::ok())
            }
            ("POST", "/api/refresh") => {
                app.wake();
                Ok(Resp::ok())
            }
            ("GET", "/api/stats") => j(app.stats()),
            ("GET", "/api/notify") => j(app.notify_payload()),
            ("POST", "/api/notify/test") => j(app.notify_test(&body)?),
            ("POST", "/api/notify/telegram-chat") => {
                // it saves where Telegram notifications go: Mac-only, like the chat field in settings
                self.mac_only(req)?;
                j(app.telegram_chat()?)
            }
            ("GET", "/api/market") => j(app.market_payload()),
            ("GET", "/api/market/ticker") => j(app.ticker_payload(&q.s("t"))?),
            ("POST", "/api/market/watch") => {
                app.watch(&body)?;
                Ok(Resp::ok())
            }
            ("GET", "/api/finance") => j(app.finance_payload(&q.s("month"))),
            ("GET", "/api/finance/transactions") => j(app.transactions_payload(q)),
            ("POST", "/api/finance/category") => {
                app.set_category(&body)?;
                Ok(Resp::ok())
            }
            ("POST", "/api/finance/budget") => {
                app.set_budget(&body)?;
                Ok(Resp::ok())
            }
            ("POST", "/api/finance/account") => {
                app.update_account(&body)?;
                Ok(Resp::ok())
            }
            ("POST", "/api/finance/import/preview") => {
                self.mac_only(req)?;
                j(app.import_preview(&body)?)
            }
            ("POST", "/api/finance/import/commit") => {
                self.mac_only(req)?;
                j(app.import_commit(&body)?)
            }
            ("POST", "/api/finance/ask") => j(app.ask(&body)?),
            ("POST", "/api/finance/categorize") => j(app.categorize_now()),
            // ---- desktop app only: CSV exports are saved to ~/Downloads and shown in Finder
            ("POST", "/api/download") => {
                self.mac_only(req)?;
                let path = body.s("path");
                if !path.starts_with("/api/export/") {
                    return Err("bad path".into());
                }
                let inner = Req {
                    method: "GET".into(),
                    path: path.clone(),
                    query: json!({}),
                    body: vec![],
                    local: true,
                    ip: req.ip.clone(),
                    agent: String::new(),
                    cookie: None,
                };
                let r = self.api(&inner)?;
                if r.status != 200 {
                    return Err(String::from_utf8_lossy(&r.body).to_string());
                }
                let name = r
                    .headers
                    .iter()
                    .find(|(k, _)| k == "Content-Disposition")
                    .and_then(|(_, v)| v.split("filename=\"").nth(1))
                    .map(|n| n.trim_end_matches('"').to_string())
                    .unwrap_or_else(|| "w1sslock.csv".into());
                let dir = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads");
                let mut file = dir.join(&name);
                let mut i = 1;
                while file.exists() {
                    file = dir.join(name.replace(".csv", &format!(" ({i}).csv")));
                    i += 1;
                }
                std::fs::write(&file, &r.body).map_err(|e| e.to_string())?;
                let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(&file).spawn();
                j(json!({ "ok": true, "path": file.to_string_lossy() }))
            }
            // ---- desktop app only: open a link in the default browser (http/https only)
            ("POST", "/api/open-external") => {
                self.mac_only(req)?;
                let url = body.s("url");
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    return Err("bad url".into());
                }
                std::process::Command::new("/usr/bin/open").arg(&url).spawn().map_err(|e| e.to_string())?;
                Ok(Resp::ok())
            }
            _ => Ok(Resp::err(404, "Not found")),
        }
    }
}
