//! Strategy lab: other ways to invest, compared side by side on REAL prices and rates —
//! virtual money only. Every strategy gets the same virtual 10 000 EUR and is valued with real data; if a source
//! has no data the strategy waits — nothing is invented. P2P/deposits are tracked from the user's entries (ManualAssets).
use crate::finance::Rates;
use crate::market::Prices;
use crate::store::Store;
use crate::tr;
use crate::trader::{cost_pct, Trader};
use crate::util::*;
use chrono::{Local, NaiveDate};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

pub const START_CAPITAL: f64 = 10_000.0;
const SNAPSHOT_MIN: i64 = 30;
const KEEP_POINTS: usize = 12_000;
const RATES_EVERY: i64 = 6 * 3600;

pub struct Def {
    pub id: &'static str,
    pub name: &'static str,
    pub risk: &'static str,
    pub link: bool,
    pub rebalance: bool,
    pub weights: &'static [(&'static str, f64)],
    pub about: &'static str,
}

pub const STRATEGIES: &[Def] = &[
    Def {
        id: "news_trader",
        name: "Новостной трейдер (это приложение)",
        risk: "высокий",
        link: true,
        rebalance: false,
        weights: &[],
        about: "Автоматические короткие сделки по проверенным новостям. Результат — виртуальный счёт автотрейдера с момента старта сравнения.",
    },
    Def {
        id: "sp500",
        name: "Индекс S&P 500",
        risk: "средний–высокий",
        link: false,
        rebalance: false,
        weights: &[("SPY", 1.0)],
        about: "Купить и держать 500 крупнейших компаний США одним фондом. Почти без действий и с минимальными расходами.",
    },
    Def {
        id: "world_6040",
        name: "Классика 60/40 (акции мира и облигации)",
        risk: "средний",
        link: false,
        rebalance: true,
        weights: &[("SPY", 0.40), ("EEM", 0.10), ("EWG", 0.05), ("EWJ", 0.05), ("IEF", 0.20), ("TLT", 0.20)],
        about: "60% акций (США, развивающиеся рынки, Германия, Япония) и 40% облигаций США. Раз в месяц доли возвращаются к целевым.",
    },
    Def {
        id: "permanent",
        name: "Постоянный портфель (4 × 25%)",
        risk: "низкий–средний",
        link: false,
        rebalance: true,
        weights: &[("SPY", 0.25), ("TLT", 0.25), ("GLD", 0.25), ("tbill_usd", 0.25)],
        about: "Поровну акций, длинных облигаций, золота и кэша (казначейские векселя). Рассчитан на любую погоду на рынке.",
    },
    Def {
        id: "gold",
        name: "Золото",
        risk: "средний",
        link: false,
        rebalance: false,
        weights: &[("GLD", 1.0)],
        about: "Фонд физического золота. Защита в кризис, но без процентного дохода.",
    },
    Def {
        id: "cash_eur",
        name: "Евро-кэш по ставке ЕЦБ (€STR)",
        risk: "очень низкий",
        link: false,
        rebalance: false,
        weights: &[("cash_eur", 1.0)],
        about: "Как вклад или фонд денежного рынка в евро: доход по рыночной ставке, почти без колебаний.",
    },
    Def {
        id: "tbill_usd",
        name: "Казначейские векселя США",
        risk: "низкий + курс доллара",
        link: false,
        rebalance: false,
        weights: &[("tbill_usd", 1.0)],
        about: "Краткосрочный долг США в долларах. Доход по ставке, но в евро результат зависит от курса доллара.",
    },
    Def {
        id: "ovdp_uah",
        name: "ОВДП в гривне",
        risk: "курс гривны",
        link: false,
        rebalance: false,
        weights: &[("ovdp_uah", 1.0)],
        about: "Гособлигации Украины в гривне по доходности последнего размещения. Высокая ставка, но в евро её съедает падение гривны.",
    },
    Def {
        id: "ovdp_usd",
        name: "Валютные ОВДП (доллар)",
        risk: "низкий + курс доллара",
        link: false,
        rebalance: false,
        weights: &[("ovdp_usd", 1.0)],
        about: "Гособлигации Украины в долларах по доходности последнего размещения.",
    },
    Def {
        id: "crypto",
        name: "Крипта 50/50 (Bitcoin и Ether)",
        risk: "очень высокий",
        link: false,
        rebalance: true,
        weights: &[("BINANCE:BTCUSDT", 0.5), ("BINANCE:ETHUSDT", 0.5)],
        about: "Половина в биткоине, половина в эфире. Возможны падения на 50–80%.",
    },
];

