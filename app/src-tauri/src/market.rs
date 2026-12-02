//! Market data: Finnhub quotes (free key) or synthetic demo prices for testing,
//! USD→EUR rate (ECB via frankfurter.dev), cached generic Finnhub GETs sharing a per-minute call budget.
use crate::store::Store;
use crate::util::*;
use chrono::{DateTime, TimeZone, Utc};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Quote {
    pub price: f64,
    pub prev_close: f64,
    pub time: DateTime<Utc>,
    pub fresh: bool,
}

/// Anything that gives prices (the real Market, or a fake in tests)
pub trait Prices: Send + Sync {
    fn quote(&self, ticker: &str) -> Option<Quote>;
    fn demo(&self) -> bool;
    fn available(&self) -> bool;
    fn finnhub(&self, _path: &str, _ttl: u64) -> Option<Value> {
        None
    }
    fn usd_to_eur(&self) -> f64 {
        0.92
    }
    /// A real price the app saw for this ticker close to `epoch`, if any.
    fn price_at(&self, _ticker: &str, _epoch: i64) -> Option<f64> {
        None
    }
}

const TAPE_KEEP_SEC: i64 = 8 * 3600;

/// Price at `epoch` from recorded (time, price) points: the last one up to 5 min before, or up to 1 min after.
/// shortcut: only tickers the app happened to quote around that time are covered; Finnhub's free plan has no history.
pub fn tape_lookup(points: &[(i64, f64)], epoch: i64) -> Option<f64> {
    points.iter().rev().find(|(t, _)| *t <= epoch + 60 && *t >= epoch - 300).map(|p| p.1)
}

const QUOTE_TTL: u64 = 15;
const MAX_CALLS_PER_MIN: usize = 50;
const FRESH_MINUTES: f64 = 10.0;

fn demo_base(t: &str) -> f64 {
    match t {
        "SPY" => 600.0,
        "QQQ" => 520.0,
        "XLE" => 90.0,
        "USO" => 75.0,
        "GLD" => 240.0,
        "TLT" => 90.0,
        "ITA" => 160.0,
        "LMT" => 480.0,
        "NVDA" => 140.0,
        "AAPL" => 230.0,
        "JETS" => 22.0,
        _ => 50.0 + (t.bytes().map(|b| b as u64).sum::<u64>() % 200) as f64,
    }
}

pub struct Market {
    store: Arc<Store>,
    cache: Mutex<HashMap<String, (Instant, Option<Quote>, Option<Value>)>>,
    calls: Mutex<Vec<Instant>>,
    fx: Mutex<(f64, Option<String>, Option<Instant>)>,
    demo_state: Mutex<HashMap<String, (f64, Instant)>>,
    tape: Mutex<HashMap<String, Vec<(i64, f64)>>>,
}

impl Market {
    pub fn new(store: Arc<Store>) -> Market {
        Market {
            store,
            cache: Mutex::new(HashMap::new()),
            calls: Mutex::new(vec![]),
            fx: Mutex::new((0.92, None, None)),
            demo_state: Mutex::new(HashMap::new()),
            tape: Mutex::new(HashMap::new()),
        }
    }

    fn take_call_slot(&self) -> bool {
        let mut c = self.calls.lock().unwrap();
        c.retain(|t| t.elapsed() < Duration::from_secs(60));
        if c.len() >= MAX_CALLS_PER_MIN {
            return false;
        }
        c.push(Instant::now());
        true
    }

    /// Random walk with slight mean reversion; "market" is always open in demo mode.
    fn demo_quote(&self, ticker: &str) -> Quote {
        let base = demo_base(ticker);
        let mut d = self.demo_state.lock().unwrap();
        let st = d.entry(ticker.to_string()).or_insert((base, Instant::now()));
        let steps = (st.1.elapsed().as_secs_f64() / 5.0).floor() as u64;
        for _ in 0..steps {
            let r: f64 = rand::random();
            st.0 *= 1.0 + (r - 0.5) * 0.004 + (base - st.0) / base * 0.001;
        }
        st.1 += Duration::from_secs(steps * 5);
        Quote { price: round(st.0, 2), prev_close: base, time: now(), fresh: true }
    }

