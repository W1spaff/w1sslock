//! API keys and tokens live in the macOS Keychain (service "com.w1sslock.app"), never in files.
//! Tests set W1SS_NO_KEYCHAIN=1 to keep secrets in memory instead.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

const SERVICE: &str = "com.w1sslock.app";
static MEMORY: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn memory_only() -> bool {
    std::env::var("W1SS_NO_KEYCHAIN").is_ok()
}

pub fn get(account: &str) -> String {
    if memory_only() {
        return MEMORY.lock().unwrap().get(account).cloned().unwrap_or_default();
    }
    keyring::Entry::new(SERVICE, account).and_then(|e| e.get_password()).unwrap_or_default()
}

pub fn set(account: &str, value: &str) -> Result<(), String> {
    if memory_only() {
        MEMORY.lock().unwrap().insert(account.to_string(), value.to_string());
        return Ok(());
    }
    let e = keyring::Entry::new(SERVICE, account).map_err(|e| e.to_string())?;
    if value.is_empty() {
        match e.delete_credential() {
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(x) => Err(x.to_string()),
        }
    } else {
        e.set_password(value).map_err(|e| e.to_string())
    }
}
