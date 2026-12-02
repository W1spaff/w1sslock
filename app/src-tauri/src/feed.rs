//! Prices for the demo terminal /trade. Real data only:
//!   Binance (no key): crypto + PAXG — real bid/ask and candles; Finnhub: US stocks/ETFs — real last price, modelled spread,
//!   candles built from the app's own samples; Twelve Data (free key): gold, silver, FX — 800 requests/day budget.
//! Without data an instrument shows "no data" and cannot be traded.
use crate::market::Prices;
use crate::store::Store;
use crate::tr;
use crate::util::*;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub static INSTRUMENTS: LazyLock<Vec<(&'static str, Value)>> = LazyLock::new(|| {
    let c = |id: &str, name: &str, digits: i64| json!({ "src": "binance", "id": id, "name": name, "class": "crypto", "contract": 1, "leverage": 2, "digits": digits });
    let t = |id: &str, name: &str, class: &str, contract: i64, lev: i64, digits: i64, hs: f64| json!({ "src": "twelvedata", "id": id, "name": name, "class": class, "contract": contract, "leverage": lev, "digits": digits, "half_spread": hs });
    let s = |id: &str, name: &str| json!({ "src": "finnhub", "id": id, "name": name, "class": "stock", "contract": 100, "leverage": 5, "digits": 2 });
    vec![
        ("BTCUSD", c("BTCUSDT", "Bitcoin", 2)),
        ("ETHUSD", c("ETHUSDT", "Ethereum", 2)),
        ("SOLUSD", c("SOLUSDT", "Solana", 2)),
        ("BNBUSD", c("BNBUSDT", "BNB", 2)),
        ("XRPUSD", c("XRPUSDT", "XRP", 4)),
        ("ADAUSD", c("ADAUSDT", "Cardano", 4)),
        ("DOGEUSD", c("DOGEUSDT", "Dogecoin", 5)),
        ("LTCUSD", c("LTCUSDT", "Litecoin", 2)),
        ("PAXGUSD", c("PAXGUSDT", "PAX Gold (токен золота)", 2)),
        ("XAUUSD", t("XAU/USD", "Золото", "metal", 100, 20, 2, 0.15)),
        ("XAGUSD", t("XAG/USD", "Серебро", "metal", 5000, 10, 3, 0.015)),
        ("EURUSD", t("EUR/USD", "Евро / доллар", "forex", 100_000, 30, 5, 0.00006)),
        ("GBPUSD", t("GBP/USD", "Фунт / доллар", "forex", 100_000, 30, 5, 0.00008)),
        ("AUDUSD", t("AUD/USD", "Австралийский доллар / доллар", "forex", 100_000, 20, 5, 0.00008)),
        ("AAPL", s("AAPL", "Apple")),
        ("MSFT", s("MSFT", "Microsoft")),
        ("NVDA", s("NVDA", "NVIDIA")),
        ("TSLA", s("TSLA", "Tesla")),
        ("AMZN", s("AMZN", "Amazon")),
        ("GOOGL", s("GOOGL", "Alphabet")),
        ("META", s("META", "Meta")),
        ("SPY", s("SPY", "S&P 500 ETF")),
        ("QQQ", s("QQQ", "Nasdaq 100 ETF")),
        ("GLD", s("GLD", "Gold ETF")),
    ]
});

pub fn spec(sym: &str) -> Option<Value> {
    INSTRUMENTS.iter().find(|(s, _)| *s == sym).map(|(_, v)| v.clone())
}

pub fn timeframe(tf: &str) -> Option<i64> {
    Some(match tf {
        "M1" => 60,
        "M5" => 300,
        "M15" => 900,
        "M30" => 1800,
        "H1" => 3600,
        "H4" => 14_400,
        "D1" => 86_400,
        "W1" => 604_800,
        _ => return None,
    })
}

fn binance_tf(tf: &str) -> &'static str {
    match tf {
        "M1" => "1m",
        "M5" => "5m",
        "M15" => "15m",
        "M30" => "30m",
        "H1" => "1h",
        "H4" => "4h",
        "D1" => "1d",
        _ => "1w",
    }
}

fn twelve_tf(tf: &str) -> &'static str {
    match tf {
        "M1" => "1min",
        "M5" => "5min",
        "M15" => "15min",
        "M30" => "30min",
        "H1" => "1h",
        "H4" => "4h",
        "D1" => "1day",
        _ => "1week",
    }
}

pub const TWELVE_DAILY_BUDGET: i64 = 760;
const STOCK_HALF_SPREAD: f64 = 0.0001;
const TICKS_KEEP: usize = 30_000;