    pub fn fx_info(&self) -> Value {
        let f = self.fx.lock().unwrap();
        json!({ "usd_eur": f.0, "date": f.1 })
    }
}

impl Prices for Market {
    fn demo(&self) -> bool {
        self.store.config().b("demo_prices")
    }

    fn available(&self) -> bool {
        self.demo() || !self.store.config().s("finnhub_key").is_empty()
    }

    fn quote(&self, ticker: &str) -> Option<Quote> {
        if self.demo() {
            return Some(self.demo_quote(ticker));
        }
        let key = self.store.config().s("finnhub_key");
        if key.is_empty() {
            return None;
        }
        if let Some((at, q, _)) = self.cache.lock().unwrap().get(ticker) {
            if at.elapsed() < Duration::from_secs(QUOTE_TTL) {
                return q.clone();
            }
        }
        if !self.take_call_slot() {
            return None;
        }
        let url = format!("https://finnhub.io/api/v1/quote?symbol={}", enc(ticker));
        match get(&url, &[("X-Finnhub-Token", key)], 25) {
            Ok(r) if r.code == 401 || r.code == 403 => {
                self.store.status("prices", json!({ "error": crate::tr!("Finnhub отклонил ключ или этот тикер недоступен на бесплатном тарифе") }));
                None
            }
            Ok(r) => {
                let d = r.json()?;
                if r.code != 200 || d.f("c") <= 0.0 {
                    return None;
                }
                let t = Utc.timestamp_opt(d.i("t"), 0).single().unwrap_or_else(now);
                let q = Quote { price: d.f("c"), prev_close: d.f("pc"), time: t, fresh: (now() - t).num_seconds() as f64 / 60.0 < FRESH_MINUTES };
                self.cache.lock().unwrap().insert(ticker.to_string(), (Instant::now(), Some(q.clone()), None));
                if q.fresh {
                    let mut tape = self.tape.lock().unwrap();
                    let list = tape.entry(ticker.to_string()).or_default();
                    if list.last().map(|l| l.0 < t.timestamp()).unwrap_or(true) {
                        list.push((t.timestamp(), q.price));
                    }
                    list.retain(|p| p.0 > t.timestamp() - TAPE_KEEP_SEC);
                }
                self.store.status("prices", json!({ "ok": true }));
                Some(q)
            }
            Err(e) => {
                self.store.status("prices", json!({ "error": e }));
                None
            }
        }
    }

    fn price_at(&self, ticker: &str, epoch: i64) -> Option<f64> {
        self.tape.lock().unwrap().get(ticker).and_then(|l| tape_lookup(l, epoch))
    }

    fn finnhub(&self, path: &str, ttl: u64) -> Option<Value> {
        let key = self.store.config().s("finnhub_key");
        if key.is_empty() {
            return None;
        }
        if let Some((at, _, v)) = self.cache.lock().unwrap().get(path) {
            if at.elapsed() < Duration::from_secs(ttl) {
                return v.clone();
            }
        }
        if !self.take_call_slot() {
            return None;
        }
        let r = get(&format!("https://finnhub.io/api/v1{path}"), &[("X-Finnhub-Token", key)], 25).ok();
        let d = r.filter(|r| r.code == 200).and_then(|r| r.json());
        self.cache.lock().unwrap().insert(path.to_string(), (Instant::now(), None, d.clone()));
        d
    }

    fn usd_to_eur(&self) -> f64 {
        let stale = { self.fx.lock().unwrap().2.map(|t| t.elapsed() > Duration::from_secs(3600)).unwrap_or(true) };
        if stale {
            let (code, d) = get_json("https://api.frankfurter.dev/v1/latest?base=USD&symbols=EUR", &[]);
            let mut f = self.fx.lock().unwrap();
            let rate = d.pointer("/rates/EUR").map(num).unwrap_or(0.0);
            if code == 200 && rate > 0.0 {
                *f = (rate, Some(d.s("date")), Some(Instant::now()));
            } else {
                f.2 = Some(Instant::now() - Duration::from_secs(3000)); // retry in ~10 min
            }
        }
        self.fx.lock().unwrap().0
    }
}
