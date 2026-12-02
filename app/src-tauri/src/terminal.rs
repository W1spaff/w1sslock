//! Trading-terminal data: economic calendar (ForexFactory), earnings calendar (Finnhub),
//! market overview, market mood (calm/normal/stress), world exchange sessions with daylight saving.
use crate::market::Prices;
use crate::store::Store;
use crate::util::*;
use chrono::{DateTime, Datelike, Duration as CDur, NaiveDate, TimeZone, Timelike, Utc, Weekday};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const OVERVIEW: &[(&str, &[&str])] = &[
    ("indices", &["SPY", "QQQ", "DIA", "IWM"]),
    ("sectors", &["XLK", "XLF", "XLE", "XLV", "XLY", "XLP", "XLI", "XLB", "XLU", "XLRE", "XLC"]),
    ("commodities", &["GLD", "SLV", "USO", "UNG", "DBA"]),
    ("bonds", &["TLT", "IEF", "SHY"]),
    ("world", &["EWG", "EWJ", "FXI", "EEM"]),
    ("crypto", &["IBIT", "COIN"]),
    ("fear", &["VIXY"]),
];

pub const NAMES: &[(&str, &str)] = &[
    ("SPY", "S&P 500"),
    ("QQQ", "Nasdaq 100"),
    ("DIA", "Dow Jones"),
    ("IWM", "Russell 2000"),
    ("XLK", "Технологии"),
    ("XLF", "Финансы"),
    ("XLE", "Энергетика"),
    ("XLV", "Здравоохранение"),
    ("XLY", "Потребительский (циклич.)"),
    ("XLP", "Потребительский (базовый)"),
    ("XLI", "Промышленность"),
    ("XLB", "Материалы"),
    ("XLU", "Коммунальные"),
    ("XLRE", "Недвижимость"),
    ("XLC", "Связь и медиа"),
    ("GLD", "Золото"),
    ("SLV", "Серебро"),
    ("USO", "Нефть"),
    ("UNG", "Газ"),
    ("DBA", "Агро"),
    ("TLT", "Облигации США 20+ лет"),
    ("IEF", "Облигации США 7–10 лет"),
    ("SHY", "Облигации США 1–3 года"),
    ("EWG", "Германия"),
    ("EWJ", "Япония"),
    ("FXI", "Китай"),
    ("EEM", "Развивающиеся рынки"),
    ("IBIT", "Биткоин"),
    ("COIN", "Coinbase"),
    ("VIXY", "Индикатор страха (VIX)"),
];

const SESSIONS: &[(&str, &str, i64, i64)] = &[
    ("Токио", "jp", 540, 930),
    ("Шанхай", "cn", 570, 900),
    ("Франкфурт", "eu", 540, 1050),
    ("Лондон", "uk", 480, 990),
    ("Нью-Йорк", "us", 570, 960),
];

pub fn groups_json() -> Value {
    let mut m = Map::new();
    for (g, l) in OVERVIEW {
        m.insert(g.to_string(), json!(l));
    }
    Value::Object(m)
}

pub fn names_json() -> Value {
    let mut m = Map::new();
    for (k, v) in NAMES {
        m.insert(k.to_string(), json!(v));
    }
    Value::Object(m)
}

pub struct Terminal {
    store: Arc<Store>,
    market: Arc<dyn Prices>,
    cache: Mutex<HashMap<&'static str, (Instant, Value)>>,
    /// tests can set the calendars directly
    pub fake_events: Mutex<Option<Vec<Value>>>,
    pub fake_earnings: Mutex<Option<Vec<Value>>>,
    pub fake_regime: Mutex<Option<String>>,
}

impl Terminal {
    pub fn new(store: Arc<Store>, market: Arc<dyn Prices>) -> Self {
        Terminal {
            store,
            market,
            cache: Mutex::new(HashMap::new()),
            fake_events: Mutex::new(None),
            fake_earnings: Mutex::new(None),
            fake_regime: Mutex::new(None),
        }
    }

    fn cached(&self, key: &'static str, ttl: u64, force: bool, f: impl FnOnce() -> Option<Value>) -> Option<Value> {
        if !force {
            if let Some((at, v)) = self.cache.lock().unwrap().get(key) {
                if at.elapsed() < Duration::from_secs(ttl) && !v.is_null() {
                    return Some(v.clone());
                }
            }
        }
        match f() {
            Some(v) if !v.is_null() => {
                self.cache.lock().unwrap().insert(key, (Instant::now(), v.clone()));
                Some(v)
            }
            _ => self.cache.lock().unwrap().get(key).map(|x| x.1.clone()),
        }
    }