fn no_data(note: String) -> Value {
    json!({ "tradable": false, "note": note })
}

pub struct Feed {
    store: Arc<Store>,
    market: Arc<dyn Prices>,
    cache: Mutex<HashMap<String, (Instant, Value)>>,
    pub errors: Mutex<Map<String, Value>>,
    ticks_path: PathBuf,
    ticks: Mutex<HashMap<String, Vec<(i64, f64)>>>,
    ticks_saved: Mutex<Instant>,
    /// tests: fixed quotes instead of the network
    pub fake: Mutex<Option<HashMap<String, Value>>>,
}

impl Feed {
    pub fn new(store: Arc<Store>, market: Arc<dyn Prices>, ticks_path: PathBuf) -> Self {
        let ticks: HashMap<String, Vec<(i64, f64)>> = std::fs::read_to_string(&ticks_path)
            .ok()
            .and_then(|s| serde_json::from_str::<HashMap<String, Vec<(f64, f64)>>>(&s).ok())
            .map(|m| m.into_iter().map(|(k, v)| (k, v.into_iter().map(|(a, b)| (a as i64, b)).collect())).collect())
            .unwrap_or_default();
        Feed {
            store,
            market,
            cache: Mutex::new(HashMap::new()),
            errors: Mutex::new(Map::new()),
            ticks_path,
            ticks: Mutex::new(ticks),
            ticks_saved: Mutex::new(Instant::now()),
            fake: Mutex::new(None),
        }
    }

    fn twelve_key(&self) -> String {
        self.store.config().s("twelvedata_key")
    }

    fn cached(&self, key: &str, ttl: u64, f: impl FnOnce() -> Result<Value, String>) -> Result<Value, String> {
        if let Some((at, v)) = self.cache.lock().unwrap().get(key) {
            if at.elapsed() < Duration::from_secs(ttl) {
                return Ok(v.clone());
            }
        }
        let v = f()?;
        self.cache.lock().unwrap().insert(key.to_string(), (Instant::now(), v.clone()));
        Ok(v)
    }

    /// focus: symbols needing fresh prices (chart, positions, orders); the rest of a list may be minutes old
    pub fn quotes(&self, symbols: &[String], focus: Option<&[String]>) -> Map<String, Value> {
        if let Some(f) = self.fake.lock().unwrap().as_ref() {
            return symbols.iter().map(|s| (s.clone(), f.get(s).cloned().unwrap_or_else(|| no_data(tr!("нет данных"))))).collect();
        }
        let symbols: Vec<String> = symbols.iter().filter(|s| spec(s).is_some()).cloned().collect();
        let focus: Vec<String> = focus.map(|f| f.to_vec()).unwrap_or_else(|| symbols.clone());
        let mut out = Map::new();
        let src = |s: &String| spec(s).map(|v| v.s("src")).unwrap_or_default();
        let binance: Vec<String> = symbols.iter().filter(|s| src(s) == "binance").cloned().collect();
        if !binance.is_empty() {
            out.extend(self.binance_quotes(&binance));
        }
        for s in symbols.iter().filter(|s| src(s) == "finnhub") {
            out.insert(s.clone(), self.finnhub_quote(s));
        }
        let twelve: Vec<String> = symbols.iter().filter(|s| src(s) == "twelvedata").cloned().collect();
        if !twelve.is_empty() {
            out.extend(self.twelve_quotes(&twelve, &focus));
        }
        for s in &symbols {
            out.entry(s.clone()).or_insert_with(|| no_data(tr!("нет данных")));
        }
        out
    }

    pub fn quote(&self, sym: &str) -> Value {
        self.quotes(&[sym.to_string()], None).remove(sym).unwrap_or_else(|| no_data(tr!("нет данных")))
    }

