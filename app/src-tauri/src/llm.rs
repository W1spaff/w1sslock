//! Which AI analyses news and transactions:
//!   local  - free open model on this Mac through Ollama (http://127.0.0.1:11434)
//!   claude - Claude API (paid, needs a key)
//!   rules  - no AI, keyword rules only
use crate::store::Store;
use crate::tr;
use crate::util::*;
use serde_json::{json, Value};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

pub const OLLAMA: &str = "http://127.0.0.1:11434";

struct LocalState {
    checked: Option<Instant>,
    ok: bool,
    error: Option<String>,
}
static LOCAL: LazyLock<Mutex<LocalState>> = LazyLock::new(|| Mutex::new(LocalState { checked: None, ok: false, error: None }));

/// Tests replace the AI with a fake answering function
pub type FakeAsk = fn(&str, &str) -> Result<String, String>;
static FAKE: Mutex<Option<FakeAsk>> = Mutex::new(None);
pub fn set_fake(f: Option<FakeAsk>) {
    *FAKE.lock().unwrap() = f;
}

pub fn engine(store: &Store) -> String {
    store.config().s("ai_engine")
}

pub fn is_local(store: &Store) -> bool {
    engine(store) == "local"
}

pub fn available(store: &Store) -> bool {
    if FAKE.lock().unwrap().is_some() {
        return true;
    }
    match engine(store).as_str() {
        "claude" => claude_configured(store) && claude_budget_ok(store),
        "local" => local_ready(store),
        _ => false,
    }
}

pub fn local_ready(store: &Store) -> bool {
    let mut st = LOCAL.lock().unwrap();
    if st.checked.map(|t| t.elapsed().as_secs() > 60).unwrap_or(true) {
        st.checked = Some(Instant::now());
        let (code, d) = get_json(&format!("{OLLAMA}/api/tags"), &[]);
        let names: Vec<String> = if code == 200 { d.arr("models").iter().map(|m| m.s("name")).collect() } else { vec![] };
        let model = store.config().s("local_model");
        st.ok = names.iter().any(|n| *n == model || *n == format!("{model}:latest"));
        st.error = if code != 200 {
            Some(tr!("Ollama не запущена"))
        } else if !st.ok {
            Some(tr!("Модель {m} ещё не скачана", m = model))
        } else {
            None
        };
        // the local model works the GPU hard: on a low battery pause it and use the simple rules
        if let Some((pct, charging)) = battery() {
            let min = store.config().i("ai_min_battery");
            if st.ok && !charging && pct < min {
                st.ok = false;
                st.error = Some(tr!("Батарея {p}% — анализ ИИ на паузе до {m}% или зарядки", p = pct, m = min));
            }
        }
    }
    st.ok
}

pub fn local_error() -> Option<String> {
    LOCAL.lock().unwrap().error.clone()
}

/// (percent, charging) or None on a Mac without a battery
pub fn battery() -> Option<(i64, bool)> {
    let out = std::process::Command::new("pmset").args(["-g", "batt"]).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).to_string();
    let pct: i64 = regex::Regex::new(r"(\d+)%").ok()?.captures(&s)?.get(1)?.as_str().parse().ok()?;
    Some((pct, s.contains("'AC Power'")))
}

/// Returns the answer text (JSON text when a schema is given)
pub fn ask(store: &Store, system: &str, user: &str, schema: Option<&Value>, effort: &str, max_tokens: u64) -> Result<String, String> {
    if let Some(f) = *FAKE.lock().unwrap() {
        return f(system, user);
    }
    if engine(store) == "claude" {
        return claude_ask(store, system, user, schema, effort, max_tokens);
    }
    if !is_local(store) {
        return Err(tr!("Анализ ИИ выключен (Настройки)"));
    }
    let mut body = json!({
        "model": store.config().s("local_model"), "stream": false,
        "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
        "options": { "temperature": 0.2, "num_ctx": if schema.is_some() { 6144 } else { 16384 }, "num_predict": max_tokens.min(4096) }
    });
    if let Some(s) = schema {
        body["format"] = s.clone(); // Ollama constrains the output to this JSON schema
    }
    let started = Instant::now();
    let r = http("POST", &format!("{OLLAMA}/api/chat"), &[("Content-Type", "application/json".into())], Some(body.to_string()), 600)?;
    let res = r.json().unwrap_or(Value::Null);
    if r.code != 200 {
        let e = res.s("error");
        return Err(if e.is_empty() { tr!("Ollama не отвечает") } else { e });
    }
    let content = res.pointer("/message/content").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if content.trim().is_empty() {
        return Err(tr!("Пустой ответ локальной модели"));
    }
    let secs = started.elapsed().as_secs_f64();
    store.with(|s| {
        let u = obj_mut(s, "local_usage");
        let calls = u.get("calls").map(num).unwrap_or(0.0) + 1.0;
        let total = u.get("seconds").map(num).unwrap_or(0.0) + secs;
        u.insert("calls".into(), json!(calls as i64));
        u.insert("seconds".into(), fnum(round(total, 1)));
    });
    store.status("ai", json!({ "ok": true, "engine": "local" }));
    Ok(content)
}