pub fn rate_currency(asset: &str) -> Option<&'static str> {
    match asset {
        "cash_eur" => Some("EUR"),
        "tbill_usd" | "ovdp_usd" => Some("USD"),
        "ovdp_uah" => Some("UAH"),
        _ => None,
    }
}

/// EUR per 1 unit of currency from NBU rates (UAH per unit)
pub fn fx_eur(r: &HashMap<String, f64>, cur: &str) -> Option<f64> {
    if cur == "EUR" {
        return Some(1.0);
    }
    let eur = r.get("EUR").copied().unwrap_or(0.0);
    let c = if cur == "UAH" { 1.0 } else { r.get(cur).copied().unwrap_or(0.0) };
    if eur > 0.0 && c > 0.0 {
        Some(c / eur)
    } else {
        None
    }
}

pub struct Strategies {
    store: Arc<Store>,
    market: Arc<dyn Prices>,
    rates: Arc<Rates>,
    trader: Arc<Trader>,
}

struct Ctx<'a> {
    prices: &'a HashMap<String, Option<f64>>,
    fx: &'a HashMap<String, f64>,
    rates: &'a Map<String, Value>,
    cfg: &'a Value,
}

impl Ctx<'_> {
    fn price(&self, a: &str) -> Option<f64> {
        self.prices.get(a).copied().flatten()
    }
    fn rate_for(&self, a: &str) -> Option<f64> {
        self.rates.get(a).and_then(|r| r.get("value")).and_then(|v| v.as_f64())
    }
    fn fx(&self, cur: &str) -> Option<f64> {
        fx_eur(self.fx, cur)
    }
}

impl Strategies {
    pub fn new(store: Arc<Store>, market: Arc<dyn Prices>, rates: Arc<Rates>, trader: Arc<Trader>) -> Self {
        Strategies { store, market, rates, trader }
    }

    /// every few minutes: start what can start, accrue interest, rebalance, snapshot
    pub fn tick(&self) {
        self.refresh_rates();
        let last = self.store.read(|s| s.pointer("/strategies/last_tick").and_then(|v| v.as_str()).map(String::from));
        if let Some(t) = last.and_then(|l| parse_time(&l)) {
            if (now() - t).num_seconds() < SNAPSHOT_MIN * 60 {
                return;
            }
        }
        let fx = self.rates.get();
        let mut prices: HashMap<String, Option<f64>> = HashMap::new();
        for d in STRATEGIES.iter().filter(|d| !d.link) {
            for (a, _) in d.weights {
                if rate_currency(a).is_none() && !prices.contains_key(*a) {
                    prices.insert(a.to_string(), self.price_eur(a, &fx));
                }
            }
        }
        let equity = self.trader.equity();
        let cfg = self.store.config();
        self.store.with(|s| {
            if !s.get("strategies").map(|v| v.is_object()).unwrap_or(false) {
                s["strategies"] = json!({ "items": {} });
            }
            let lab = s.get_mut("strategies").unwrap();
            if !lab.has("started_at") {
                lab["started_at"] = json!(iso());
            }
            let rates = lab.get("rates").and_then(|r| r.as_object()).cloned().unwrap_or_default();
            let ctx = Ctx { prices: &prices, fx: &fx, rates: &rates, cfg: &cfg };
            let items = obj_mut(lab, "items");
            for d in STRATEGIES {
                let item =
                    items.entry(d.id).or_insert_with(|| json!({ "units": {}, "balances": {}, "history": [], "fees_eur": 0.0, "income_eur": 0.0 }));
                if d.link {
                    if !item.has("base") {
                        item["base"] = json!(equity);
                    }
                    if !item.has("started_at") {
                        item["started_at"] = json!(iso());
                    }
                    let base = item.f("base");
                    if base > 0.0 {
                        snapshot(item, START_CAPITAL * equity / base);
                    }
                } else {
                    run(d, item, &ctx);
                }
            }
            lab["last_tick"] = json!(iso());
        });
    }

