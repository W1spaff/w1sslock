//! Shadow tests and experiments: every news signal is checked on real prices without money.
//! Price at the news, path every 3 minutes for an hour, results at 5/15/30/60 min after costs, with conditions.
//! 48 exit strategies with 95 % confidence intervals; only a strategy whose whole interval is above zero is "proven".
use crate::market::Prices;
use crate::store::Store;
use crate::terminal::Terminal;
use crate::trader::{cost_pct, rule_key};
use crate::util::*;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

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

pub struct Shadow {
    store: Arc<Store>,
    market: Arc<dyn Prices>,
    pub terminal: OnceLock<Arc<Terminal>>,
}

fn sh(s: &Value) -> &Value {
    s.get("shadow").unwrap_or(&Value::Null)
}

pub fn agg(rows: &[&Value]) -> Value {
    let n: f64 = rows.iter().map(|r| r.f("n")).sum();
    let sum: f64 = rows.iter().map(|r| r.f("sum")).sum();
    let wins: f64 = rows.iter().map(|r| r.f("wins")).sum();
    json!({ "n": n as i64, "avg": if n == 0.0 { 0.0 } else { round(sum / n, 3) }, "win_rate": if n == 0.0 { Value::Null } else { fnum(round(wins * 100.0 / n, 1)) } })
}