    /// [[epoch, open, high, low, close], ...] oldest first + where they come from
    pub fn candles(&self, sym: &str, tf: &str, limit: usize) -> Result<Value, String> {
        let sp = spec(sym).ok_or_else(|| tr!("Неизвестный инструмент"))?;
        let step = timeframe(tf).ok_or_else(|| tr!("Неизвестный таймфрейм"))?;
        let limit = limit.clamp(10, 1000);
        match sp.s("src").as_str() {
            "binance" => {
                let bars = self.cached(&format!("kl:{sym}:{tf}"), if tf == "M1" { 5 } else { 20 }, || {
                    let url = format!("https://api.binance.com/api/v3/klines?symbol={}&interval={}&limit={limit}", sp.s("id"), binance_tf(tf));
                    let (code, d) = get_json(&url, &[]);
                    let arr = d.as_array().filter(|_| code == 200).ok_or(format!("Binance HTTP {code}"))?;
                    Ok(Value::Array(
                        arr.iter().map(|k| json!([k[0].as_i64().unwrap_or(0) / 1000, num(&k[1]), num(&k[2]), num(&k[3]), num(&k[4])])).collect(),
                    ))
                })?;
                Ok(json!({ "bars": bars, "source": "Binance", "note": null }))
            }
            "twelvedata" => {
                if self.twelve_key().is_empty() {
                    return Ok(json!({ "bars": [], "source": "Twelve Data", "note": tr!("Нужен бесплатный ключ Twelve Data (Настройки)") }));
                }
                let ttl = match tf {
                    "M1" => 60,
                    "M5" => 120,
                    "M15" => 300,
                    _ => 600,
                };
                let key = self.twelve_key();
                let bars = self.cached(&format!("td:{sym}:{tf}"), ttl, || {
                    if !self.twelve_spend(1) {
                        return Err(tr!("Дневной лимит Twelve Data исчерпан — данные обновятся завтра"));
                    }
                    let url = format!(
                        "https://api.twelvedata.com/time_series?symbol={}&interval={}&outputsize={limit}&timezone=UTC&apikey={}",
                        enc(&sp.s("id")),
                        twelve_tf(tf),
                        enc(&key)
                    );
                    let (code, d) = get_json(&url, &[]);
                    if code != 200 || !d.has("values") {
                        return Err(if d.has("message") {
                            format!("Twelve Data: {}", d.s("message").chars().take(120).collect::<String>())
                        } else {
                            format!("Twelve Data HTTP {code}")
                        });
                    }
                    let mut v: Vec<Value> = d
                        .arr("values")
                        .iter()
                        .map(|x| {
                            json!([
                                parse_time(&format!("{} UTC", x.s("datetime"))).map(|t| t.timestamp()).unwrap_or(0),
                                x.f("open"),
                                x.f("high"),
                                x.f("low"),
                                x.f("close")
                            ])
                        })
                        .collect();
                    v.reverse();
                    Ok(Value::Array(v))
                })?;
                Ok(json!({ "bars": bars, "source": "Twelve Data", "note": null }))
            }
            _ => Ok(json!({ "bars": self.tick_candles(sym, step, limit), "source": "Finnhub",
                           "note": tr!("Свечи построены приложением из собственных замеров цены (каждую минуту, пока биржа открыта) — история начинается с момента запуска") })),
        }
    }

    /// once a minute: one Finnhub price per stock (for stock candles)
    pub fn sample_stocks(&self) {
        for (sym, sp) in INSTRUMENTS.iter() {
            if sp.s("src") != "finnhub" {
                continue;
            }
            if let Some(q) = self.market.quote(&sp.s("id")) {
                if q.fresh && q.price > 0.0 && !self.market.demo() {
                    self.add_tick(sym, chrono::Utc::now().timestamp(), q.price);
                }
            }
        }
        if self.ticks_saved.lock().unwrap().elapsed() > Duration::from_secs(300) {
            self.save_ticks();
        }
    }

    pub fn add_tick(&self, sym: &str, epoch: i64, price: f64) {
        let mut t = self.ticks.lock().unwrap();
        let list = t.entry(sym.to_string()).or_default();
        if list.last().map(|l| l.0 != epoch).unwrap_or(true) {
            list.push((epoch, price));
        }
        if list.len() > TICKS_KEEP {
            let x = list.len() - TICKS_KEEP;
            list.drain(0..x);
        }
    }

    pub fn save_ticks(&self) {
        let data = { serde_json::to_string(&*self.ticks.lock().unwrap()).unwrap_or_default() };
        let tmp = self.ticks_path.with_extension("json.tmp");
        if std::fs::write(&tmp, data).is_ok() {
            let _ = std::fs::rename(&tmp, &self.ticks_path);
        }
        *self.ticks_saved.lock().unwrap() = Instant::now();
    }

    pub fn twelve_status(&self) -> Value {
        let day = chrono::Utc::now().format("%F").to_string();
        let used = self.store.read(|s| s.pointer(&format!("/mt/twelve/{day}")).map(num).unwrap_or(0.0) as i64);
        json!({ "key": !self.twelve_key().is_empty(), "used_today": used, "budget": TWELVE_DAILY_BUDGET })
    }

