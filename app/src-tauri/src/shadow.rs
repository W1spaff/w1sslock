//! Shadow tests and experiments: every news signal is checked on real prices without money.
//! Price at the news, path every 3 minutes for an hour, results at 5/15/30/60 min after costs, with conditions.
//! 48 exit strategies, one result per news story. "Proven" = picked on older stories with an interval corrected for
//! testing 48 strategies at once, then still positive on newer stories it was not picked on.
use crate::market::Prices;
use crate::store::Store;
use crate::terminal::Terminal;
use crate::trader::{cost_pct, rule_key};
use crate::util::*;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const HORIZONS: [i64; 4] = [5, 15, 30, 60];
const PATH_STEP_MIN: f64 = 3.0;
const MAX_AGE_MIN: f64 = 360.0;
const ENTRY_WINDOW_MIN: f64 = 5.0;
pub const MIN_SAMPLES: i64 = 12;
pub const PROVEN_SAMPLES: i64 = 30;
const KEEP_SAMPLES: usize = 3000;
const HOLDS: [i64; 4] = [5, 15, 30, 60];
const TPS: [Option<f64>; 4] = [None, Some(0.5), Some(1.0), Some(1.5)];
const SLS: [Option<f64>; 3] = [None, Some(0.5), Some(1.0)];
const CONTROL_DELAY_MIN: (f64, f64) = (75.0, 240.0); // starts after the longest news horizon (60 min)
const WATCH_EVERY: Duration = Duration::from_secs(60);
const WATCH_MAX: usize = 20;
const WATCH_BATCH: usize = 4; // 4 a minute: each of the 20 every 5 min, without bursts that starve the trader's quotes
const STRICT_Z: f64 = 3.3; // 95 % split over the 48 strategies (Bonferroni, two-sided)
const OVERLAP_MIN: i64 = 60; // the longest horizon: tests on one ticker and side closer than this share a price move

pub struct Shadow {
    store: Arc<Store>,
    market: Arc<dyn Prices>,
    pub terminal: OnceLock<Arc<Terminal>>,
    watched: Mutex<(Option<Instant>, usize)>,
}

fn sh(s: &Value) -> &Value {
    s.get("shadow").unwrap_or(&Value::Null)
}

/// Adds a finished verified/single test to the never-trimmed per-rule totals `indep`, unless it starts within
/// OVERLAP_MIN of the last counted test on the same ticker and side (same rule as `independent`).
fn count_independent(shv: &mut Value, x: &Value) {
    if !["verified", "single"].contains(&x.s("variant").as_str()) {
        return;
    }
    let side = format!("{}|{}", x.s("ticker"), x.s("dir"));
    if let Some(t) = parse_time(&x.s("at")) {
        let last = shv.get("indep_last").and_then(|o| o.get(&side)).and_then(|v| v.as_str()).and_then(parse_time);
        if last.map(|l| (t - l).num_minutes().abs() < OVERLAP_MIN).unwrap_or(false) {
            return;
        }
        obj_mut(shv, "indep_last").insert(side, json!(iso_at(last.map(|l| l.max(t)).unwrap_or(t))));
    }
    let rule = rule_key(&x.s("event"), &x.s("ticker"), &x.s("dir"));
    let rv = obj_mut(shv, "indep").entry(rule).or_insert_with(|| json!({}));
    for (h, v) in x.get("out").and_then(|o| o.as_object()).into_iter().flatten() {
        let ret = num(v);
        let c = obj_mut(rv, h);
        let (n, sum, wins) = (c.get("n").map(num).unwrap_or(0.0), c.get("sum").map(num).unwrap_or(0.0), c.get("wins").map(num).unwrap_or(0.0));
        c.insert("n".into(), json!(n as i64 + 1));
        c.insert("sum".into(), fnum(sum + ret));
        c.insert("wins".into(), json!(wins as i64 + i64::from(ret > 0.0)));
    }
}

fn summary(v: &[f64]) -> Value {
    let n = v.len();
    json!({ "n": n, "avg": if n == 0 { 0.0 } else { round(v.iter().sum::<f64>() / n as f64, 3) },
            "win_rate": if n == 0 { Value::Null } else { fnum(round(v.iter().filter(|r| **r > 0.0).count() as f64 * 100.0 / n as f64, 1)) } })
}