    pub fn payload(&self) -> Value {
        let lab = self.store.read(|s| s.get("strategies").cloned().unwrap_or(json!({})));
        let list: Vec<Value> = STRATEGIES
            .iter()
            .map(|d| {
                let it = lab.get("items").and_then(|i| i.get(d.id)).cloned().unwrap_or(json!({}));
                let hist = it.arr("history");
                let value = hist.last().and_then(|h| h.get(1)).and_then(|v| v.as_f64());
                let weights: Value =
                    if d.link { Value::Null } else { Value::Object(d.weights.iter().map(|(k, w)| (k.to_string(), json!(w))).collect()) };
                json!({ "id": d.id, "name": d.name, "risk": d.risk, "about": d.about, "weights": weights,
                        "started_at": it.get("started_at"), "waiting": it.get("waiting"), "value": opt_f(value),
                        "return_pct": opt_f(value.map(|v| round((v / START_CAPITAL - 1.0) * 100.0, 3))),
                        "max_drawdown_pct": opt_f(drawdown(&hist)), "volatility_pct": opt_f(volatility(&hist)),
                        "fees_eur": round(it.f("fees_eur"), 2), "income_eur": round(it.f("income_eur"), 2), "history": downsample(&hist, 300) })
            })
            .collect();
        let r = self.rates.get();
        let fx: Map<String, Value> = ["USD", "EUR"].iter().filter_map(|c| r.get(*c).map(|v| (c.to_string(), json!(v)))).collect();
        json!({ "started_at": lab.get("started_at"), "strategies": list, "rates": lab.get("rates").cloned().unwrap_or(json!({})),
                "fx": fx, "fx_date": self.rates.date() })
    }

    fn price_eur(&self, ticker: &str, fx: &HashMap<String, f64>) -> Option<f64> {
        let q = self.market.quote(ticker)?;
        if q.price <= 0.0 || self.market.demo() {
            return None;
        }
        fx_eur(fx, "USD").map(|f| q.price * f)
    }

    fn refresh_rates(&self) {
        let last = self.store.read(|s| s.pointer("/strategies/rates_at").and_then(|v| v.as_str()).map(String::from));
        if let Some(t) = last.and_then(|l| parse_time(&l)) {
            if (now() - t).num_seconds() < RATES_EVERY {
                return;
            }
        }
        let mut found = Map::new();
        if let Ok(r) = get("https://data-api.ecb.europa.eu/service/data/EST/B.EU000A2X2A25.WT?lastNObservations=1&format=csvdata", &[], 20) {
            if r.code == 200 {
                let lines: Vec<Vec<String>> = r.text.lines().take(2).map(|l| l.trim().split(',').map(String::from).collect()).collect();
                if let [head, row] = lines.as_slice() {
                    let idx = |k: &str| head.iter().position(|h| h == k);
                    let v: f64 = idx("OBS_VALUE").and_then(|i| row.get(i)).and_then(|x| x.parse().ok()).unwrap_or(0.0);
                    if v != 0.0 {
                        found.insert(
                            "cash_eur".into(),
                            json!({ "value": v, "date": idx("TIME_PERIOD").and_then(|i| row.get(i)), "source": "ECB €STR" }),
                        );
                    }
                }
            }
        }
        let (code, d) = get_json("https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/avg_interest_rates?sort=-record_date&page%5Bsize%5D=1&filter=security_desc:eq:Treasury%20Bills", &[]);
        if code == 200 {
            if let Some(x) = d.arr("data").first() {
                found.insert(
                    "tbill_usd".into(),
                    json!({ "value": num(&x["avg_interest_rate_amt"]), "date": x["record_date"], "source": "U.S. Treasury (average T-bill rate)" }),
                );
            }
        }
        let (code, d) = get_json("https://bank.gov.ua/depo_securities?json", &[]);
        if let Some(arr) = d.as_array().filter(|_| code == 200) {
            let year_ago = (Local::now().date_naive() - chrono::Duration::days(365)).format("%Y-%m-%d").to_string();
            for (key, cur) in [("ovdp_uah", "UAH"), ("ovdp_usd", "USD")] {
                let b = arr
                    .iter()
                    .filter(|x| x.s("val_code") == cur && num(&x["auk_proc"]) > 0.0 && x.s("razm_date") >= year_ago)
                    .max_by_key(|x| x.s("razm_date"));
                if let Some(b) = b {
                    found.insert(key.into(), json!({ "value": num(&b["auk_proc"]), "date": b["razm_date"], "source": format!("NBU ({}, до {})", b.s("cpcode"), b.s("pgs_date")) }));
                }
            }
        }
        self.store.with(|s| {
            if !s.get("strategies").map(|v| v.is_object()).unwrap_or(false) {
                s["strategies"] = json!({ "items": {} });
            }
            let lab = s.get_mut("strategies").unwrap();
            let empty = found.is_empty();
            let rates = obj_mut(lab, "rates");
            for (k, v) in found {
                rates.insert(k, v);
            }
            if !empty {
                lab["rates_at"] = json!(iso());
            }
        });
    }
}

