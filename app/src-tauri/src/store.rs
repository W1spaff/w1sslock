//! Persistent state (state.json, same format as the Ruby app) and settings (config.json without secrets;
//! API keys are kept in the macOS Keychain). Port of lib/store.rb plus data migration.
use crate::{i18n, keychain, util::*};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub const SECRET_KEYS: &[&str] = &["finnhub_key", "anthropic_key", "monobank_token", "notify_telegram_token", "notify_whatsapp_key", "twelvedata_key"];

pub fn default_config() -> Value {
    json!({
        "finnhub_key": "", "auth_hash": "", "lan_access": false, "twelvedata_key": "", "anthropic_key": "",
        "ai_engine": "local", "local_model": "qwen2.5:7b", "ai_min_battery": 30, "claude_model": "claude-opus-5-5",
        "demo_prices": false, "start_capital_eur": 10000, "monthly_target_eur": 200, "monthly_stretch_eur": 400,
        "position_size_eur": 1000, "max_open_positions": 8, "hold_minutes": 15, "take_profit_pct": 1.5, "stop_loss_pct": 1.0,
        "fee_pct_per_side": 0.10, "min_confidence": 0.6, "learning_mode": true, "max_signal_age_min": 45, "max_premove_pct": 1.5,
        "daily_loss_limit_eur": 100, "max_trades_per_day": 20, "event_pause_min": 15, "notify_econ": true,
        "corroboration_window_min": 120, "min_independent_sources": 2, "max_claude_calls_per_hour": 20, "monobank_token": "",
        "broker_url_template": "", "finance_backfill_months": 12,
        "notify_telegram_token": "", "notify_telegram_chat": "", "notify_imessage_to": "", "notify_whatsapp_phone": "",
        "notify_whatsapp_key": "", "notify_news": true, "notify_news_min_importance": 4, "notify_digest_min_importance": 3,
        "notify_trades": true, "notify_trade_min_eur": 0, "notify_trade_instant_eur": 25, "notify_morning": true,
        "notify_morning_hour": 8, "notify_daily": true, "notify_daily_hour": 23, "notify_weekly": true,
        "notify_quiet_from": -1, "notify_quiet_to": -1, "notify_max_per_hour": 10, "language": "ru"
    })
}

pub fn fresh_finance() -> Value {
    json!({ "accounts": [], "transactions": [], "rules": {}, "budgets": {}, "mono": {}, "import_mappings": {} })
}

pub fn fresh_state() -> Value {
    json!({
        "news": [], "stories": {}, "positions": [], "trades": [], "rules": {}, "holdings": [], "benchmark": null,
        "equity_log": [], "account_started": iso(),
        "claude_usage": { "calls": 0, "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "recent_calls": [] },
        "status": {}, "watchlist": ["SPY", "QQQ", "GLD", "XLE", "ITA"], "notify": {}, "finance": fresh_finance()
    })
}

pub struct Store {
    pub dir: PathBuf,
    state_path: PathBuf,
    config_path: PathBuf,
    state: Mutex<Value>,
    config: Mutex<Value>,
    secrets: Mutex<HashMap<String, String>>,
    dirty: AtomicBool,
}

fn load_json(p: &Path) -> Option<Value> {
    std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok())
}

fn merge(base: Value, over: Option<Value>) -> Value {
    let mut b = base;
    if let (Some(bo), Some(Value::Object(o))) = (b.as_object_mut(), over) {
        for (k, v) in o {
            bo.insert(k, v);
        }
    }
    b
}

impl Store {
    pub fn open(dir: PathBuf) -> Store {
        std::fs::create_dir_all(&dir).ok();
        let state_path = dir.join("state.json");
        let config_path = dir.join("config.json");
        let mut config = merge(default_config(), load_json(&config_path));
        // secrets: Keychain; any still found in the config file move there now
        let mut secrets = HashMap::new();
        let mut moved = false;
        for k in SECRET_KEYS {
            let in_file = config.s(k);
            if !in_file.is_empty() && !in_file.starts_with("••••") {
                if keychain::set(k, &in_file).is_ok() {
                    moved = true;
                }
                secrets.insert(k.to_string(), in_file);
            } else {
                secrets.insert(k.to_string(), keychain::get(k));
            }
            config[*k] = json!("");
        }
        i18n::set_language(&config.s("language"));
        let mut state = merge(fresh_state(), load_json(&state_path));
        let fin = merge(fresh_finance(), state.get("finance").cloned());
        state["finance"] = fin;
        let s = Store { dir, state_path, config_path, state: Mutex::new(state), config: Mutex::new(config), secrets: Mutex::new(secrets), dirty: AtomicBool::new(false) };
        if moved {
            s.write_config();
            log("Ключи API перенесены в Связку ключей macOS");
        }
        s
    }