fn samples_ref(s: &Value) -> &[Value] {
    sh(s).get("samples").and_then(|v| v.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

pub fn agg(rows: &[&Value]) -> Value {
    let n: f64 = rows.iter().map(|r| r.f("n")).sum();
    let sum: f64 = rows.iter().map(|r| r.f("sum")).sum();
    let wins: f64 = rows.iter().map(|r| r.f("wins")).sum();
    json!({ "n": n as i64, "avg": if n == 0.0 { 0.0 } else { round(sum / n, 3) }, "win_rate": if n == 0.0 { Value::Null } else { fnum(round(wins * 100.0 / n, 1)) } })
}

pub fn stats(rets: &[f64]) -> Value {
    stats_z(rets, 1.96)
}

fn story_of(x: &Value) -> String {
    if x.s("story").is_empty() {
        x.s("id")
    } else {
        x.s("story")
    }
}

/// First test per ticker and side within OVERLAP_MIN: later stories ride the same price move (and the trader
/// would already hold it), so counting them again fakes certainty — one batch of 29 headlines once became 29 "tests".
fn independent<'a>(rows: &[&'a Value]) -> Vec<&'a Value> {
    let mut sorted: Vec<&Value> = rows.to_vec();
    sorted.sort_by_cached_key(|x| x.s("at"));
    let mut last: std::collections::HashMap<(String, String), chrono::DateTime<chrono::Utc>> = Default::default();
    sorted
        .into_iter()
        .filter(|x| {
            let Some(t) = parse_time(&x.s("at")) else { return true };
            let k = (x.s("ticker"), x.s("dir"));
            if last.get(&k).map(|l| (t - *l).num_minutes() < OVERLAP_MIN).unwrap_or(false) {
                return false;
            }
            last.insert(k, t);
            true
        })
        .collect()
}

const FRESH: &[&str] = &["verified", "single"];

/// Independent results at one horizon, one per story: tests of `variants` are made independent together, then `keep` filters.
fn outcomes(samples: &[Value], h: i64, variants: &[&str], keep: impl Fn(&Value) -> bool) -> Vec<f64> {
    let hs = h.to_string();
    let rows: Vec<&Value> = samples
        .iter()
        .filter(|x| variants.contains(&x.s("variant").as_str()) && x.get("out").and_then(|o| o.get(&hs)).is_some())
        .collect();
    story_means(independent(&rows).into_iter().filter(|x| keep(x)).map(|x| (story_of(x), num(&x["out"][&hs]))).collect())
}

/// One net result per news story: tickers from one headline move together, so counting them separately fakes certainty.
/// `rows` must already be `independent`.
fn per_story(rows: &[&Value], hold: i64, tp: Option<f64>, sl: Option<f64>, cost: &dyn Fn(&Value) -> f64) -> Vec<f64> {
    let mut g: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for x in rows {
        let key = story_of(x);
        let e = g.entry(key).or_default();
        e.0 += Shadow::simulate(x, hold, tp, sl, cost(x));
        e.1 += 1.0;
    }
    g.into_values().map(|(sum, n)| sum / n).collect()
}

