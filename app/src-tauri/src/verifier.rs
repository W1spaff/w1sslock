//! Fake-news protection: groups reports of one event into "stories"; a story may be traded
//! only when it is an official statement from a tier-1 source, or reported by at least N independent owners within
//! the time window. Opinion, analysis, rumours, speculation and low-credibility items never confirm.
use crate::store::Store;
use crate::tr;
use crate::util::*;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

const USABLE: &[&str] = &["official_statement", "confirmed_fact", "developing_report"];

pub fn status_ru(status: &str) -> &'static str {
    match status {
        "verified_official" => "Официальный источник",
        "corroborated" => "Подтверждено независимыми СМИ",
        "single_source" => "Один источник — ждём подтверждения",
        _ => "Отклонено (мнение/слух/низкая достоверность)",
    }
}

static KEY_CLEAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9-]").unwrap());

pub struct Verifier {
    store: Arc<Store>,
}

impl Verifier {
    pub fn new(store: Arc<Store>) -> Self {
        Verifier { store }
    }

    pub fn run_once(&self) {
        let cfg = self.store.config();
        self.store.with(|s| {
            let mut news = std::mem::take(arr_mut(s, "news"));
            let mut stories = std::mem::take(obj_mut(s, "stories"));
            assign_stories(&mut news, &mut stories);
            // index once: story -> positions of its analysed news
            let mut by_story: HashMap<String, Vec<usize>> = HashMap::new();
            for (i, n) in news.iter().enumerate() {
                if n.has("story") && n.has("analysis") {
                    by_story.entry(n.s("story")).or_default().push(i);
                }
            }
            stories.retain(|k, _| by_story.contains_key(k));
            for (k, st) in stories.iter_mut() {
                let idx = &by_story[k];
                evaluate(st, &mut news, idx, &cfg);
            }
            s["news"] = Value::Array(news);
            s["stories"] = Value::Object(stories);
        });
    }
}

fn assign_stories(news: &mut [Value], stories: &mut Map<String, Value>) {
    if !news.iter().any(|n| n.has("analysis") && !n.has("story")) {
        return;
    }
    let mut index: HashMap<String, Vec<String>> = HashMap::new();
    let mut times: HashMap<String, i64> = HashMap::new();
    let mut toks_of: HashMap<String, Vec<String>> = HashMap::new();
    for st in stories.values() {
        let toks: Vec<String> = st.arr("tokens").iter().filter_map(|t| t.as_str().map(String::from)).collect();
        for t in &toks {
            index.entry(t.clone()).or_default().push(st.s("key"));
        }
        times.insert(st.s("key"), parse_time(&st.s("first_seen")).map(|t| t.timestamp()).unwrap_or(0));
        toks_of.insert(st.s("key"), toks);
    }
    for n in news.iter_mut() {
        if !n.has("analysis") || n.has("story") {
            continue;
        }
        let a = n["analysis"].clone();
        let raw = a.s("story_key").trim().to_lowercase();
        let mut key: String = KEY_CLEAN.replace_all(&raw, "-").chars().take(80).collect();
        // compare the AI's own-language summary when there is one, so Ukrainian and English reports match
        let text = if a.s("engine") == "local" && !a.s("summary_ru").is_empty() { a.s("summary_ru") } else { n.s("title") };
        let toks = tokens(&text);
        let published = parse_time(&n.s("published_at")).map(|t| t.timestamp()).unwrap_or(0);
        if key.is_empty() {
            let mut shared: HashMap<&String, usize> = HashMap::new();
            for t in &toks {
                if let Some(ks) = index.get(t) {
                    for k in ks {
                        *shared.entry(k).or_insert(0) += 1;
                    }
                }
            }
            let mut best: Option<String> = None;
            let mut best_score = 0.0;
            for (k, cnt) in shared {
                if cnt < 4 || (times.get(k).copied().unwrap_or(0) - published).abs() > 4 * 3600 {
                    continue;
                }
                let score = jaccard(&toks, toks_of.get(k).map(|v| v.as_slice()).unwrap_or(&[]));
                if score > best_score {
                    best = Some(k.clone());
                    best_score = score;
                }
            }
            // strict on purpose: wrongly merging two events would fake "confirmed by two outlets"
            key = match best {
                Some(b) if best_score >= 0.35 => b,
                _ => format!("auto-{}", n.s("id")),
            };
        }
        if !stories.contains_key(&key) {
            let desc = if a.has("story_description") { a.s("story_description") } else { n.s("title") };
            stories.insert(
                key.clone(),
                json!({ "key": key, "description": desc, "first_seen": n.s("published_at"), "tokens": toks,
                                               "traded": false, "status": "single_source" }),
            );
            for t in &toks {
                index.entry(t.clone()).or_default().push(key.clone());
            }
            times.insert(key.clone(), published);
            toks_of.insert(key.clone(), toks.clone());
        }
        let st = stories.get_mut(&key).unwrap();
        let pub_at = n.s("published_at");
        if pub_at < st.s("first_seen") {
            st["first_seen"] = json!(pub_at);
        }
        n["story"] = json!(key);
    }
}