fn month_now() -> String {
    Local::now().format("%Y-%m").to_string()
}

fn run(d: &Def, item: &mut Value, ctx: &Ctx) {
    if !item.has("started_at") {
        let missing: Vec<&str> = d
            .weights
            .iter()
            .map(|(a, _)| *a)
            .filter(|a| if rate_currency(a).is_some() { ctx.rate_for(a).is_none() } else { ctx.price(a).is_none() })
            .collect();
        if !missing.is_empty() || ctx.fx("USD").is_none() {
            let m = if missing.is_empty() { tr!("курс валют") } else { missing.join(", ") };
            item["waiting"] = json!(tr!("ждём данные: {a}", a = m));
            return;
        }
        item.as_object_mut().unwrap().remove("waiting");
        item["started_at"] = json!(iso());
        item["month"] = json!(month_now());
        buy_to_weights(d, item, START_CAPITAL, ctx);
    }
    accrue(item, ctx);
    if d.rebalance && item.s("month") != month_now() && d.weights.iter().all(|(a, _)| rate_currency(a).is_some() || ctx.price(a).is_some()) {
        if let Some(total) = value_of(item, ctx) {
            sell_all(item, ctx);
            buy_to_weights(d, item, total, ctx);
            item["month"] = json!(month_now());
        }
    }
    if let Some(v) = value_of(item, ctx) {
        snapshot(item, v);
    }
}

fn buy_to_weights(d: &Def, item: &mut Value, total_eur: f64, ctx: &Ctx) {
    for (a, w) in d.weights {
        let amount = total_eur * w;
        if let Some(cur) = rate_currency(a) {
            let fx = ctx.fx(cur).unwrap_or(1.0);
            let bal = item["balances"].f(a);
            item["balances"][*a] = json!(round(bal + amount / fx, 6));
        } else {
            let fee = amount * cost_pct(a, ctx.cfg) / 100.0;
            let fees = item.f("fees_eur");
            item["fees_eur"] = json!(fees + fee);
            let u = item["units"].f(a);
            item["units"][*a] = json!(u + (amount - fee) / ctx.price(a).unwrap_or(1.0));
        }
    }
    item["accrued_at"] = json!(iso());
}

fn sell_all(item: &mut Value, ctx: &Ctx) {
    let mut fees = item.f("fees_eur");
    if let Some(u) = item["units"].as_object() {
        for (a, units) in u {
            fees += num(units) * ctx.price(a).unwrap_or(0.0) * cost_pct(a, ctx.cfg) / 100.0;
        }
    }
    item["fees_eur"] = json!(fees);
    item["units"] = json!({});
    item["balances"] = json!({});
}