    /// ForexFactory weekly feed; it allows very few requests: keep the last copy and refresh at most once an hour.
    pub fn economic(&self, force: bool) -> Vec<Value> {
        if let Some(e) = self.fake_events.lock().unwrap().clone() {
            return e;
        }
        let v = self.cached("econ", 3600, force, || {
            let saved = self.store.read(|s| s.get("econ_calendar").cloned());
            if let Some(sv) = &saved {
                if !force && minutes_since(&sv.s("at")) < 60.0 {
                    return sv.get("events").cloned();
                }
            }
            let (code, d) = get_json("https://nfs.faireconomy.media/ff_calendar_thisweek.json", &[]);
            let Some(arr) = d.as_array().filter(|_| code == 200) else { return saved.and_then(|s| s.get("events").cloned()) };
            let mut events: Vec<Value> = arr
                .iter()
                .filter_map(|e| {
                    let t = parse_time(&e.s("date"))?;
                    Some(json!({ "time": iso_at(t), "country": e.s("country"), "title": e.s("title"), "impact": e.s("impact").to_lowercase(),
                                 "forecast": e.s("forecast"), "previous": e.s("previous") }))
                })
                .collect();
            events.sort_by(|a, b| a.s("time").cmp(&b.s("time")));
            let ev = Value::Array(events);
            let ev2 = ev.clone();
            self.store.with(|s| s["econ_calendar"] = json!({ "at": iso(), "events": ev2 }));
            Some(ev)
        });
        v.and_then(|x| x.as_array().cloned()).unwrap_or_default()
    }

    /// High-impact USD/EUR release within ± minutes
    pub fn big_event_near(&self, minutes: f64) -> Option<Value> {
        self.economic(false).into_iter().find(|e| {
            e.s("impact") == "high"
                && ["USD", "EUR"].contains(&e.s("country").as_str())
                && parse_time(&e.s("time")).map(|t| ((t - now()).num_seconds() as f64 / 60.0).abs() <= minutes).unwrap_or(false)
        })
    }

    /// Next release the trader pauses for
    pub fn next_big_event(&self) -> Option<Value> {
        let cutoff = now() - CDur::minutes(15);
        self.economic(false).into_iter().find(|e| {
            e.s("impact") == "high"
                && ["USD", "EUR"].contains(&e.s("country").as_str())
                && parse_time(&e.s("time")).map(|t| t >= cutoff).unwrap_or(false)
        })
    }

    pub fn earnings(&self) -> Vec<Value> {
        if let Some(e) = self.fake_earnings.lock().unwrap().clone() {
            return e;
        }
        let v = self.cached("earn", 6 * 3600, false, || {
            if self.store.config().s("finnhub_key").is_empty() {
                return None;
            }
            let from = chrono::Local::now().format("%Y-%m-%d");
            let to = (chrono::Local::now() + CDur::days(7)).format("%Y-%m-%d");
            let d = self.market.finnhub(&format!("/calendar/earnings?from={from}&to={to}"), 6 * 3600)?;
            Some(Value::Array(
                d.arr("earningsCalendar")
                    .iter()
                    .map(|e| json!({ "ticker": e.s("symbol"), "date": e.s("date"), "hour": e.get("hour"), "eps_estimate": e.get("epsEstimate"), "revenue_estimate": e.get("revenueEstimate") }))
                    .collect(),
            ))
        });
        v.and_then(|x| x.as_array().cloned()).unwrap_or_default()
    }

    pub fn earnings_today(&self, ticker: &str) -> bool {
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        self.earnings().iter().any(|e| e.s("ticker") == ticker && e.s("date") == today)
    }

    /// Day change of every overview instrument (6 parallel requests; cached 60 s)
    pub fn overview(&self) -> Value {
        self.cached("overview", 60, false, || {
            let all: Vec<&str> = OVERVIEW.iter().flat_map(|(_, l)| l.iter().copied()).collect();
            let res: Mutex<HashMap<String, Value>> = Mutex::new(HashMap::new());
            let next = AtomicUsize::new(0);
            std::thread::scope(|sc| {
                for _ in 0..6 {
                    sc.spawn(|| loop {
                        let i = next.fetch_add(1, Ordering::SeqCst);
                        let Some(t) = all.get(i) else { break };
                        let v = self.market.quote(t).map(|q| {
                            json!({ "price": q.price, "change_pct": if q.prev_close > 0.0 { fnum(round((q.price / q.prev_close - 1.0) * 100.0, 2)) } else { Value::Null } })
                        });
                        res.lock().unwrap().insert(t.to_string(), v.unwrap_or(Value::Null));
                    });
                }
            });
            let r = res.into_inner().unwrap();
            let mut m = Map::new();
            for t in all {
                m.insert(t.to_string(), r.get(t).cloned().unwrap_or(Value::Null));
            }
            Some(Value::Object(m))
        })
        .unwrap_or(json!({}))
    }