    fn tick_candles(&self, sym: &str, step: i64, limit: usize) -> Vec<Value> {
        let ticks = self.ticks.lock().unwrap().get(sym).cloned().unwrap_or_default();
        let mut bars: Vec<[f64; 5]> = vec![];
        for (t, p) in ticks {
            let start = (t - t.rem_euclid(step)) as f64;
            match bars.last_mut() {
                Some(b) if b[0] == start => {
                    b[2] = b[2].max(p);
                    b[3] = b[3].min(p);
                    b[4] = p;
                }
                _ => bars.push([start, p, p, p, p]),
            }
        }
        let n = bars.len();
        bars[n.saturating_sub(limit)..].iter().map(|b| json!([b[0] as i64, b[1], b[2], b[3], b[4]])).collect()
    }

    fn binance_quotes(&self, symbols: &[String]) -> Map<String, Value> {
        let mut ids: Vec<String> = symbols.iter().filter_map(|s| spec(s)).map(|v| v.s("id")).collect();
        ids.sort();
        let enc_ids = enc(&serde_json::to_string(&ids).unwrap_or_default());
        let joined = ids.join("");
        let books = self.cached(&format!("bk:{joined}"), 1, || {
            let (code, d) = get_json(&format!("https://api.binance.com/api/v3/ticker/bookTicker?symbols={enc_ids}"), &[]);
            let arr = d.as_array().filter(|_| code == 200).ok_or(format!("Binance HTTP {code}"))?;
            Ok(Value::Object(arr.iter().map(|x| (x.s("symbol"), x.clone())).collect()))
        });
        let books = match books {
            Ok(b) => b,
            Err(e) => {
                self.errors.lock().unwrap().insert("binance".into(), json!(e));
                return symbols.iter().map(|s| (s.clone(), no_data(tr!("нет связи с Binance")))).collect();
            }
        };
        let days = self
            .cached(&format!("24:{joined}"), 20, || {
                let (code, d) = get_json(&format!("https://api.binance.com/api/v3/ticker/24hr?symbols={enc_ids}"), &[]);
                let arr = d.as_array().filter(|_| code == 200).ok_or(format!("Binance HTTP {code}"))?;
                Ok(Value::Object(arr.iter().map(|x| (x.s("symbol"), x.clone())).collect()))
            })
            .unwrap_or(json!({}));
        let now_iso = iso();
        symbols
            .iter()
            .map(|s| {
                let id = spec(s).map(|v| v.s("id")).unwrap_or_default();
                let Some(b) = books.get(&id) else { return (s.clone(), no_data(tr!("нет данных"))) };
                let d = days.get(&id).cloned().unwrap_or(Value::Null);
                let (bid, ask) = (b.f("bidPrice"), b.f("askPrice"));
                let opt = |k: &str| if d.has(k) { fnum(d.f(k)) } else { Value::Null };
                (s.clone(), json!({ "bid": bid, "ask": ask, "last": (bid + ask) / 2.0, "change_pct": opt("priceChangePercent"), "high": opt("highPrice"),
                                    "low": opt("lowPrice"), "time": now_iso, "source": "Binance", "spread_real": true, "tradable": bid > 0.0 && ask > 0.0 }))
            })
            .collect()
    }

    fn finnhub_quote(&self, sym: &str) -> Value {
        if self.market.demo() {
            return no_data(tr!("Включены демо-цены — выключите их в Настройках"));
            // random demo prices are never shown as market prices
        }
        if !self.market.available() {
            return no_data(tr!("Нужен ключ Finnhub (Настройки)"));
        }
        let id = spec(sym).map(|v| v.s("id")).unwrap_or_default();
        let key = format!("fq:{sym}");
        let q = self
            .cached(&key, 20, || {
                let q = self.market.quote(&id).ok_or("no quote")?;
                Ok(json!({ "price": q.price, "prev_close": q.prev_close, "time": iso_at(q.time), "fresh": q.fresh }))
            })
            .ok()
            .or_else(|| self.cache.lock().unwrap().get(&key).map(|x| x.1.clone()));
        let Some(q) = q else { return no_data(tr!("нет данных")) };
        let p = q.f("price");
        let half = (p * STOCK_HALF_SPREAD).max(0.01);
        let fresh = q.b("fresh");
        json!({ "bid": round(p - half, 2), "ask": round(p + half, 2), "last": p,
                "change_pct": if q.f("prev_close") > 0.0 { fnum(round((p / q.f("prev_close") - 1.0) * 100.0, 2)) } else { Value::Null },
                "time": q.s("time"), "source": "Finnhub", "spread_real": false, "tradable": fresh,
                "note": if fresh { Value::Null } else { json!(tr!("биржа закрыта")) } })
    }