fn evaluate(st: &mut Value, news: &mut [Value], idx: &[usize], cfg: &Value) {
    let window_end = parse_time(&st.s("first_seen")).map(|t| t + chrono::Duration::minutes(cfg.i("corroboration_window_min")));
    let items: Vec<&Value> = idx.iter().map(|i| &news[*i]).collect();
    let usable: Vec<&Value> = items
        .iter()
        .copied()
        .filter(|n| {
            let a = &n["analysis"];
            n.i("tier") <= 2
                && USABLE.contains(&a.s("content_type").as_str())
                && a.f("credibility") >= 0.5
                && match (parse_time(&n.s("published_at")), window_end) {
                    (Some(p), Some(w)) => p <= w,
                    _ => false,
                }
        })
        .collect();
    let mut owners: Vec<String> = vec![];
    for n in &usable {
        if !owners.contains(&n.s("owner")) {
            owners.push(n.s("owner"));
        }
    }
    let official = usable.iter().any(|n| n.i("tier") == 1 && n["analysis"].s("content_type") == "official_statement");
    let status = if usable.is_empty() {
        "rejected"
    } else if official {
        "verified_official"
    } else if owners.len() as i64 >= cfg.i("min_independent_sources") {
        "corroborated"
    } else {
        "single_source"
    };
    if ["verified_official", "corroborated"].contains(&status) && !st.has("verified_at") {
        st["verified_at"] = json!(iso());
        log(tr!(
            "Проверено: «{d}» — {s} ({n} изд.)",
            d = st.s("description").chars().take(80).collect::<String>(),
            s = tr!(status_ru(status)),
            n = owners.len()
        ));
    }
    let first = items.first().copied();
    let lead = usable.first().copied().or(first);
    let best_tier = usable.iter().copied().min_by_key(|n| n.i("tier")).or(first);
    let mut sources: Vec<String> = vec![];
    for n in &items {
        if !sources.contains(&n.s("source")) {
            sources.push(n.s("source"));
        }
    }
    st["status"] = json!(status);
    st["status_ru"] = json!(status_ru(status));
    st["sources"] = json!(sources);
    st["independent_owners"] = json!(owners.len());
    st["event_type"] = lead.map(|n| n["analysis"]["event_type"].clone()).unwrap_or(Value::Null);
    st["headline"] = best_tier.map(|n| n["title"].clone()).unwrap_or(Value::Null);
    st["signals"] = Value::Array(aggregate_signals(&usable));
    st["importance"] = json!(usable.iter().map(|n| n["analysis"].i("importance")).max().unwrap_or(1));
    st["topic"] = lead.map(|n| if n["analysis"].has("topic") { n["analysis"]["topic"].clone() } else { n["topic"].clone() }).unwrap_or(Value::Null);
    st["url"] = best_tier.map(|n| n["url"].clone()).unwrap_or(Value::Null);
    st["summary_ru"] = items
        .iter()
        .find(|n| n["analysis"].s("engine") != "rules" && n["analysis"].has("summary_ru"))
        .map(|n| n["analysis"]["summary_ru"].clone())
        .unwrap_or(Value::Null);
    st["summary_en"] = items.iter().find(|n| n["analysis"].has("summary_en")).map(|n| n["analysis"]["summary_en"].clone()).unwrap_or(Value::Null);
    st["summary_orig"] = lead
        .map(|n| if n["analysis"].has("summary_orig") { n["analysis"]["summary_orig"].clone() } else { n["title"].clone() })
        .unwrap_or(Value::Null);
    st["title_ru"] = lead.map(|n| n["analysis"].get("title_ru").cloned().unwrap_or(Value::Null)).unwrap_or(Value::Null);
    st["title_en"] = lead.map(|n| n["analysis"].get("title_en").cloned().unwrap_or(Value::Null)).unwrap_or(Value::Null);
    let ver = json!({ "status": status, "status_ru": status_ru(status), "owners": owners.len() });
    for i in idx {
        news[*i]["verification"] = ver.clone();
    }
}

/// Strongest confidence per ticker+direction; tickers where reports disagree on direction are dropped.
fn aggregate_signals(items: &[&Value]) -> Vec<Value> {
    let mut best: Vec<((String, String), Value)> = vec![];
    for n in items {
        for sg in n["analysis"].arr("signals") {
            let k = (sg.s("ticker"), sg.s("direction"));
            match best.iter_mut().find(|(bk, _)| *bk == k) {
                Some((_, b)) if sg.f("confidence") > b.f("confidence") => *b = sg,
                Some(_) => {}
                None => best.push((k, sg)),
            }
        }
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for ((t, _), _) in &best {
        *seen.entry(t.clone()).or_insert(0) += 1;
    }
    let conflicted: HashSet<String> = seen.into_iter().filter(|(_, c)| *c > 1).map(|(t, _)| t).collect();
    best.into_iter().filter(|((t, _), _)| !conflicted.contains(t)).map(|(_, v)| v).collect()
}
