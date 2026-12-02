//! Persistent state (state.json, same format as the Ruby app) and settings (config.json without secrets;
//! API keys are kept in the macOS Keychain).
use crate::{i18n, keychain, util::*};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub const SECRET_KEYS: &[&str] =
    &["finnhub_key", "anthropic_key", "monobank_token", "notify_telegram_token", "notify_whatsapp_key", "twelvedata_key"];

pub fn default_config() -> Value {
    json!({
        "finnhub_key": "", "auth_hash": "", "lan_access": false, "twelvedata_key": "", "anthropic_key": "",
        "ai_engine": "local", "local_model": "qwen2.5:7b", "ai_min_battery": 30, "claude_model": "claude-opus-5-5",
        "demo_prices": false, "start_capital_eur": 10000, "monthly_target_eur": 200, "monthly_stretch_eur": 400,
        "position_size_eur": 1000, "max_open_positions": 8, "hold_minutes": 15, "take_profit_pct": 1.5, "stop_loss_pct": 1.0,
        "fee_pct_per_side": 0.10, "min_confidence": 0.6, "learning_mode": true, "max_signal_age_min": 45, "max_premove_pct": 1.5,
        "daily_loss_limit_eur": 100, "max_trades_per_day": 20, "event_pause_min": 15, "notify_econ": true, "notify_health": true,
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
    saving: Mutex<()>,
}

fn load_json(p: &Path) -> Option<Value> {
    std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok())
}

const BACKUPS_KEEP: usize = 7;

fn backups(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir.join("backups"))
        .map(|r| {
            r.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with("state-")).unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    v.sort(); // state-YYYY-MM-DD.json sorts by date
    v
}

/// A damaged state.json must never be replaced by an empty state on the next save:
/// keep it aside and start from the newest daily backup instead.
fn load_state(dir: &Path, path: &Path) -> Option<Value> {
    if !path.exists() {
        return None;
    }
    if let Some(v) = load_json(path) {
        return Some(v);
    }
    let kept = dir.join(format!("state.corrupt-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let _ = std::fs::rename(path, &kept);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o600));
    }
    // keep only the 3 newest damaged copies (they hold bank data too)
    let mut damaged: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with("state.corrupt-")).unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    damaged.sort();
    for old in damaged.iter().take(damaged.len().saturating_sub(3)) {
        let _ = std::fs::remove_file(old);
    }
    let restored = backups(dir).iter().rev().find_map(|b| load_json(b).map(|v| (b.clone(), v)));
    match &restored {
        Some((b, _)) => {
            log(&crate::tr!("state.json повреждён — сохранён как {kept}, данные восстановлены из {b}", kept = kept.display(), b = b.display()))
        }
        None => log(&crate::tr!("state.json повреждён — сохранён как {kept}, резервной копии нет", kept = kept.display())),
    }
    restored.map(|r| r.1)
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
        let mut state = merge(fresh_state(), load_state(&dir, &state_path));
        // clean_exit is set on a normal quit; false at start means the last run stopped unexpectedly
        state["unclean_start"] = json!(state.get("clean_exit") == Some(&json!(false)));
        state["clean_exit"] = json!(false);
        let fin = merge(fresh_finance(), state.get("finance").cloned());
        state["finance"] = fin;
        let s = Store {
            dir,
            state_path,
            config_path,
            state: Mutex::new(state),
            config: Mutex::new(config),
            secrets: Mutex::new(secrets),
            dirty: AtomicBool::new(false),
            saving: Mutex::new(()),
        };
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
                    _ => json!(match v {
                        Value::String(s) => s.trim().to_string(),
                        Value::Null => String::new(),
                        x => x.to_string(),
                    }),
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
        let _ = write_private(&self.config_path, serde_json::to_string_pretty(&cfg).unwrap_or_default());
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
        // one save at a time: the background saver and the quit handler share state.json.tmp
        let _saving = self.saving.lock().unwrap_or_else(|e| e.into_inner());
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let json = { serde_json::to_string(&*self.state.lock().unwrap()).unwrap_or_default() };
        let tmp = self.state_path.with_extension("json.tmp");
        // state.json holds bank transactions: readable by this user only (the rename keeps the 0600 file)
        if write_private(&tmp, json).is_ok() && std::fs::rename(&tmp, &self.state_path).is_ok() {
            self.daily_backup();
        }
    }

    /// Once a day: copy the just-saved state.json to backups/state-YYYY-MM-DD.json (owner-only), keep the newest 7.
    fn daily_backup(&self) {
        let dir = self.dir.join("backups");
        let today = dir.join(format!("state-{}.json", chrono::Local::now().format("%Y-%m-%d")));
        if today.exists() || std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        if let Ok(data) = std::fs::read(&self.state_path) {
            let _ = write_private(&today, data);
        }
        let all = backups(&self.dir);
        for old in all.iter().take(all.len().saturating_sub(BACKUPS_KEEP)) {
            let _ = std::fs::remove_file(old);
        }
    }

    pub fn reset_account(&self) {
        self.with(|s| {
            let mut fresh = fresh_state();
            for k in
                ["news", "stories", "holdings", "claude_usage", "finance", "watchlist", "notify", "mt", "strategies", "manual_assets", "research"]
            {
                if let Some(v) = s.get(k) {
                    fresh[k] = v.clone();
                }
            }
            *s = fresh;
        });
    }
}

#[cfg(test)]
pub fn temp_store(tag: &str) -> std::sync::Arc<Store> {
    std::env::set_var("W1SS_NO_KEYCHAIN", "1");
    let dir = std::env::temp_dir().join(format!("w1ss-test-{tag}-{}-{}", std::process::id(), rand::random::<u32>()));
    std::fs::create_dir_all(&dir).unwrap();
    std::sync::Arc::new(Store::open(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_backup_and_recovery_from_a_damaged_state() {
        let st = temp_store("backup");
        st.with(|s| s["marker"] = json!("keep me"));
        st.save_if_dirty();
        let b = backups(&st.dir);
        assert_eq!(b.len(), 1, "one backup for today");
        for i in 0..9 {
            std::fs::write(st.dir.join("backups").join(format!("state-2000-01-0{i}.json")), "{}").unwrap();
        }
        st.with(|s| s["marker"] = json!("keep me"));
        std::fs::remove_file(&b[0]).unwrap();
        st.save_if_dirty();
        assert_eq!(backups(&st.dir).len(), BACKUPS_KEEP, "old backups pruned");
        assert!(backups(&st.dir).last().unwrap().ends_with(b[0].file_name().unwrap()), "today's backup is kept");

        std::fs::write(&st.state_path, "{ half-written").unwrap();
        let again = Store::open(st.dir.clone());
        assert_eq!(again.read(|s| s.s("marker")), "keep me", "restored from the backup, not started empty");
        let corrupt =
            std::fs::read_dir(&st.dir).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().starts_with("state.corrupt-"));
        assert!(corrupt, "the damaged file is kept aside");
    }
}
