//! Headline translation with Apple's built-in translator through two macOS Shortcuts "W1ssLock RU" / "W1ssLock EN".
//! Free, fast, no AI.
use crate::store::Store;
use crate::tr;
use crate::util::*;
use regex::Regex;
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const BATCH: usize = 25;

pub fn name(lang: &str) -> &'static str {
    if lang == "en" {
        "W1ssLock EN"
    } else {
        "W1ssLock RU"
    }
}

static UK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[іїєґІЇЄҐ]").unwrap());
static CYR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Cyrillic}").unwrap());

pub fn lang_of(text: &str) -> &'static str {
    if UK.is_match(text) {
        "uk"
    } else if CYR.is_match(text) {
        "ru"
    } else {
        "en"
    }
}

/// (stdout, stderr, success) or None on timeout
fn run_with_timeout(args: &[&str], secs: u64) -> Option<(String, String, bool)> {
    let mut child = Command::new(args[0]).args(&args[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > Duration::from_secs(secs) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return None,
        }
    }
    let out = child.wait_with_output().ok()?;
    Some((String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into(), out.status.success()))
}

pub struct Translator {
    store: Arc<Store>,
    have: Mutex<(Instant, Vec<String>)>,
}

impl Translator {
    pub fn new(store: Arc<Store>) -> Self {
        Translator { store, have: Mutex::new((Instant::now() - Duration::from_secs(3600), vec![])) }
    }

    /// which shortcuts exist (checked once a minute)
    pub fn available(&self, lang: &str) -> bool {
        let stale = self.have.lock().unwrap().0.elapsed() > Duration::from_secs(60);
        if stale {
            let list = match run_with_timeout(&["shortcuts", "list"], 20) {
                Some((out, _, true)) => out.lines().map(|l| l.trim().to_string()).collect(),
                _ => vec![],
            };
            *self.have.lock().unwrap() = (Instant::now(), list);
        }
        self.have.lock().unwrap().1.iter().any(|n| n == name(lang))
    }

    pub fn translate(&self, texts: &[String], lang: &str) -> Option<Vec<String>> {
        if texts.is_empty() {
            return Some(vec![]);
        }
        let dir = std::env::temp_dir().join(format!("w1ss-tr-{}-{}", std::process::id(), rand::random::<u32>()));
        std::fs::create_dir_all(&dir).ok()?;
        let inp = dir.join("in.txt");
        let out = dir.join("out.txt");
        // one headline per line; line breaks inside a headline would shift the lines
        let body: Vec<String> = texts.iter().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
        std::fs::write(&inp, body.join("\n")).ok()?;
        let r = run_with_timeout(&["shortcuts", "run", name(lang), "-i", inp.to_str()?, "-o", out.to_str()?], 90);
        let result = match r {
            Some((_, _, true)) if out.exists() => {
                let raw = std::fs::read(&out).unwrap_or_default();
                let lines: Vec<String> = String::from_utf8_lossy(&raw).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                if lines.len() == texts.len() {
                    self.store.status("translator", json!({ "ok": true }));
                    Some(lines)
                } else {
                    None // lines got merged or split: do not guess
                }
            }
            other => {
                let err = other.map(|(_, e, _)| e.trim().chars().take(200).collect::<String>()).filter(|e| !e.is_empty());
                self.store.status("translator", json!({ "error": err.unwrap_or_else(|| tr!("Быстрая команда не ответила")) }));
                None
            }
        };
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    /// translate headlines without a translation in the app's language (feed requests first, then newest)
    pub fn tick(&self) -> usize {
        let lang = crate::i18n::language();
        if !self.available(lang) {
            return 0;
        }
        let field = format!("title_{lang}");
        let failed = format!("tr_failed_{lang}");
        let mut todo: Vec<(bool, i64, String, String)> = self.store.read(|s| {
            s.get("news")
                .and_then(|n| n.as_array())
                .map(|a| {
                    a.iter()
                        .filter(|n| {
                            let an = &n["analysis"];
                            an.is_object()
                                && !an.has(&field)
                                && !an.b(&failed)
                                && lang_of(&n.s("title")) != lang
                                && minutes_since(&n.s("published_at")) < 48.0 * 60.0
                        })
                        .map(|n| {
                            (
                                !n["analysis"].b("ai_priority"),
                                -parse_time(&n.s("published_at")).map(|t| t.timestamp()).unwrap_or(0),
                                n.s("id"),
                                n.s("title"),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        todo.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        todo.truncate(BATCH);
        if todo.is_empty() {
            return 0;
        }
        let titles: Vec<String> = todo.iter().map(|t| t.3.clone()).collect();
        let result: Vec<Option<String>> = match self.translate(&titles, lang) {
            Some(r) => r.into_iter().map(Some).collect(),
            None if todo.len() > 1 => {
                titles.iter().map(|t| self.translate(std::slice::from_ref(t), lang).and_then(|r| r.into_iter().next())).collect()
            }
            None => vec![None],
        };
        // nothing came back at all: the shortcut itself is not working — keep the items for later
        if result.iter().all(|r| r.is_none()) {
            return 0;
        }
        let by_id: std::collections::HashMap<String, Option<String>> = todo.iter().zip(result).map(|(t, r)| (t.2.clone(), r)).collect();
        self.store.with(|s| {
            let mut done = 0;
            for n in arr_mut(s, "news").iter_mut() {
                let Some(r) = by_id.get(&n.s("id")) else { continue };
                if !n["analysis"].is_object() {
                    continue;
                }
                match r.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
                    Some(t) => {
                        n["analysis"][&field] = Value::String(t.to_string());
                        done += 1;
                    }
                    None => n["analysis"][&failed] = json!(true),
                }
            }
            done
        })
    }
}