/// interest on cash and bonds, compounded by elapsed time
fn accrue(item: &mut Value, ctx: &Ctx) {
    let Some(last) = parse_time(&item.s("accrued_at")) else { return };
    let days = (now() - last).num_milliseconds() as f64 / 86_400_000.0;
    if days <= 0.0 {
        return;
    }
    let mut income = item.f("income_eur");
    let mut updates = vec![];
    if let Some(b) = item["balances"].as_object() {
        for (a, bal) in b {
            let Some(r) = ctx.rate_for(a) else { continue };
            let bal = num(bal);
            let grown = bal * (1.0 + r / 100.0).powf(days / 365.0);
            income += (grown - bal) * rate_currency(a).and_then(|c| ctx.fx(c)).unwrap_or(0.0);
            updates.push((a.clone(), grown));
        }
    }
    for (a, g) in updates {
        item["balances"][&a] = json!(g);
    }
    item["income_eur"] = json!(income);
    item["accrued_at"] = json!(iso());
}

fn value_of(item: &Value, ctx: &Ctx) -> Option<f64> {
    let mut v = 0.0;
    for (a, u) in item["units"].as_object().cloned().unwrap_or_default() {
        v += num(&u) * ctx.price(&a)?;
    }
    for (a, bal) in item["balances"].as_object().cloned().unwrap_or_default() {
        v += num(&bal) * ctx.fx(rate_currency(&a).unwrap_or("EUR"))?;
    }
    Some(v)
}

fn snapshot(item: &mut Value, v: f64) {
    let h = arr_mut(item, "history");
    if let Some(last) = h.last().and_then(|x| x.get(0)).and_then(|t| t.as_str()).and_then(parse_time) {
        if (now() - last).num_seconds() < SNAPSHOT_MIN * 60 - 30 {
            return;
        }
    }
    h.push(json!([iso(), round(v, 2)]));
    if h.len() > KEEP_POINTS {
        let x = h.len() - KEEP_POINTS;
        h.drain(0..x);
    }
}

fn drawdown(hist: &[Value]) -> Option<f64> {
    if hist.is_empty() {
        return None;
    }
    let mut peak: Option<f64> = None;
    let mut worst = 0.0f64;
    for h in hist {
        let v = h.get(1).map(num).unwrap_or(0.0);
        let p = peak.map(|p| p.max(v)).unwrap_or(v);
        peak = Some(p);
        if p > 0.0 {
            worst = worst.max((p - v) / p * 100.0);
        }
    }
    Some(round(worst, 2))
}

/// annualised volatility from daily closing values
fn volatility(hist: &[Value]) -> Option<f64> {
    let mut daily: Vec<(String, f64)> = vec![];
    for h in hist {
        let day: String = h.get(0).and_then(|t| t.as_str()).unwrap_or("").chars().take(10).collect();
        let v = h.get(1).map(num).unwrap_or(0.0);
        match daily.iter_mut().find(|(d, _)| *d == day) {
            Some(x) => x.1 = v,
            None => daily.push((day, v)),
        }
    }
    if daily.len() < 5 {
        return None;
    }
    let rets: Vec<f64> = daily.windows(2).map(|w| w[1].1 / w[0].1 - 1.0).collect();
    let m = rets.iter().sum::<f64>() / rets.len() as f64;
    let sd = (rets.iter().map(|r| (r - m).powi(2)).sum::<f64>() / (rets.len() as f64 - 1.0)).sqrt();
    Some(round(sd * 252f64.sqrt() * 100.0, 2))
}

// ---------------------------------------------------------------- the user's own investments (P2P, deposits, bonds)
pub const TYPES: &[(&str, &str)] = &[("p2p", "P2P-кредитование"), ("deposit", "Депозит"), ("bond", "ОВДП / облигации"), ("other", "Другое")];

pub struct ManualAssets {
    store: Arc<Store>,
    rates: Arc<Rates>,
}