/// All 48 exit strategies, judged with the strict interval, best first.
fn grid(rows: &[&Value], cost: &dyn Fn(&Value) -> f64) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    for hold in HOLDS {
        for tp in TPS {
            for sl in SLS {
                let mut st = stats_z(&per_story(rows, hold, tp, sl, cost), STRICT_Z);
                st["hold"] = json!(hold);
                st["tp"] = opt(tp);
                st["sl"] = opt(sl);
                out.push(st);
            }
        }
    }
    out.sort_by(|a, b| {
        let ka = (if a.i("n") >= MIN_SAMPLES { 0 } else { 1 }, -a.f("mean"));
        let kb = (if b.i("n") >= MIN_SAMPLES { 0 } else { 1 }, -b.f("mean"));
        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// Picks a strategy on the older stories, then requires it to stay positive on the newer ones it was not picked on.
fn pick_proven(rows: &[Value], cost: &dyn Fn(&Value) -> f64) -> Option<Value> {
    // before the split, so one price move cannot land in both the training and the holdout part
    let rows = independent(&rows.iter().collect::<Vec<_>>());
    let story = story_of;
    let (mut order, mut seen): (Vec<String>, std::collections::HashSet<String>) = (vec![], Default::default());
    for x in &rows {
        let k = story(x);
        if seen.insert(k.clone()) {
            order.push(k);
        }
    }
    let newer: std::collections::HashSet<&String> = order[order.len() - order.len() / 3..].iter().collect();
    let (test, train): (Vec<&Value>, Vec<&Value>) = rows.iter().partition(|x| newer.contains(&story(x)));
    let best = grid(&train, cost).into_iter().find(|x| x.i("n") >= PROVEN_SAMPLES && x.f("lo") > 0.0)?;
    let held = per_story(&test, best.i("hold"), best["tp"].as_f64(), best["sl"].as_f64(), cost);
    let held_mean = held.iter().sum::<f64>() / held.len().max(1) as f64;
    if (held.len() as i64) < MIN_SAMPLES || held_mean <= 0.0 {
        return None;
    }
    let mut s = slice(&best, &["hold", "tp", "sl", "mean", "n", "lo", "hi"]);
    s["holdout_n"] = json!(held.len());
    s["holdout_mean"] = json!(round(held_mean, 3));
    Some(s)
}

fn story_means(pairs: Vec<(String, f64)>) -> Vec<f64> {
    let mut g: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for (k, v) in pairs {
        let e = g.entry(k).or_default();
        e.0 += v;
        e.1 += 1.0;
    }
    g.into_values().map(|(sum, n)| sum / n).collect()
}

/// Two honest checks on verified/single news tests, one result per story:
/// timing — how far the price moved in the signal's direction between publication and our entry, versus after entry;
/// control — news result minus the result of the same ticker and direction entered at a random later time.
pub fn reality(samples: &[Value], controls: &[Value], horizon: i64) -> Value {
    let h = horizon.to_string();
    let rows: Vec<&Value> = samples
        .iter()
        .filter(|x| ["verified", "single"].contains(&x.s("variant").as_str()) && x.get("out").and_then(|o| o.get(&h)).is_some())
        .collect();
    let rows = independent(&rows);
    let sign = |x: &Value| if x.s("dir") == "short" { -1.0 } else { 1.0 };
    let timed: Vec<&&Value> = rows.iter().filter(|x| x.f("pub_price") > 0.0 && x.f("entry") > 0.0).collect();
    let before = story_means(timed.iter().map(|x| (story_of(x), (x.f("entry") / x.f("pub_price") - 1.0) * 100.0 * sign(x))).collect());
    let after = story_means(timed.iter().map(|x| (story_of(x), num(&x["out"][&h]))).collect());
    let ctl: std::collections::HashMap<String, f64> =
        controls.iter().filter_map(|c| c.get("out").and_then(|o| o.get(&h)).map(|v| (c.s("pair"), num(v)))).collect();
    let paired: Vec<(&&Value, f64)> = rows.iter().filter_map(|x| ctl.get(&x.s("id")).map(|c| (x, *c))).collect();
    let news = story_means(paired.iter().map(|(x, _)| (story_of(x), num(&x["out"][&h]))).collect());
    let control = story_means(paired.iter().map(|(x, c)| (story_of(x), *c)).collect());
    let diff = story_means(paired.iter().map(|(x, c)| (story_of(x), num(&x["out"][&h]) - c)).collect());
    let avg = |v: &[f64]| if v.is_empty() { Value::Null } else { json!(round(v.iter().sum::<f64>() / v.len() as f64, 3)) };
    json!({
        "horizon": horizon,
        "timing": { "tests": rows.len(), "with_price": timed.len(), "stories": before.len(), "before": stats(&before), "after": stats(&after) },
        "control": { "stories": diff.len(), "news": avg(&news), "random": avg(&control), "diff": stats(&diff) }
    })
}

fn stats_z(rets: &[f64], z: f64) -> Value {
    let n = rets.len();
    if n == 0 {
        return json!({ "n": 0, "mean": 0.0, "lo": 0.0, "hi": 0.0, "win_rate": null, "significant": false });
    }
    let mean = rets.iter().sum::<f64>() / n as f64;
    let sd = if n > 1 { (rets.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / (n as f64 - 1.0)).sqrt() } else { 0.0 };
    let half = if n > 1 { z * sd / (n as f64).sqrt() } else { f64::INFINITY };
    let (lo, hi) = (mean - half, mean + half);
    json!({ "n": n, "mean": round(mean, 3), "lo": if lo.is_finite() { round(lo, 3) } else { -99.0 }, "hi": if hi.is_finite() { round(hi, 3) } else { 99.0 },
            "win_rate": round(rets.iter().filter(|r| **r > 0.0).count() as f64 * 100.0 / n as f64, 1),
            "significant": n as i64 >= MIN_SAMPLES && (lo > 0.0 || hi < 0.0) })
}

fn opt(v: Option<f64>) -> Value {
    v.map(fnum).unwrap_or(Value::Null)
}

impl Shadow {
    pub fn new(store: Arc<Store>, market: Arc<dyn Prices>) -> Self {
        // normalise once (older data kept finished tests under "recent")
        store.with(|s| {
            let st = s.as_object_mut().unwrap().entry("shadow").or_insert_with(|| json!({}));
            if !st.is_object() {
                *st = json!({});
            }
            let o = st.as_object_mut().unwrap();
            if !o.contains_key("samples") {
                let r = o.remove("recent").unwrap_or(json!([]));
                o.insert("samples".into(), r);
            }
            for (k, d) in [("pending", json!([])), ("stats", json!({})), ("done", json!(0)), ("dropped", json!(0)), ("controls", json!([]))] {
                o.entry(k).or_insert(d);
            }
        });
        store.with(|s| {
            let st = &mut s["shadow"];
            if !st.has("indep") {
                // first start with independent totals: build them from the tests still on record
                let mut rows = st.arr("samples");
                rows.sort_by_key(|x| x.s("at"));
                st["indep"] = json!({});
                for x in &rows {
                    count_independent(st, x);
                }
            }
        });
        Shadow { store, market, terminal: OnceLock::new(), watched: Mutex::new((None, 0)) }
    }

    pub fn run_once(&self) {
        self.watch();
        self.scan();
        self.fill();
    }

    /// Quote the 20 tickers news usually moves, 4 a minute in turn, so the price at a later story's publication is on record.
    fn watch(&self) {
        let pos = {
            let mut w = self.watched.lock().unwrap();
            if w.0.map(|t| t.elapsed() < WATCH_EVERY).unwrap_or(false) {
                return;
            }
            w.0 = Some(Instant::now());
            w.1 = (w.1 + WATCH_BATCH) % WATCH_MAX;
            w.1
        };
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for x in self.store.read(|s| sh(s).arr("samples")).iter().rev().take(500) {
            *count.entry(x.s("ticker")).or_default() += 1;
        }
        let mut top: Vec<(String, usize)> = count.into_iter().filter(|(t, _)| !t.is_empty()).collect();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        top.truncate(WATCH_MAX);
        for (t, _) in top.iter().skip(pos).take(WATCH_BATCH) {
            let _ = self.market.quote(t);
        }
    }

    fn quote(&self, t: &str) -> Option<f64> {
        let q = self.market.quote(t)?;
        if q.fresh && q.price > 0.0 && !self.market.demo() {
            Some(q.price)
        } else {
            None
        }
    }

    pub fn scan(&self) {
        let cfg = self.store.config();
        let fresh: Vec<Value> = self.store.read(|s| {
            s.get("stories")
                .and_then(|v| v.as_object())
                .map(|o| {
                    o.values()
                        .filter(|st| {
                            !st.b("shadowed")
                                && !st.arr("signals").is_empty()
                                && st.s("status") != "rejected"
                                && minutes_since(&st.s("first_seen")) <= MAX_AGE_MIN
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        });
        if fresh.is_empty() {
            return;
        }
        let regime = self.terminal.get().map(|t| t.regime()).unwrap_or_else(|| "unknown".into());
        let local = chrono::Local::now();
        use chrono::{Datelike, Timelike};
        self.store.with(|s| {
            for st in &fresh {
                let key = st.s("key");
                let Some(live) = s.get_mut("stories").and_then(|v| v.get_mut(&key)) else { continue };
                live["shadowed"] = json!(true);
                let age = minutes_since(&st.s("first_seen"));
                let variant = if age > cfg.f("max_signal_age_min") {
                    "late"
                } else if ["verified_official", "corroborated"].contains(&st.s("status").as_str()) {
                    "verified"
                } else {
                    "single"
                };
                let pending = arr_mut(s.get_mut("shadow").unwrap(), "pending");
                for sg in st.arr("signals") {
                    let id = id_for(&format!("{}{}{}", key, sg.s("ticker"), sg.s("direction")));
                    if pending.iter().any(|x| x.s("id") == id) {
                        continue;
                    }
                    let published = parse_time(&st.s("first_seen"));
                    let pub_price = published.and_then(|t| self.market.price_at(&sg.s("ticker"), t.timestamp()));
                    // control: same ticker and direction at a random later time, to separate the news from ordinary drift
                    // (late news is never paired in the report, so it gets none)
                    if variant != "late" {
                        let delay = CONTROL_DELAY_MIN.0 + rand::random::<f64>() * (CONTROL_DELAY_MIN.1 - CONTROL_DELAY_MIN.0);
                        pending.push(json!({
                            "id": id_for(&format!("{id}control")), "pair": id, "story": key, "event": if st.s("event_type").is_empty() { "other".to_string() } else { st.s("event_type") },
                            "ticker": sg.s("ticker"), "dir": sg.s("direction"), "variant": "control",
                            "at": iso_at(now() + chrono::Duration::seconds((delay * 60.0) as i64)), "entry": null, "out": {}, "path": []
                        }));
                    }
                    pending.push(json!({
                        "id": id, "story": key, "published": st.s("first_seen"), "pub_price": opt(pub_price), "headline": st.s("headline").chars().take(140).collect::<String>(),
                        "event": if st.s("event_type").is_empty() { "other".to_string() } else { st.s("event_type") },
                        "ticker": sg.s("ticker"), "dir": sg.s("direction"), "variant": variant, "age_min": age.round() as i64,
                        "hour": local.hour(), "wday": local.weekday().num_days_from_sunday(), "regime": regime,
                        "confidence": round(sg.f("confidence"), 2), "sources_n": st.arr("sources").len(),
                        "at": iso(), "entry": null, "out": {}, "path": []
                    }));
                }
            }
        });
    }

    pub fn fill(&self) {
        let cfg = self.store.config();
        let pending = self.store.read(|s| sh(s).arr("pending"));
        for mut x in pending {
            if !x.get("path").map(|p| p.is_array()).unwrap_or(false) {
                x["path"] = json!([]);
            }
            let cost = 2.0 * cost_pct(&x.s("ticker"), &cfg);
            let mins = minutes_since(&x.s("at"));
            if mins < 0.0 {
                continue; // a control entry not due yet
            }
            let control = x.s("variant") == "control";
            let id = x.s("id");
            if !x.has("entry") {
                if mins > ENTRY_WINDOW_MIN {
                    self.drop_one(&id);
                    continue;
                }
                if let Some(p) = self.quote(&x.s("ticker")) {
                    self.update(&id, |r| r["entry"] = json!(p));
                }
                continue;
            }
            let out_has = |h: i64| x.get("out").and_then(|o| o.get(h.to_string())).is_some();
            let due: Vec<i64> = HORIZONS.iter().copied().filter(|h| !out_has(*h) && mins >= *h as f64).collect();
            let last_m = x["path"].as_array().and_then(|p| p.last()).and_then(|p| p.get(0)).map(num);
            let path_due = !control && mins <= (HORIZONS[3] + 2) as f64 && last_m.map(|m| mins - m >= PATH_STEP_MIN).unwrap_or(true);
            if due.is_empty() && !path_due {
                continue;
            }
            let Some(price) = self.quote(&x.s("ticker")) else {
                if mins > (HORIZONS[3] + 30) as f64 {
                    self.finish(x);
                }
                continue;
            };
            let gross = round((price / x.f("entry") - 1.0) * 100.0 * if x.s("dir") == "long" { 1.0 } else { -1.0 }, 3);
            let point = json!([round(mins, 1), gross]);
            let net = round(gross - cost, 3);
            let (p2, d2) = (point.clone(), due.clone());
            self.update(&id, move |r| {
                if path_due {
                    arr_mut(r, "path").push(p2);
                }
                for h in &d2 {
                    obj_mut(r, "out").insert(h.to_string(), fnum(net));
                }
            });
            if path_due {
                arr_mut(&mut x, "path").push(point);
            }
            for h in &due {
                obj_mut(&mut x, "out").insert(h.to_string(), fnum(net));
            }
            if x["out"].as_object().map(|o| o.len()).unwrap_or(0) == HORIZONS.len() {
                self.finish(x);
            }
        }
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut Value)) {
        self.store.with(|s| {
            if let Some(r) = arr_mut(s.get_mut("shadow").unwrap(), "pending").iter_mut().find(|x| x.s("id") == id) {
                f(r);
            }
        });
    }

    fn drop_one(&self, id: &str) {
        self.store.with(|s| {
            let shv = s.get_mut("shadow").unwrap();
            let control = shv.arr("pending").iter().any(|r| r.s("id") == id && r.s("variant") == "control");
            arr_mut(shv, "pending").retain(|r| r.s("id") != id);
            if !control {
                shv["dropped"] = json!(shv.i("dropped") + 1);
            }
        });
    }

    fn finish(&self, mut x: Value) {
        let empty = x.get("out").and_then(|o| o.as_object()).map(|o| o.is_empty()).unwrap_or(true);
        if empty {
            return self.drop_one(&x.s("id"));
        }
        x["closed_at"] = json!(iso());
        if x.s("variant") == "control" {
            return self.store.with(|s| {
                let shv = s.get_mut("shadow").unwrap();
                let id = x.s("id");
                arr_mut(shv, "pending").retain(|r| r.s("id") != id);
                let controls = arr_mut(shv, "controls");
                controls.push(x);
                if controls.len() > KEEP_SAMPLES {
                    let extra = controls.len() - KEEP_SAMPLES;
                    controls.drain(0..extra);
                }
            });
        }
        let rule = rule_key(&x.s("event"), &x.s("ticker"), &x.s("dir"));
        self.store.with(|s| {
            let shv = s.get_mut("shadow").unwrap();
            let id = x.s("id");
            arr_mut(shv, "pending").retain(|r| r.s("id") != id);
            let variant = x.s("variant");
            let outs: Vec<(String, f64)> = x["out"].as_object().unwrap().iter().map(|(h, v)| (h.clone(), num(v))).collect();
            {
                let stats = obj_mut(shv, "stats");
                let rv = stats.entry(rule.clone()).or_insert_with(|| json!({}));
                let vv = obj_mut(rv, &variant);
                for (h, ret) in outs {
                    let c = vv.entry(h).or_insert_with(|| json!({ "n": 0, "sum": 0.0, "wins": 0 }));
                    c["n"] = json!(c.i("n") + 1);
                    c["sum"] = fnum(c.f("sum") + ret);
                    if ret > 0.0 {
                        c["wins"] = json!(c.i("wins") + 1);
                    }
                }
            }
            count_independent(shv, &x);
            shv["done"] = json!(shv.i("done") + 1);
            let samples = arr_mut(shv, "samples");
            samples.push(x);
            if samples.len() > KEEP_SAMPLES {
                let extra = samples.len() - KEEP_SAMPLES;
                samples.drain(0..extra);
            }
        });
    }

    // ---------------------------------------------------------------- results used by the trader
    /// The trader's evidence for one rule: independent stories only (see `independent`), not raw test counts.
    pub fn rule_result(&self, rule: &str, horizon: i64) -> Value {
        self.store
            .read(|s| agg(&sh(s).get("indep").and_then(|v| v.get(rule)).and_then(|v| v.get(horizon.to_string())).into_iter().collect::<Vec<_>>()))
    }

    pub fn best_hold(&self, event: &str) -> Option<i64> {
        self.store.read(|s| {
            let mut best: Option<(i64, f64)> = None;
            for h in HORIZONS {
                let hs = h.to_string();
                let rows: Vec<&Value> = sh(s)
                    .get("indep")
                    .and_then(|v| v.as_object())
                    .map(|o| o.iter().filter(|(k, _)| k.starts_with(&format!("{event}|"))).filter_map(|(_, v)| v.get(&hs)).collect())
                    .unwrap_or_default();
                let a = agg(&rows);
                if a.i("n") >= MIN_SAMPLES * 2 && best.map(|b| a.f("avg") > b.1).unwrap_or(true) {
                    best = Some((h, a.f("avg")));
                }
            }
            best.filter(|b| b.1 > 0.0).map(|b| b.0)
        })
    }

    /// Single-source news may be traded only when its 15-minute result is above zero with 95 % confidence.
    pub fn single_source_ok(&self) -> bool {
        self.store.read(|s| {
            let st = stats(&outcomes(samples_ref(s), 15, FRESH, |x| x.s("variant") == "single"));
            st.i("n") >= PROVEN_SAMPLES && st.f("lo") > 0.0
        })
    }

    pub fn best_strategy(&self, event: &str) -> Option<Value> {
        let mut f = Map::new();
        f.insert("event".into(), json!(event));
        let cfg = self.store.config();
        pick_proven(&self.complete(&Value::Object(f)), &|x: &Value| 2.0 * cost_pct(&x.s("ticker"), &cfg))
    }

    // ---------------------------------------------------------------- experiments
    pub fn samples(&self, f: &Value) -> Vec<Value> {
        self.store.read(|s| {
            let ev = f.s("event");
            let variant = f.s("variant");
            sh(s)
                .arr("samples")
                .into_iter()
                .filter(|x| {
                    let v = x.s("variant");
                    (f.b("all_variants") || !variant.is_empty() || v == "verified" || v == "single")
                        && (variant.is_empty() || v == variant)
                        && (ev.is_empty() || x.s("event") == ev)
                })
                .collect()
        })
    }

    pub fn simulate(x: &Value, hold: i64, tp: Option<f64>, sl: Option<f64>, cost: f64) -> f64 {
        let path = x.arr("path");
        for p in &path {
            let (m, g) = (num(&p[0]), num(&p[1]));
            if m > hold as f64 + 0.5 {
                break;
            }
            if let Some(t) = tp {
                if g >= t {
                    return t - cost;
                }
            }
            if let Some(l) = sl {
                if g <= -l {
                    return -l - cost;
                }
            }
        }
        if let Some(v) = x.get("out").and_then(|o| o.get(hold.to_string())) {
            return num(v);
        }
        path.iter().filter(|p| num(&p[0]) <= hold as f64 + 0.5).last().map(|p| num(&p[1])).unwrap_or(0.0) - cost
    }

    fn complete(&self, f: &Value) -> Vec<Value> {
        self.samples(f)
            .into_iter()
            .filter(|x| !x.arr("path").is_empty() && x.get("out").and_then(|o| o.as_object()).map(|o| o.len()).unwrap_or(0) == HORIZONS.len())
            .collect()
    }

    pub fn strategies(&self, f: &Value) -> Vec<Value> {
        let cfg = self.store.config();
        let rows = self.complete(f);
        grid(&independent(&rows.iter().collect::<Vec<_>>()), &|x: &Value| 2.0 * cost_pct(&x.s("ticker"), &cfg))
    }

    fn slice_key(dim: &str, x: &Value) -> String {
        match dim {
            "variant" => x.s("variant"),
            "event" => x.s("event"),
            "regime" => {
                if x.s("regime").is_empty() {
                    "unknown".into()
                } else {
                    x.s("regime")
                }
            }
            "hour" => {
                let h = x.i("hour");
                if h < 9 {
                    "00–09"
                } else if h < 15 {
                    "09–15"
                } else if h < 22 {
                    "15–22"
                } else {
                    "22–24"
                }
                .into()
            }
            "wday" => x.i("wday").to_string(),
            "confidence" => {
                let c = x.f("confidence");
                if c >= 0.8 {
                    "0.8+"
                } else if c >= 0.6 {
                    "0.6–0.8"
                } else {
                    "<0.6"
                }
                .into()
            }
            "sources" => {
                let n = x.i("sources_n");
                if n >= 3 {
                    "3+".into()
                } else {
                    n.to_string()
                }
            }
            "direction" => x.s("dir"),
            _ => {
                if x.s("ticker").starts_with("BINANCE:") {
                    "crypto".into()
                } else {
                    "stocks".into()
                }
            }
        }
    }

    pub fn slices(&self, horizon: i64, f: &Value) -> Value {
        let mut f2 = f.clone();
        if !f2.is_object() {
            f2 = json!({});
        }
        f2["all_variants"] = json!(true);
        let hs = horizon.to_string();
        let rows: Vec<Value> = self.samples(&f2).into_iter().filter(|x| x.get("out").and_then(|o| o.get(&hs)).is_some()).collect();
        let mut out = Map::new();
        for dim in ["variant", "event", "regime", "hour", "wday", "confidence", "sources", "direction", "asset"] {
            let mut groups: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            for x in &rows {
                groups.entry(Self::slice_key(dim, x)).or_default().push(num(&x["out"][&hs]));
            }
            let mut list: Vec<Value> = groups
                .into_iter()
                .map(|(k, v)| {
                    let mut st = stats(&v);
                    st["name"] = json!(k);
                    st
                })
                .collect();
            list.sort_by(|a, b| b.i("n").cmp(&a.i("n")));
            out.insert(dim.into(), Value::Array(list));
        }
        Value::Object(out)
    }

    /// What the Learning tab and the research verdicts show: the same independent counting the trader uses
    /// (the newest tests on record; "late" ones are made independent among themselves).
    pub fn evidence(&self) -> Value {
        self.store.read(|s| {
            let (shv, rows) = (sh(s), samples_ref(s));
            let mut by_variant = Map::new();
            for v in ["verified", "single", "late"] {
                let pool: &[&str] = if v == "late" { &["late"] } else { FRESH };
                let m: Map<String, Value> = HORIZONS.iter().map(|h| (h.to_string(), summary(&outcomes(rows, *h, pool, |x| x.s("variant") == v)))).collect();
                by_variant.insert(v.into(), Value::Object(m));
            }
            let by_h: Map<String, Value> = HORIZONS.iter().map(|h| (h.to_string(), summary(&outcomes(rows, *h, FRESH, |_| true)))).collect();
            json!({ "by_variant": by_variant, "by_horizon": by_h, "samples": shv.i("done"), "pending": shv.arr("pending").iter().filter(|x| x.s("variant") != "control").count(), "dropped": shv.i("dropped") })
        })
    }

    /// Per rule, exactly what the trader weighs: independent verified/single results, never trimmed.
    pub fn table(&self) -> Vec<Value> {
        let mut rows: Vec<Value> = self.store.read(|s| {
            sh(s)
                .get("indep")
                .and_then(|v| v.as_object())
                .map(|o| {
                    o.iter()
                        .map(|(rule, v)| {
                            let p: Vec<&str> = rule.split('|').collect();
                            let mut r = json!({ "rule": rule, "event_type": p.first(), "ticker": p.get(1), "direction": p.get(2) });
                            for h in HORIZONS {
                                r[format!("h{h}")] = agg(&v.get(h.to_string()).into_iter().collect::<Vec<_>>());
                            }
                            r
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        rows.sort_by(|a, b| b["h15"].i("n").cmp(&a["h15"].i("n")));
        rows
    }
    pub fn done(&self) -> i64 {
        self.store.read(|s| sh(s).i("done"))
    }

    pub fn reality_check(&self, horizon: i64) -> Value {
        self.store.read(|s| reality(&sh(s).arr("samples"), &sh(s).arr("controls"), horizon))
    }

    pub fn recent(&self, n: usize) -> Vec<Value> {
        self.store.read(|s| {
            let all = sh(s).arr("samples");
            all.iter()
                .rev()
                .take(n)
                .map(|x| {
                    let mut y = x.clone();
                    if let Some(o) = y.as_object_mut() {
                        o.remove("path");
                    }
                    y
                })
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(story: &str, ticker: &str, r: f64) -> Value {
        json!({ "story": story, "ticker": ticker, "path": [[3.0, r], [60.0, r]],
                "out": { "5": r, "15": r, "30": r, "60": r } })
    }
    const FREE: &dyn Fn(&Value) -> f64 = &|_| 0.0;

    #[test]
    fn one_headline_on_many_tickers_is_one_test() {
        let rows: Vec<Value> = (0..60).map(|i| row("s1", &format!("T{i}"), 0.3 + (i % 3) as f64 * 0.1)).collect();
        assert_eq!(grid(&rows.iter().collect::<Vec<_>>(), FREE)[0].i("n"), 1);
        assert!(pick_proven(&rows, FREE).is_none());
    }

    #[test]
    fn pure_noise_proves_nothing() {
        let mut seed: u64 = 7;
        let rows: Vec<Value> = (0..300)
            .map(|i| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                row(&format!("s{i}"), "SPY", ((seed >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0)
            })
            .collect();
        assert!(pick_proven(&rows, FREE).is_none());
    }

    #[test]
    fn steady_edge_is_proven_and_checked_on_newer_stories() {
        let rows: Vec<Value> = (0..90).map(|i| row(&format!("s{i}"), "SPY", 0.4 + (i % 5) as f64 * 0.05)).collect();
        let p = pick_proven(&rows, FREE).expect("a steady edge should be proven");
        assert_eq!(p.i("holdout_n"), 30);
        assert!(p.f("holdout_mean") > 0.0);
    }

    #[test]
    fn stories_riding_the_same_move_count_once() {
        let t0 = now() - chrono::Duration::hours(10);
        let at = |m: i64| iso_at(t0 + chrono::Duration::minutes(m));
        // 29 headlines in one minute on ITA long (the real 1 Dec batch), then two genuinely separate entries later
        let mut rows: Vec<Value> = (0..29)
            .map(|i| {
                json!({ "id": format!("a{i}"), "story": format!("s{i}"), "event": "war", "ticker": "ITA", "dir": "long",
                             "variant": "single", "at": at(0), "out": { "15": 0.4 } })
            })
            .collect();
        for (i, m) in [(1, 30), (2, 90), (3, 200)] {
            rows.push(json!({ "id": format!("b{i}"), "story": format!("t{i}"), "event": "war", "ticker": "ITA", "dir": "long",
                              "variant": "single", "at": at(m), "out": { "15": 0.4 } }));
        }
        rows.push(json!({ "id": "c", "story": "u", "event": "war", "ticker": "ITA", "dir": "short", "variant": "single", "at": at(0), "out": { "15": -0.1 } }));
        let longs = outcomes(&rows, 15, FRESH, |x| x.s("dir") == "long");
        assert_eq!(longs.len(), 3, "minute 0, 90 and 200 — minute 30 overlaps the first");
        assert_eq!(outcomes(&rows, 15, FRESH, |_| true).len(), 4, "the other side is its own test");
        assert_eq!(outcomes(&rows, 5, FRESH, |_| true).len(), 0, "no result at that horizon");

        let store = crate::store::temp_store("shadow-indep");
        store.with(|s| s["shadow"] = json!({ "samples": rows }));
        let sh = Shadow::new(store.clone(), Arc::new(Tape));
        assert_eq!(sh.rule_result("war|ITA|long", 15).i("n"), 3);
        assert_eq!(sh.evidence()["by_variant"]["single"]["15"].i("n"), 4, "the Learning tab counts like the trader");
        store.with(|s| s["shadow"]["samples"] = json!([]));
        assert_eq!(sh.rule_result("war|ITA|long", 15).i("n"), 3, "a rule keeps its record after old tests are trimmed");
        assert_eq!(Shadow::new(store.clone(), Arc::new(Tape)).rule_result("war|ITA|short", 15).i("n"), 1, "not rebuilt on restart");
        assert!(!sh.single_source_ok(), "4 independent stories are far from enough");
        assert_eq!(sh.table().iter().find(|r| r.s("rule") == "war|ITA|long").unwrap()["h15"].i("n"), 3);
    }

    struct Tape;
    impl Prices for Tape {
        fn quote(&self, _: &str) -> Option<crate::market::Quote> {
            Some(crate::market::Quote { price: 101.0, prev_close: 100.0, time: now(), fresh: true })
        }
        fn demo(&self) -> bool {
            false
        }
        fn available(&self) -> bool {
            true
        }
        fn price_at(&self, _: &str, _: i64) -> Option<f64> {
            Some(100.0)
        }
    }

    #[test]
    fn signal_gets_publication_price_and_a_later_random_control() {
        let store = crate::store::temp_store("shadow-reality");
        store.with(|s| {
            s["stories"] = json!({ "k1": { "key": "k1", "headline": "Fed cuts", "event_type": "rate_cut", "status": "verified_official",
                "first_seen": iso_at(now() - chrono::Duration::minutes(10)), "sources": ["fed"],
                "signals": [{ "ticker": "SPY", "direction": "long", "confidence": 0.7 }] } })
        });
        let sh = Shadow::new(store.clone(), Arc::new(Tape));
        sh.scan();
        sh.fill();
        let pending = store.read(|s| s["shadow"].arr("pending"));
        let news = pending.iter().find(|x| x.s("variant") == "verified").unwrap();
        let ctl = pending.iter().find(|x| x.s("variant") == "control").unwrap();
        assert_eq!((news.f("pub_price"), news.f("entry")), (100.0, 101.0));
        assert_eq!(ctl.s("pair"), news.s("id"));
        assert!(minutes_since(&ctl.s("at")) <= -CONTROL_DELAY_MIN.0 + 1.0, "control starts later");
        assert!(!ctl.has("entry"), "a control is not entered before its time");
        assert_eq!(sh.evidence().i("pending"), 1, "controls are not counted as tests");
    }

    #[test]
    fn reality_compares_news_with_random_entries_per_story() {
        let news = |id: &str, story: &str, r: f64| {
            json!({ "id": id, "story": story, "variant": "verified", "dir": "long",
            "pub_price": 100.0, "entry": 101.0, "out": { "15": r } })
        };
        let samples = vec![news("a", "s1", 0.4), news("b", "s1", 0.2), news("c", "s2", 0.1)];
        let controls = vec![
            json!({ "pair": "a", "out": { "15": 0.1 } }),
            json!({ "pair": "b", "out": { "15": 0.1 } }),
            json!({ "pair": "c", "out": { "15": 0.3 } }),
        ];
        let r = reality(&samples, &controls, 15);
        assert_eq!(r["control"]["diff"].i("n"), 2, "two stories, not three tests");
        assert!(r["control"]["diff"].f("mean").abs() < 1e-9, "story s1 +0.2, story s2 −0.2: {}", r["control"]["diff"]);
        assert!((r["timing"]["before"].f("mean") - 1.0).abs() < 1e-9, "1% moved between publication and entry");
        let short = json!({ "id": "d", "story": "s3", "variant": "single", "dir": "short", "pub_price": 100.0, "entry": 99.0, "out": { "15": 0.0 } });
        assert!((reality(&[short], &[], 15)["timing"]["before"].f("mean") - 1.0).abs() < 1e-9, "a fall counts as a move in a short's favour");
    }

    #[test]
    fn tape_finds_price_near_publication_only() {
        let pts = [(1000, 10.0), (1200, 11.0), (1500, 12.0)];
        assert_eq!(crate::market::tape_lookup(&pts, 1250), Some(11.0));
        assert_eq!(crate::market::tape_lookup(&pts, 1150), Some(11.0), "up to 1 min after is fine");
        assert_eq!(crate::market::tape_lookup(&pts, 2000), None, "nothing within 5 min before");
    }

    #[test]
    fn edge_that_stops_working_is_not_proven() {
        let rows: Vec<Value> = (0..90).map(|i| row(&format!("s{i}"), "SPY", if i < 60 { 0.5 + (i % 5) as f64 * 0.05 } else { -0.4 })).collect();
        assert!(pick_proven(&rows, FREE).is_none());
    }
}