// ---------------------------------------------------------------- Claude Messages API
fn prices(model: &str) -> (f64, f64) {
    match model {
        "claude-sonnet-5-5" => (2.0, 10.0),
        "claude-haiku-5-5" => (0.10, 0.50),
        _ => (4.0, 20.0),
    }
}

pub fn claude_configured(store: &Store) -> bool {
    !store.config().s("anthropic_key").is_empty()
}

pub fn claude_budget_ok(store: &Store) -> bool {
    let limit = store.config().i("max_claude_calls_per_hour") as usize;
    store.read(|s| {
        s.pointer("/claude_usage/recent_calls")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter(|t| minutes_since(t.as_str().unwrap_or("")) < 60.0).count())
            .unwrap_or(0)
    }) < limit
}

pub fn claude_ask(store: &Store, system: &str, user: &str, schema: Option<&Value>, effort: &str, max_tokens: u64) -> Result<String, String> {
    let cfg = store.config();
    if cfg.s("anthropic_key").is_empty() {
        return Err(tr!("Нет ключа Claude API (Настройки)"));
    }
    if !claude_budget_ok(store) {
        return Err(tr!("Достигнут лимит вызовов Claude в час (Настройки)"));
    }
    let mut output = json!({ "effort": effort });
    if let Some(s) = schema {
        output["format"] = json!({ "type": "json_schema", "schema": s });
    }
    let body = json!({ "model": cfg.s("claude_model"), "max_tokens": max_tokens, "fallbacks": "default", "system": system,
                       "output_config": output, "messages": [{ "role": "user", "content": user }] });
    let r = http(
        "POST",
        "https://api.anthropic.com/v1/messages",
        &[
            ("Content-Type", "application/json".into()),
            ("x-api-key", cfg.s("anthropic_key")),
            ("anthropic-version", "2026-10-21".into()),
            ("anthropic-beta", "server-side-fallback-2026-07-01".into()),
        ],
        Some(body.to_string()),
        180,
    )?;
    let res = r.json().unwrap_or(Value::Null);
    if r.code != 200 {
        let m = res.pointer("/error/message").and_then(|v| v.as_str()).map(String::from);
        return Err(m.unwrap_or(format!("Claude API: HTTP {}", r.code)));
    }
    track(store, &res, &cfg);
    match res.s("stop_reason").as_str() {
        "refusal" => return Err(tr!("Claude отказался отвечать на этот запрос")),
        "max_tokens" => return Err(tr!("Ответ Claude обрезан (max_tokens)")),
        _ => {}
    }
    let text = res.arr("content").iter().rev().find(|b| b.s("type") == "text").map(|b| b.s("text"));
    let Some(text) = text else { return Err(tr!("Пустой ответ Claude")) };
    store.status("claude", json!({ "ok": true, "model": res.s("model") }));
    Ok(text)
}

fn track(store: &Store, res: &Value, cfg: &Value) {
    let u = res.get("usage").cloned().unwrap_or(Value::Null);
    let inp = u.i("input_tokens") + u.i("cache_creation_input_tokens") + u.i("cache_read_input_tokens");
    let out = u.i("output_tokens");
    let (pin, pout) = prices(&cfg.s("claude_model"));
    store.with(|s| {
        let cu = obj_mut(s, "claude_usage");
        let g = |k: &str| cu.get(k).map(num).unwrap_or(0.0);
        let (calls, it, ot, cost) = (g("calls") + 1.0, g("input_tokens") + inp as f64, g("output_tokens") + out as f64, g("cost_usd"));
        cu.insert("calls".into(), json!(calls as i64));
        cu.insert("input_tokens".into(), json!(it as i64));
        cu.insert("output_tokens".into(), json!(ot as i64));
        cu.insert("cost_usd".into(), fnum(round(cost + inp as f64 / 1e6 * pin + out as f64 / 1e6 * pout, 4)));
        let mut recent: Vec<Value> = cu.get("recent_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        recent.push(json!(iso()));
        recent.retain(|t| minutes_since(t.as_str().unwrap_or("")) < 60.0);
        cu.insert("recent_calls".into(), Value::Array(recent));
    });
}
