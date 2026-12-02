//! Login for access from other devices. Requests from this Mac itself need no login.
//! Only a PBKDF2-HMAC-SHA256 hash (200 000 rounds, random salt) is stored — same format as the Ruby app, so an
//! existing password keeps working. Session tokens are stored as SHA-256 only; 30 days; 5 wrong passwords lock an
//! address for 15 minutes.
use crate::store::Store;
use crate::tr;
use crate::util::*;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const ITERATIONS: u32 = 200_000;
pub const MIN_LENGTH: usize = 8;
const SESSION_DAYS: i64 = 30;
const MAX_FAILS: usize = 5;
const LOCK_MINUTES: u64 = 15;
/// Wrong passwords from all addresses together, so cycling through home-network addresses doesn't help
const MAX_FAILS_ALL: usize = 20;
const ALL: &str = "*";
pub const COOKIE: &str = "nl_session";

pub struct Auth {
    store: Arc<Store>,
    path: PathBuf,
    inner: Mutex<(HashMap<String, Vec<Instant>>, Map<String, Value>)>,
    checking: Mutex<()>,
}

fn digest(pw: &str, salt: &str, iter: u32) -> String {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(pw.as_bytes(), salt.as_bytes(), iter, &mut out);
    hex::encode(out)
}

fn sha(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn secure_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |r, (x, y)| r | (x ^ y)) == 0
}