    /// calm | normal | stress (fear gauge and the S&P 500 today) | unknown
    pub fn regime(&self) -> String {
        if let Some(r) = self.fake_regime.lock().unwrap().clone() {
            return r;
        }
        let o = self.overview();
        Self::regime_from(o.pointer("/VIXY/change_pct").and_then(|v| v.as_f64()), o.pointer("/SPY/change_pct").and_then(|v| v.as_f64()))
    }

    pub fn regime_from(vix: Option<f64>, spy: Option<f64>) -> String {
        if vix.is_none() && spy.is_none() {
            return "unknown".into();
        }
        let (v, s) = (vix.unwrap_or(0.0), spy.unwrap_or(0.0));
        if v >= 8.0 || s <= -2.0 {
            "stress".into()
        } else if v <= -3.0 && s >= 0.0 {
            "calm".into()
        } else {
            "normal".into()
        }
    }

    pub fn market_status(&self) -> Value {
        self.cached("status", 60, false, || {
            self.market.finnhub("/stock/market-status?exchange=US", 60).map(|d| slice(&d, &["isOpen", "session", "holiday"]))
        })
        .unwrap_or(Value::Null)
    }

    pub fn sessions(&self) -> Vec<Value> {
        let n = Utc::now();
        SESSIONS
            .iter()
            .map(|(name, zone, open, close)| {
                let local = n + CDur::seconds(utc_offset(zone, n));
                let mins = (local.hour() * 60 + local.minute()) as i64;
                let weekday = !matches!(local.weekday(), Weekday::Sat | Weekday::Sun);
                let is_open = weekday && mins >= *open && mins < *close;
                let to_change = if is_open {
                    json!(close - mins)
                } else if weekday && mins < *open {
                    json!(open - mins)
                } else {
                    Value::Null
                };
                json!({ "name": crate::tr!(name), "open": is_open, "local_time": local.format("%H:%M").to_string(),
                        "opens_at": format!("{:02}:{:02}", open / 60, open % 60), "closes_at": format!("{:02}:{:02}", close / 60, close % 60),
                        "minutes_to_change": to_change })
            })
            .collect()
    }
}

fn nth_sunday(year: i32, month: u32, n: i64) -> DateTime<Utc> {
    let mut d = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    while d.weekday() != Weekday::Sun {
        d = d.succ_opt().unwrap();
    }
    Utc.from_utc_datetime(&(d + CDur::days((n - 1) * 7)).and_hms_opt(0, 0, 0).unwrap())
}

fn last_sunday(year: i32, month: u32) -> DateTime<Utc> {
    let (y, m) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let mut d = NaiveDate::from_ymd_opt(y, m, 1).unwrap().pred_opt().unwrap();
    while d.weekday() != Weekday::Sun {
        d = d.pred_opt().unwrap();
    }
    Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
}

fn us_dst(t: DateTime<Utc>) -> bool {
    t >= nth_sunday(t.year(), 3, 2) + CDur::hours(7) && t < nth_sunday(t.year(), 11, 1) + CDur::hours(6)
}

fn eu_dst(t: DateTime<Utc>) -> bool {
    t >= last_sunday(t.year(), 3) + CDur::hours(1) && t < last_sunday(t.year(), 10) + CDur::hours(1)
}

/// seconds east of UTC, with US and EU/UK daylight saving
pub fn utc_offset(zone: &str, t: DateTime<Utc>) -> i64 {
    match zone {
        "jp" => 9 * 3600,
        "cn" => 8 * 3600,
        "us" => (if us_dst(t) { -4 } else { -5 }) * 3600,
        "uk" => (if eu_dst(t) { 1 } else { 0 }) * 3600,
        "eu" => (if eu_dst(t) { 2 } else { 1 }) * 3600,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dst_and_regime() {
        assert_eq!(utc_offset("us", Utc.with_ymd_and_hms(2026, 7, 15, 15, 0, 0).unwrap()) / 3600, -4);
        assert_eq!(utc_offset("us", Utc.with_ymd_and_hms(2026, 12, 1, 15, 0, 0).unwrap()) / 3600, -5);
        assert_eq!(utc_offset("eu", Utc.with_ymd_and_hms(2026, 7, 15, 0, 0, 0).unwrap()) / 3600, 2);
        assert_eq!(utc_offset("uk", Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()), 0);
        assert_eq!(Terminal::regime_from(Some(10.0), Some(-1.0)), "stress");
        assert_eq!(Terminal::regime_from(Some(-5.0), Some(1.0)), "calm");
        assert_eq!(Terminal::regime_from(Some(1.0), Some(-2.5)), "stress");
        assert_eq!(Terminal::regime_from(None, None), "unknown");
    }
}