    /// Settings with secrets filled in from the Keychain
    pub fn config(&self) -> Value {
        let mut c = self.config.lock().unwrap().clone();
        for (k, v) in self.secrets.lock().unwrap().iter() {
            c[k.as_str()] = json!(v);
        }
        c
    }

    pub fn update_config(&self, changes: &Map<String, Value>) {
        let defaults = default_config();
        {
            let mut cfg = self.config.lock().unwrap();
            for (k, v) in changes {
                let Some(d) = defaults.get(k) else { continue };
                let val = match d {
                    Value::Number(n) if n.is_i64() || n.is_u64() => json!(num(v) as i64),
                    Value::Number(_) => fnum(num(v)),
                    Value::Bool(_) => json!(matches!(v, Value::Bool(true)) || v.as_str() == Some("true")),
                    _ => json!(match v { Value::String(s) => s.trim().to_string(), Value::Null => String::new(), x => x.to_string() }),
                };
                if SECRET_KEYS.contains(&k.as_str()) {
                    let sv = val.as_str().unwrap_or("").to_string();
                    let _ = keychain::set(k, &sv);
                    self.secrets.lock().unwrap().insert(k.clone(), sv);
                } else {
                    cfg[k.as_str()] = val;
                }
            }
            i18n::set_language(&cfg.s("language"));
        }
        self.write_config();
    }

    fn write_config(&self) {
        let cfg = self.config.lock().unwrap().clone();
        let _ = std::fs::write(&self.config_path, serde_json::to_string_pretty(&cfg).unwrap_or_default());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.config_path, std::fs::Permissions::from_mode(0o600));
        }
    }

    /// Mutate the state (marks it for saving). Do not call other Store methods inside the closure.
    pub fn with<R>(&self, f: impl FnOnce(&mut Value) -> R) -> R {
        let mut s = self.state.lock().unwrap();
        let r = f(&mut s);
        self.dirty.store(true, Ordering::SeqCst);
        r
    }

    pub fn read<R>(&self, f: impl FnOnce(&Value) -> R) -> R {
        let s = self.state.lock().unwrap();
        f(&s)
    }

    pub fn status(&self, key: &str, value: Value) {
        let mut v = value;
        v["at"] = json!(iso());
        self.with(|s| {
            obj_mut(s, "status").insert(key.to_string(), v);
        });
    }

    pub fn save_if_dirty(&self) {
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let json = { serde_json::to_string(&*self.state.lock().unwrap()).unwrap_or_default() };
        let tmp = self.state_path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &self.state_path);
        }
    }

    pub fn reset_account(&self) {
        self.with(|s| {
            let mut fresh = fresh_state();
            for k in ["news", "stories", "holdings", "claude_usage", "finance", "watchlist", "notify", "mt", "strategies", "manual_assets", "research"] {
                if let Some(v) = s.get(k) {
                    fresh[k] = v.clone();
                }
            }
            *s = fresh;
        });
    }
}

/// First launch: copy the Ruby app's data folder (state, config, login sessions, price samples, certificates).
/// The old folder is left untouched as a backup. Returns true when something was copied.
pub fn migrate_legacy(dir: &Path) -> bool {
    if dir.join("state.json").exists() {
        return false;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let candidates = [format!("{home}/W1ssLock/data"), format!("{home}/NewsLab/data")];
    let Some(src) = candidates.iter().map(PathBuf::from).find(|p| p.join("state.json").exists()) else { return false };
    std::fs::create_dir_all(dir).ok();
    for f in ["state.json", "config.json", "sessions.json", "ticks.json"] {
        let from = src.join(f);
        if from.exists() {
            let _ = std::fs::copy(&from, dir.join(f));
        }
    }
    let tls = src.join("tls");
    if tls.is_dir() {
        std::fs::create_dir_all(dir.join("tls")).ok();
        if let Ok(rd) = std::fs::read_dir(&tls) {
            for e in rd.flatten() {
                let _ = std::fs::copy(e.path(), dir.join("tls").join(e.file_name()));
            }
        }
    }
    log(format!("Данные перенесены из {}", src.display()));
    true
}

#[cfg(test)]
pub fn temp_store(tag: &str) -> std::sync::Arc<Store> {
    std::env::set_var("W1SS_NO_KEYCHAIN", "1");
    let dir = std::env::temp_dir().join(format!("w1ss-test-{tag}-{}-{}", std::process::id(), rand::random::<u32>()));
    std::fs::create_dir_all(&dir).unwrap();
    std::sync::Arc::new(Store::open(dir))
}