    /// Free plan: 800 requests a day. Focused symbols refresh every 2 min, the rest every 15 min, closed markets every 30 min.
    fn twelve_quotes(&self, symbols: &[String], focus: &[String]) -> Map<String, Value> {
        if self.twelve_key().is_empty() {
            return symbols.iter().map(|s| (s.clone(), no_data(tr!("Нужен бесплатный ключ Twelve Data (Настройки)")))).collect();
        }
        let stale: Vec<String> = symbols
            .iter()
            .filter(|s| match self.cache.lock().unwrap().get(&format!("tq:{s}")) {
                None => true,
                Some((at, v)) => {
                    let age = at.elapsed().as_secs();
                    if !v.b("tradable") {
                        age > 1800
                    } else {
                        age > if focus.contains(s) { 120 } else { 900 }
                    }
                }
            })
            .cloned()
            .collect();
        if !stale.is_empty() {
            self.fetch_twelve(&stale);
        }
        symbols
            .iter()
            .map(|s| match self.cache.lock().unwrap().get(&format!("tq:{s}")) {
                Some((_, v)) => (s.clone(), v.clone()),
                None => {
                    let e =
                        self.errors.lock().unwrap().get("twelvedata").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| tr!("нет данных"));
                    (s.clone(), no_data(e))
                }
            })
            .collect()
    }

    fn fetch_twelve(&self, symbols: &[String]) {
        if !self.twelve_spend(symbols.len() as i64) {
            return;
        }
        let ids: Vec<String> = symbols.iter().filter_map(|s| spec(s)).map(|v| v.s("id")).collect();
        let url = format!("https://api.twelvedata.com/quote?symbol={}&apikey={}", enc(&ids.join(",")), enc(&self.twelve_key()));
        let (code, d) = get_json(&url, &[]);
        if code != 200 || !d.is_object() {
            self.errors.lock().unwrap().insert("twelvedata".into(), json!(format!("Twelve Data HTTP {code}")));
            return;
        }
        if d.s("status") == "error" {
            self.errors
                .lock()
                .unwrap()
                .insert("twelvedata".into(), json!(format!("Twelve Data: {}", d.s("message").chars().take(120).collect::<String>())));
            return;
        }
        for s in symbols {
            let sp = spec(s).unwrap();
            let x = if symbols.len() == 1 { d.clone() } else { d.get(&sp.s("id")).cloned().unwrap_or(Value::Null) };
            if !x.has("close") {
                continue;
            }
            let p = x.f("close");
            let half = sp.f("half_spread");
            let digits = sp.i("digits") as i32;
            let open = x.get("is_market_open") != Some(&json!(false));
            let opt = |k: &str| if x.has(k) { fnum(x.f(k)) } else { Value::Null };
            let time = if x.has("timestamp") { chrono::DateTime::from_timestamp(x.i("timestamp"), 0).map(iso_at).unwrap_or_else(iso) } else { iso() };
            let v = json!({ "bid": round(p - half, digits), "ask": round(p + half, digits), "last": p,
                            "change_pct": if x.has("percent_change") { fnum(round(x.f("percent_change"), 2)) } else { Value::Null },
                            "high": opt("high"), "low": opt("low"), "time": time, "source": "Twelve Data", "spread_real": false, "tradable": open,
                            "note": if open { Value::Null } else { json!(tr!("рынок закрыт")) } });
            self.cache.lock().unwrap().insert(format!("tq:{s}"), (Instant::now(), v));
        }
        self.errors.lock().unwrap().remove("twelvedata");
    }

    /// daily request budget (kept in the state so a restart does not reset it)
    fn twelve_spend(&self, n: i64) -> bool {
        let day = chrono::Utc::now().format("%F").to_string();
        let ok = self.store.with(|s| {
            let mt = obj_mut(s, "mt");
            let t = mt.entry("twelve").or_insert_with(|| json!({}));
            if let Some(o) = t.as_object_mut() {
                o.retain(|k, _| *k == day);
                let used = o.get(&day).map(num).unwrap_or(0.0) as i64;
                if used + n <= TWELVE_DAILY_BUDGET {
                    o.insert(day.clone(), json!(used + n));
                    return true;
                }
            }
            false
        });
        if !ok {
            self.errors.lock().unwrap().insert("twelvedata".into(), json!(tr!("Дневной лимит Twelve Data исчерпан — данные обновятся завтра")));
        }
        ok
    }
}