fn pdate(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    NaiveDate::parse_from_str(s, "%Y-%m-%d").or_else(|_| NaiveDate::parse_from_str(s, "%d.%m.%Y")).ok()
}

fn dec(v: &Value) -> f64 {
    match v {
        Value::String(s) => s.trim().replace(',', ".").parse().unwrap_or(0.0),
        x => num(x),
    }
}

impl ManualAssets {
    pub fn new(store: Arc<Store>, rates: Arc<Rates>) -> Self {
        ManualAssets { store, rates }
    }

    pub fn add(&self, b: &Value) -> Result<Value, String> {
        let typ = if TYPES.iter().any(|t| t.0 == b.s("type")) { b.s("type") } else { "other".into() };
        let amount = dec(b.get("amount").unwrap_or(&Value::Null));
        let rate = dec(b.get("rate_pct").unwrap_or(&Value::Null));
        let cur = if ["EUR", "USD", "UAH"].contains(&b.s("currency").as_str()) { b.s("currency") } else { "EUR".into() };
        let start = pdate(&b.s("start_date")).unwrap_or_else(|| Local::now().date_naive());
        if amount <= 0.0 {
            return Err(tr!("Укажите сумму больше 0"));
        }
        if !(0.0..=100.0).contains(&rate) {
            return Err(tr!("Ставка должна быть от 0 до 100% годовых"));
        }
        if b.s("name").trim().is_empty() {
            return Err(tr!("Укажите название (платформа, банк)"));
        }
        let a = json!({
            "id": id_for(&format!("{b}{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0))), "type": typ,
            "name": b.s("name").trim().chars().take(60).collect::<String>(), "currency": cur, "amount": round(amount, 2), "rate_pct": round(rate, 3),
            "start_date": start.format("%Y-%m-%d").to_string(), "end_date": pdate(&b.s("end_date")).map(|d| d.format("%Y-%m-%d").to_string()),
            "note": b.s("note").chars().take(160).collect::<String>()
        });
        let a2 = a.clone();
        self.store.with(|s| arr_mut(s, "manual_assets").push(a2));
        Ok(a)
    }

    pub fn delete(&self, id: &str) {
        self.store.with(|s| arr_mut(s, "manual_assets").retain(|a| a.s("id") != id));
    }

    pub fn list(&self) -> Value {
        let r = self.rates.get();
        let eur = |v: f64, cur: &str| fx_eur(&r, cur).map(|f| v * f);
        let today = Local::now().date_naive();
        let items: Vec<Value> = self
            .store
            .read(|s| s.arr("manual_assets"))
            .into_iter()
            .map(|mut a| {
                let start = pdate(&a.s("start_date")).unwrap_or(today);
                let end = pdate(&a.s("end_date"));
                let matured = end.map(|e| e < today).unwrap_or(false);
                let stop = if matured { end.unwrap() } else { today };
                let months = ((stop - start).num_days() as f64 / 30.4375).max(0.0);
                let value = a.f("amount") * (1.0 + a.f("rate_pct") / 1200.0).powf(months);
                let tn = TYPES.iter().find(|t| t.0 == a.s("type")).map(|t| t.1).unwrap_or("Другое");
                a["type_name"] = json!(tn);
                a["value"] = json!(round(value, 2));
                a["earned"] = json!(round(value - a.f("amount"), 2));
                a["monthly_income"] = json!(round(a.f("amount") * a.f("rate_pct") / 1200.0, 2));
                a["value_eur"] = opt_f(eur(value, &a.s("currency")).map(|v| round(v, 2)));
                a["matured"] = if a.has("end_date") { json!(matured) } else { Value::Null };
                a
            })
            .collect();
        let total = round(items.iter().map(|x| x.f("value_eur")).sum(), 2);
        let monthly = round(items.iter().filter(|x| !x.b("matured")).map(|x| eur(x.f("monthly_income"), &x.s("currency")).unwrap_or(0.0)).sum(), 2);
        json!({ "items": items, "total_eur": total, "monthly_income_eur": monthly,
                "types": TYPES.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<Map<String, Value>>() })
    }
}