fn unix() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Auth {
    pub fn new(store: Arc<Store>, path: PathBuf) -> Self {
        let sessions = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        Auth { store, path, inner: Mutex::new((HashMap::new(), sessions)), checking: Mutex::new(()) }
    }

    pub fn password_set(&self) -> bool {
        self.store.config().s("auth_hash").starts_with("pbkdf2-sha256$")
    }

    pub fn set_password(&self, password: &str, confirm: &str) -> Result<bool, String> {
        if password.chars().count() < MIN_LENGTH {
            return Err(tr!("Пароль должен быть не короче {n} символов", n = MIN_LENGTH));
        }
        if password != confirm {
            return Err(tr!("Пароли не совпадают"));
        }
        let salt = hex::encode(rand::random::<[u8; 16]>());
        let mut m = Map::new();
        m.insert("auth_hash".into(), json!(format!("pbkdf2-sha256${ITERATIONS}${salt}${}", digest(password, &salt, ITERATIONS))));
        self.store.update_config(&m);
        self.revoke_all(); // a new password logs every device out
        Ok(true)
    }

    /// session token, or a message for the login page
    pub fn login(&self, password: &str, ip: &str, agent: &str) -> Result<String, String> {
        if !self.password_set() {
            return Err(tr!("Пароль ещё не задан — задайте его в Настройках на Mac"));
        }
        // The attempt is counted before the slow password check, under the lock, so parallel requests can't
        // each slip past the limit. A correct password removes it again.
        let left = self.reserve_attempt(ip).map_err(|wait| tr!("Слишком много попыток. Попробуйте через {m} мин", m = wait))?;
        // one password check at a time: bounds CPU use, and bursts from many addresses queue up
        let ok = {
            let _one = self.checking.lock().unwrap();
            self.verify(password)
        };
        if !ok {
            log(tr!("Неудачная попытка входа с {ip}", ip = ip));
            return Err(if left > 0 {
                tr!("Неверный пароль. Осталось попыток: {n}", n = left)
            } else {
                tr!("Слишком много попыток. Попробуйте через {m} мин", m = LOCK_MINUTES)
            });
        }
        let token = hex::encode(rand::random::<[u8; 32]>());
        {
            let mut g = self.inner.lock().unwrap();
            g.0.remove(ip);
            if let Some(all) = g.0.get_mut(ALL) {
                all.pop(); // the successful attempt doesn't count toward the all-address limit
            }
            g.1.insert(sha(&token), json!({ "created": unix(), "last": unix(), "ip": ip, "agent": agent.chars().take(160).collect::<String>() }));
            self.save(&g.1);
        }
        log(tr!("Вход с устройства {ip}", ip = ip));
        Ok(token)
    }

    pub fn valid(&self, token: &str) -> bool {
        if token.is_empty() {
            return false;
        }
        let key = sha(token);
        let mut g = self.inner.lock().unwrap();
        let Some(s) = g.1.get_mut(&key) else { return false };
        if unix() - s.i("created") > SESSION_DAYS * 86_400 {
            g.1.remove(&key);
            self.save(&g.1);
            return false;
        }
        if unix() - s.i("last") > 300 {
            s["last"] = json!(unix());
            self.save(&g.1);
        }
        true
    }

    pub fn logout(&self, token: &str) {
        let mut g = self.inner.lock().unwrap();
        if g.1.remove(&sha(token)).is_some() {
            self.save(&g.1);
        }
    }

    /// Log every device out and lift all login lockouts (used from the Mac and after a password change).
    pub fn revoke_all(&self) {
        let mut g = self.inner.lock().unwrap();
        g.0.clear();
        g.1.clear();
        self.save(&g.1);
    }

    pub fn sessions(&self) -> Vec<Value> {
        let g = self.inner.lock().unwrap();
        let t = |e: i64| chrono::DateTime::from_timestamp(e, 0).map(iso_at).unwrap_or_default();
        g.1.values()
            .map(|s| {
                let mut x = s.clone();
                x["created"] = json!(t(s.i("created")));
                x["last"] = json!(t(s.i("last")));
                x
            })
            .collect()
    }

    pub fn verify(&self, password: &str) -> bool {
        let h = self.store.config().s("auth_hash");
        let p: Vec<&str> = h.split('$').collect();
        if p.len() != 4 || p[0] != "pbkdf2-sha256" {
            return false;
        }
        secure_eq(&digest(password, p[2], p[1].parse().unwrap_or(ITERATIONS)), p[3])
    }

    /// Count one attempt from `ip` (and toward the all-address limit) before checking the password.
    /// Ok(attempts left for this address after this one), or Err(minutes to wait) when locked.
    fn reserve_attempt(&self, ip: &str) -> Result<usize, u64> {
        let window = Duration::from_secs(LOCK_MINUTES * 60);
        let mut g = self.inner.lock().unwrap();
        for (key, max) in [(ip, MAX_FAILS), (ALL, MAX_FAILS_ALL)] {
            let list = g.0.entry(key.to_string()).or_default();
            list.retain(|t| t.elapsed() < window);
            if list.len() >= max {
                return Err((window.as_secs_f64() - list[0].elapsed().as_secs_f64()).div_euclid(60.0) as u64 + 1);
            }
        }
        g.0.get_mut(ALL).unwrap().push(Instant::now());
        let list = g.0.get_mut(ip).unwrap();
        list.push(Instant::now());
        Ok(MAX_FAILS - list.len())
    }

    fn save(&self, sessions: &Map<String, Value>) {
        let _ = write_private(&self.path, Value::Object(sessions.clone()).to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_login_lockout() {
        let store = crate::store::temp_store("auth");
        let dir = std::env::temp_dir().join(format!("w1ss-auth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = Auth::new(store.clone(), dir.join("sessions.json"));
        assert!(!a.password_set());
        assert!(a.login("x", "10.0.0.2", "t").unwrap_err().contains("не задан"));
        assert!(a.set_password("short", "short").is_err());
        assert!(a.set_password("longenough1", "other").is_err());
        // a hash made by the Ruby app (OpenSSL::PKCS5.pbkdf2_hmac, salt "abc", 1000 rounds) still verifies
        let mut m = Map::new();
        m.insert("auth_hash".into(), json!(format!("pbkdf2-sha256$1000$abc${}", digest("секрет-пароль", "abc", 1000))));
        store.update_config(&m);
        assert!(a.verify("секрет-пароль") && !a.verify("wrong"));
        a.set_password("correct horse", "correct horse").unwrap();
        assert!(store.config().s("auth_hash").starts_with("pbkdf2-sha256$200000$"));
        let tok = a.login("correct horse", "10.0.0.2", "phone").unwrap();
        assert!(a.valid(&tok) && !a.valid("nope"));
        assert!(!std::fs::read_to_string(dir.join("sessions.json")).unwrap().contains(&tok));
        for i in 0..4 {
            assert!(a.login("bad", "10.0.0.3", "").unwrap_err().contains(&(4 - i).to_string()));
        }
        assert!(a.login("bad", "10.0.0.3", "").is_err());
        assert!(a.login("correct horse", "10.0.0.3", "").unwrap_err().contains("Слишком много"));
        a.logout(&tok);
        assert!(!a.valid(&tok));
    }

    #[test]
    fn lockout_holds_under_parallel_attempts() {
        let store = crate::store::temp_store("auth-par");
        let dir = std::env::temp_dir().join(format!("w1ss-auth-par-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = Arc::new(Auth::new(store.clone(), dir.join("sessions.json")));
        // 1000 rounds instead of 200 000 keeps the many checks below fast; the counting logic is the same
        let mut m = Map::new();
        m.insert("auth_hash".into(), json!(format!("pbkdf2-sha256$1000$abc${}", digest("correct horse", "abc", 1000))));
        store.update_config(&m);
        // 20 guesses at once from one address: only MAX_FAILS may reach the password check
        let checked: Vec<bool> = (0..20)
            .map(|_| {
                let a = a.clone();
                std::thread::spawn(move || a.login("bad", "10.0.0.9", "").unwrap_err().contains("Неверный"))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect();
        assert_eq!(checked.iter().filter(|c| **c).count() + 1, MAX_FAILS); // the 5th says "too many" itself
        assert!(a.login("correct horse", "10.0.0.9", "").unwrap_err().contains("Слишком много"));
        // cycling addresses runs into the all-address limit
        let mut ip = 0;
        while a.login("bad", &format!("10.0.1.{ip}"), "").is_err_and(|e| !e.contains("Слишком много попыток. Попробуйте"))
        {
            ip += 1;
        }
        assert!(ip < MAX_FAILS_ALL);
        // now even the owner is locked out everywhere, until the Mac lifts it
        assert!(a.login("correct horse", "10.0.2.1", "").is_err());
        a.revoke_all();
        assert!(a.login("correct horse", "10.0.0.9", "").is_ok());
    }

    #[test]
    fn ruby_compatible_digest() {
        // value produced by Ruby: OpenSSL::PKCS5.pbkdf2_hmac('password', 'salt', 1, 32, 'SHA256') — RFC 7914 test vector
        assert_eq!(digest("password", "salt", 1), "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
        // computed with the Ruby app's own call, 200 000 rounds as stored in config.json
        assert_eq!(digest("my pass 123", "0f1e2d3c", 200_000), "716a9951eec52d636ee38b6ed1e464fca477a7adeeaa7cf5ccf6f95bc48385d9");
    }
}