pub fn stats(rets: &[f64]) -> Value {
    let n = rets.len();
    if n == 0 {
        return json!({ "n": 0, "mean": 0.0, "lo": 0.0, "hi": 0.0, "win_rate": null, "significant": false });
    }
    let mean = rets.iter().sum::<f64>() / n as f64;
    let sd = if n > 1 { (rets.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / (n as f64 - 1.0)).sqrt() } else { 0.0 };
    let half = if n > 1 { 1.96 * sd / (n as f64).sqrt() } else { f64::INFINITY };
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
            for (k, d) in [("pending", json!([])), ("stats", json!({})), ("done", json!(0)), ("dropped", json!(0))] {
                o.entry(k).or_insert(d);
            }
        });
        Shadow { store, market, terminal: OnceLock::new() }
    }

    pub fn run_once(&self) {
        self.scan();
        self.fill();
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
                    pending.push(json!({
                        "id": id, "story": key, "headline": st.s("headline").chars().take(140).collect::<String>(),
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
            let path_due = mins <= (HORIZONS[3] + 2) as f64 && last_m.map(|m| mins - m >= PATH_STEP_MIN).unwrap_or(true);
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
            arr_mut(shv, "pending").retain(|r| r.s("id") != id);
            shv["dropped"] = json!(shv.i("dropped") + 1);
        });
    }

    fn finish(&self, mut x: Value) {
        let empty = x.get("out").and_then(|o| o.as_object()).map(|o| o.is_empty()).unwrap_or(true);
        if empty {
            return self.drop_one(&x.s("id"));
        }
        x["closed_at"] = json!(iso());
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
    pub fn rule_result(&self, rule: &str, horizon: i64) -> Value {
        self.store.read(|s| {
            let st = sh(s).pointer(&format!("/stats/{}", rule.replace('~', "~0").replace('/', "~1"))).cloned().unwrap_or(Value::Null);
            let h = horizon.to_string();
            let rows: Vec<&Value> = ["verified", "single"].iter().filter_map(|v| st.get(*v).and_then(|x| x.get(&h))).collect();
            agg(&rows)
        })
    }

    pub fn best_hold(&self, event: &str) -> Option<i64> {
        self.store.read(|s| {
            let stats = sh(s).get("stats").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let prefix = format!("{event}|");
            let mut best: Option<(i64, f64)> = None;
            for h in HORIZONS {
                let hs = h.to_string();
                let rows: Vec<&Value> = stats
                    .iter()
                    .filter(|(k, _)| k.starts_with(&prefix))
                    .flat_map(|(_, v)| {
                        let hs = &hs;
                        ["verified", "single"].iter().filter_map(move |var| v.get(*var).and_then(|x| x.get(hs))).collect::<Vec<_>>()
                    })
                    .collect();
                let a = agg(&rows);
                if a.i("n") >= MIN_SAMPLES * 2 && best.map(|b| a.f("avg") > b.1).unwrap_or(true) {
                    best = Some((h, a.f("avg")));
                }
            }
            best.filter(|b| b.1 > 0.0).map(|b| b.0)
        })
    }

    pub fn single_source_ok(&self) -> bool {
        let e = self.evidence();
        let s = &e["by_variant"]["single"]["15"];
        s.i("n") >= PROVEN_SAMPLES && s.f("avg") > 0.0
    }

    pub fn best_strategy(&self, event: &str) -> Option<Value> {
        let mut f = Map::new();
        f.insert("event".into(), json!(event));
        self.strategies(&Value::Object(f))
            .into_iter()
            .find(|x| x.i("n") >= PROVEN_SAMPLES && x.f("lo") > 0.0)
            .map(|s| slice(&s, &["hold", "tp", "sl", "mean", "n", "lo", "hi"]))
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

    pub fn strategies(&self, f: &Value) -> Vec<Value> {
        let cfg = self.store.config();
        let rows: Vec<Value> = self
            .samples(f)
            .into_iter()
            .filter(|x| !x.arr("path").is_empty() && x.get("out").and_then(|o| o.as_object()).map(|o| o.len()).unwrap_or(0) == HORIZONS.len())
            .collect();
        let mut out: Vec<Value> = vec![];
        for hold in HOLDS {
            for tp in TPS {
                for sl in SLS {
                    let rets: Vec<f64> = rows.iter().map(|x| Self::simulate(x, hold, tp, sl, 2.0 * cost_pct(&x.s("ticker"), &cfg))).collect();
                    let mut st = stats(&rets);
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

    pub fn evidence(&self) -> Value {
        self.store.read(|s| {
            let shv = sh(s);
            let stats: Vec<Value> = shv.get("stats").and_then(|v| v.as_object()).map(|o| o.values().cloned().collect()).unwrap_or_default();
            let pick = |vars: &[&str], h: i64| {
                let hs = h.to_string();
                let rows: Vec<&Value> = stats.iter().flat_map(|v| vars.iter().filter_map(|var| v.get(*var).and_then(|x| x.get(&hs))).collect::<Vec<_>>()).collect();
                agg(&rows)
            };
            let mut by_variant = Map::new();
            for v in ["verified", "single", "late"] {
                let mut m = Map::new();
                for h in HORIZONS {
                    m.insert(h.to_string(), pick(&[v], h));
                }
                by_variant.insert(v.into(), Value::Object(m));
            }
            let mut by_h = Map::new();
            for h in HORIZONS {
                by_h.insert(h.to_string(), pick(&["verified", "single"], h));
            }
            json!({ "by_variant": by_variant, "by_horizon": by_h, "samples": shv.i("done"), "pending": shv.arr("pending").len(), "dropped": shv.i("dropped") })
        })
    }

    pub fn table(&self) -> Vec<Value> {
        let mut rows: Vec<Value> = self.store.read(|s| {
            sh(s)
                .get("stats")
                .and_then(|v| v.as_object())
                .map(|o| {
                    o.iter()
                        .map(|(rule, v)| {
                            let p: Vec<&str> = rule.split('|').collect();
                            let mut r = json!({ "rule": rule, "event_type": p.first(), "ticker": p.get(1), "direction": p.get(2) });
                            for h in HORIZONS {
                                let hs = h.to_string();
                                let rows: Vec<&Value> =
                                    ["verified", "single", "late"].iter().filter_map(|var| v.get(*var).and_then(|x| x.get(&hs))).collect();
                                r[format!("h{h}")] = agg(&rows);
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
