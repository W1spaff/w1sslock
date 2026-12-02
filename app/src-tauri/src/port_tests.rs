//! Finance and strategy tests (temporary data folder, network faked by testkit).
use crate::finance::{self, Rates};
use crate::importer;
use crate::market::{Prices, Quote};
use crate::monobank::{self, Monobank};
use crate::store::temp_store;
use crate::strategies::{ManualAssets, Strategies};
use crate::testkit::*;
use crate::util::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

fn rates(list: &[(&str, f64)]) -> HashMap<String, f64> {
    list.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

fn ago(secs: i64) -> String {
    (chrono::Local::now() - chrono::Duration::seconds(secs)).to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

#[test]
fn finance_monobank_import_budgets() {
    install();
    let now = *NOW;
    let store = temp_store("fin");
    store.update_config(json!({ "monobank_token": "test-token", "finance_backfill_months": 5 }).as_object().unwrap());
    let mono = Monobank::new(store.clone());
    for _ in 0..30 {
        mono.unthrottle();
        mono.tick();
    }
    let fin = store.read(|s| s["finance"].clone());
    let txs = fin.arr("transactions");
    let by_id = |id: &str| txs.iter().find(|t| t.s("id") == format!("mono:{id}")).cloned().unwrap();
    let accounts = fin.arr("accounts");
    assert!(accounts.len() == 2 && accounts.iter().any(|a| a.s("kind") == "jar" && a.f("goal") == 30_000.0), "accounts and jars loaded");
    assert_eq!(accounts.iter().find(|a| a.s("kind") == "card").unwrap().f("balance"), 12_345.67, "balances converted from kopecks");
    assert_eq!(txs.len(), fake_txs().len(), "full 5-month history loaded via 31-day windows");
    assert!(
        CALLS.lock().unwrap().iter().filter(|u| u.contains("/statement/")).all(|u| {
            let a: Vec<i64> = u.rsplit('/').take(2).map(|x| x.parse().unwrap()).collect();
            a[0] - a[1] <= 2_682_000
        }),
        "statement windows never exceed 31 days + 1 h"
    );
    assert!(by_id("g1").s("category") == "Продукты" && by_id("g1").f("amount") == -845.5, "grocery by MCC");
    assert_eq!(by_id("j1").s("category"), "Между своими счетами", "jar top-up is own transfer");
    assert_eq!(by_id("s1").s("category"), "Доход", "salary is income");
    assert_eq!(by_id("r1").s("category"), "Электроника", "refund keeps shop category");
    assert_eq!(by_id("d1").s("category"), "Донаты и благотворительность", "donation detected");

    // a held transaction settles: same id, no duplicate, manual category kept
    store.with(|s| {
        for t in arr_mut(&mut s["finance"], "transactions").iter_mut() {
            if t.s("id") == "mono:h1" {
                t["category"] = json!("Транспорт");
            }
        }
    });
    let mut settled = by_id("h1");
    settled["hold"] = json!(false);
    settled["category"] = Value::Null;
    store.with(|s| monobank::add_transactions(&mut s["finance"], vec![settled]));
    let mut fin = store.read(|s| s["finance"].clone());
    let h1: Vec<Value> = fin.arr("transactions").into_iter().filter(|t| t.s("id") == "mono:h1").collect();
    assert!(h1.len() == 1 && !h1[0].b("hold") && h1[0].s("category") == "Транспорт", "settled hold updates in place, keeps category");

    let r = rates(&[("UAH", 1.0), ("USD", 45.0), ("EUR", 49.0)]);
    let subs = finance::subscriptions(&fin, &r);
    let nf = subs.iter().find(|s| s.s("name") == "Netflix.com").expect("subscription detected");
    assert!(nf.i("months_seen") >= 3, "subscription detected");
    assert_eq!(nf.f("price_change_pct"), 25.1, "price increase 399 -> 499");

    let month = finance::local_fmt(now - 2 * DAY, "%Y-%m");
    obj_mut(&mut fin, "budgets").insert("Продукты".into(), json!(1000.0));
    let sum = finance::summary(&fin, &r, &month);
    assert!(sum.arr("by_category").iter().all(|c| c.s("category") != "Между своими счетами"), "own transfers excluded from spending");
    let b = sum.arr("budgets").into_iter().find(|x| x.s("category") == "Продукты").unwrap();
    assert!(b.f("spent") == 845.5 && b.f("pct") == 84.6, "budget progress: {b}");

    // statement import: CSV in Windows-1251, ';', debit/credit columns
    let csv = "Виписка по картці\n\nДата операції;Опис операції;Списання;Зарахування;Валюта\n\
               01.11.2026 10:15;АТБ-Маркет;245,50;;UAH\n02.11.2026 18:40;Uklon;189,00;;UAH\n\
               03.11.2026 09:00;Переказ від Іван І.;;1 500,00;UAH\nРазом;;434,50;1 500,00;\n";
    let rows = importer::parse("sense.csv", &b64(&cp1251(csv))).unwrap();
    let hdr = importer::guess_header(&rows);
    assert_eq!(rows[hdr][1], "Опис операції", "CSV: Windows-1251 decoded, header row found");
    let map = json!({ "header_row": hdr, "date": 0, "description": 1, "debit": 2, "credit": 3, "currency": 4,
                      "bank": "Sense Bank", "account": "Sense карта", "account_currency": "UAH" });
    let (imp, skipped) = importer::build_transactions(&rows, &map);
    assert!(imp.len() == 3 && skipped == 1, "CSV: 3 operations parsed, total row skipped");
    assert!(imp[0].f("amount") == -245.5 && imp[2].f("amount") == 1500.0, "CSV: debit/credit signs");
    assert_eq!(finance::local_fmt(imp[1].i("time"), "%d.%m.%Y %H:%M"), "02.11.2026 18:40", "CSV: date with time");
    let added1 = store.with(|s| monobank::add_transactions(&mut s["finance"], imp.clone()));
    let again = importer::build_transactions(&rows, &map).0;
    let added2 = store.with(|s| monobank::add_transactions(&mut s["finance"], again));
    assert!(added1 == 3 && added2 == 0, "CSV: re-import creates no duplicates ({added1}, {added2})");

    // statement import: XLSX (stored zip built here)
    let shared: String = ["Дата", "Опис", "Сума", "Сільпо", "Нова пошта"].iter().map(|s| format!("<si><t>{s}</t></si>")).collect();
    let sheet = "<sheetData>\
        <row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\"><v>1</v></c><c r=\"C1\" t=\"s\"><v>2</v></c></row>\
        <row r=\"2\"><c r=\"A2\"><v>46327.5</v></c><c r=\"B2\" t=\"s\"><v>3</v></c><c r=\"C2\"><v>-312.4</v></c></row>\
        <row r=\"3\"><c r=\"A3\" t=\"inlineStr\"><is><t>05.11.2026</t></is></c><c r=\"B3\" t=\"s\"><v>4</v></c><c r=\"C3\"><v>-85</v></c></row>\
        </sheetData>";
    let xlsx = zip_stored(&[
        ("xl/sharedStrings.xml", &format!("<sst>{shared}</sst>")),
        ("xl/worksheets/sheet1.xml", &format!("<worksheet>{sheet}</worksheet>")),
    ]);
    let xrows = importer::parse("sense.xlsx", &b64(&xlsx)).unwrap();
    assert!(xrows[1][1] == "Сільпо" && xrows[2][0] == "05.11.2026", "XLSX: shared and inline strings: {xrows:?}");
    let (ximp, _) = importer::build_transactions(
        &xrows,
        &json!({ "header_row": 0, "date": 0, "description": 1, "amount": 2,
                                                                   "bank": "Sense Bank", "account": "Sense карта", "account_currency": "UAH" }),
    );
    assert_eq!(finance::local_fmt(ximp[0].i("time"), "%Y-%m-%d %H:%M"), "2026-11-01 12:00", "XLSX: Excel serial date");
    assert_eq!(ximp.iter().map(|t| t.f("amount")).collect::<Vec<_>>(), vec![-312.4, -85.0], "XLSX: amounts");
    assert!(importer::parse("x.pdf", &b64(b"%PDF-1.4 ...")).unwrap_err().contains("PDF"), "PDF rejected with a clear message");
    for (s, v) in [("1 234,56", 1234.56), ("-1,234.56", -1234.56), ("−85,00 ₴", -85.0), ("12.5", 12.5)] {
        assert_eq!(importer::parse_amount(Some(s)), Some(v), "amount format {s}");
    }
}

struct FakeMarket(Mutex<HashMap<String, f64>>);
impl Prices for FakeMarket {
    fn quote(&self, t: &str) -> Option<Quote> {
        self.0.lock().unwrap().get(t).map(|&p| Quote { price: p, prev_close: p, time: chrono::Utc::now(), fresh: true })
    }
    fn demo(&self) -> bool {
        false
    }
    fn available(&self) -> bool {
        true
    }
}

#[test]
fn strategies_lab_and_manual_assets() {
    install();
    let store = temp_store("strat");
    let market = Arc::new(FakeMarket(Mutex::new(HashMap::new())));
    let fx = Arc::new(Rates::with_fixed(rates(&[("UAH", 1.0), ("USD", 40.0), ("EUR", 50.0)])));
    let learner = Arc::new(crate::trader::Learner::new(store.clone()));
    let trader = Arc::new(crate::trader::Trader::new(store.clone(), market.clone(), learner));
    let lab = Strategies::new(store.clone(), market.clone(), fx.clone(), trader);
    let by = |pl: &Value, id: &str| pl.arr("strategies").into_iter().find(|s| s.s("id") == id).unwrap();
    let force = |f: &dyn Fn(&mut Value)| {
        store.with(|s| {
            s["strategies"]["last_tick"] = Value::Null;
            f(&mut s["strategies"]);
        })
    };

    lab.tick();
    let p0 = lab.payload();
    let rv = |k: &str| p0["rates"][k].f("value");
    assert!(rv("cash_eur") == 2.5 && rv("tbill_usd") == 4.0 && rv("ovdp_uah") == 16.0 && rv("ovdp_usd") == 4.0, "real rates loaded: {}", p0["rates"]);
    assert!(by(&p0, "sp500")["value"].is_null() && by(&p0, "sp500").s("waiting").contains("SPY"), "strategies without prices wait");
    assert_eq!(by(&p0, "cash_eur").f("value"), 10_000.0, "cash strategy starts at 10 000 EUR");

    *market.0.lock().unwrap() = rates(&[
        ("SPY", 600.0),
        ("EEM", 50.0),
        ("EWG", 40.0),
        ("EWJ", 70.0),
        ("IEF", 95.0),
        ("TLT", 90.0),
        ("GLD", 300.0),
        ("BINANCE:BTCUSDT", 60_000.0),
        ("BINANCE:ETHUSDT", 2000.0),
    ]);
    force(&|_| {});
    lab.tick();
    let p1 = lab.payload();
    let sp = by(&p1, "sp500");
    assert!(sp.f("fees_eur") == 3.0 && sp.f("value") == 9997.0, "index bought at real price minus 0.03% fee: {sp}");
    assert_eq!(by(&p1, "crypto").f("fees_eur"), 10.0, "crypto pays 0.10%");
    assert_eq!(by(&p1, "news_trader").f("value"), 10_000.0, "news trader from the same start");
    assert!(p1.arr("strategies").iter().all(|s| !s["value"].is_null()), "all 10 strategies running");

    let back_hist = |lab: &mut Value, id: &str| {
        for h in arr_mut(&mut lab["items"][id], "history").iter_mut() {
            h[0] = json!(ago(3600));
        }
    };
    market.0.lock().unwrap().insert("SPY".into(), 660.0);
    fx.set(rates(&[("UAH", 1.0), ("USD", 38.0), ("EUR", 50.0)]));
    force(&|l| back_hist(l, "sp500"));
    lab.tick();
    let sp = by(&lab.payload(), "sp500");
    let expected = round(9997.0 * 1.10 * 38.0 / 40.0, 2);
    assert!((sp.f("value") - expected).abs() < 0.05, "value follows price and dollar: {} vs {expected}", sp.f("value"));

    force(&|l| {
        l["items"]["ovdp_uah"]["accrued_at"] = json!(ago(365 * 86_400));
        back_hist(l, "ovdp_uah");
    });
    fx.set(rates(&[("UAH", 1.0), ("USD", 38.0), ("EUR", 62.5)]));
    lab.tick();
    let ov = by(&lab.payload(), "ovdp_uah");
    assert!((ov.f("income_eur") - 10_000.0 * 0.16 * 50.0 / 62.5).abs() < 5.0, "bond interest at real rate: {ov}");
    assert!(ov.f("value") < 10_000.0 && (ov.f("value") - 10_000.0 * 1.16 * 50.0 / 62.5).abs() < 1.0, "falling hryvnia eats yield");

    force(&|l| l["items"]["world_6040"]["month"] = json!("2000-01"));
    let fees_before = by(&lab.payload(), "world_6040").f("fees_eur");
    lab.tick();
    let w = store.read(|s| s["strategies"]["items"]["world_6040"].clone());
    assert!(
        w.s("month") == chrono::Local::now().format("%Y-%m").to_string() && by(&lab.payload(), "world_6040").f("fees_eur") > fees_before,
        "monthly rebalance"
    );
    let prices = market.0.lock().unwrap().clone();
    let units: HashMap<String, f64> =
        w["units"].as_object().unwrap().iter().map(|(a, u)| (a.clone(), u.as_f64().unwrap() * prices[a] * 38.0 / 62.5)).collect();
    let total: f64 = units.values().sum();
    assert!((units["SPY"] / total - 0.40).abs() < 0.005, "SPY back to ~40%");

    store.with(|s| {
        let d = 86_400;
        s["strategies"]["items"]["gold"]["history"] = json!([
            [ago(5 * d), 10_000.0],
            [ago(4 * d), 11_000.0],
            [ago(3 * d), 9_900.0],
            [ago(2 * d), 10_200.0],
            [ago(d), 10_100.0],
            [ago(3600), 10_300.0]
        ]);
    });
    let g = by(&lab.payload(), "gold");
    assert_eq!(g.f("max_drawdown_pct"), 10.0, "max drawdown");
    assert!(g.f("volatility_pct") > 0.0, "volatility after 5+ days");

    // the user's own P2P, deposits, bonds
    let ma = ManualAssets::new(store.clone(), fx.clone());
    assert!(ma.add(&json!({"name":"X","amount":"0","rate_pct":"10"})).unwrap_err().contains("сумм"));
    assert!(ma.add(&json!({"name":"X","amount":"100","rate_pct":"150"})).unwrap_err().contains("100"));
    assert!(ma.add(&json!({"name":" ","amount":"100","rate_pct":"10"})).unwrap_err().contains("назван"));
    let day = |n: i64| (chrono::Local::now().date_naive() - chrono::Duration::days(n)).format("%Y-%m-%d").to_string();
    ma.add(&json!({"type":"p2p","name":"Mintos","currency":"EUR","amount":"1000","rate_pct":"12","start_date":day(365)})).unwrap();
    ma.add(&json!({"type":"deposit","name":"monobank","currency":"UAH","amount":"62500","rate_pct":"12","start_date":day(0)})).unwrap();
    ma.add(&json!({"type":"bond","name":"OVDP","currency":"UAH","amount":"10000","rate_pct":"15","start_date":day(400),"end_date":day(30)})).unwrap();
    let l = ma.list();
    let find = |n: &str| l.arr("items").into_iter().find(|x| x.s("name") == n).unwrap();
    let p2p = find("Mintos");
    assert!((p2p.f("value") - 1000.0 * 1.01f64.powi(12)).abs() < 2.0, "P2P value from entered rate");
    assert_eq!(p2p.f("monthly_income"), 10.0);
    assert_eq!(find("monobank").f("value_eur"), 1000.0, "hryvnia shown in euros at NBU rate");
    let bond = find("OVDP");
    assert!(
        bond.b("matured")
            && (bond.f("value") - 10_000.0 * (1.0 + 0.15 / 12.0f64).powf(370.0 / 30.4375)).abs() < 2.0
            && l.f("monthly_income_eur") == 20.0,
        "matured stops growing: {bond} {}",
        l["monthly_income_eur"]
    );
    ma.delete(&p2p.s("id"));
    assert_eq!(ma.list().arr("items").len(), 2);
    store.reset_account();
    assert!(
        ma.list().arr("items").len() == 2 && store.read(|s| s["strategies"]["items"].as_object().map(|o| o.len())) == Some(10),
        "reset keeps real investments and the strategy lab"
    );
}

// ---------------------------------------------------------------- notification delivery; nothing is really sent
static SENT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static TG_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn fake_send(ch: &str, text: &str) -> String {
    if ch == "telegram" && TG_DOWN.load(std::sync::atomic::Ordering::SeqCst) {
        return "getaddrinfo: nodename nor servname provided".into();
    }
    SENT.lock().unwrap().push((ch.to_string(), text.to_string()));
    "ok".into()
}

#[test]
fn notify_channels_delivery_and_retry() {
    install();
    let store = temp_store("notify");
    store.update_config(
        json!({ "demo_prices": true, "notify_telegram_token": "123:abc", "notify_imessage_to": "+380000000000",
        "notify_whatsapp_phone": "+380000000000", "notify_whatsapp_key": "k", "notify_daily": false, "notify_morning": false,
        "ai_engine": "rules", "notify_weekly": false })
        .as_object()
        .unwrap(),
    );
    let market = Arc::new(crate::market::Market::new(store.clone()));
    let learner = Arc::new(crate::trader::Learner::new(store.clone()));
    let trader = Arc::new(crate::trader::Trader::new(store.clone(), market, learner));
    let n = crate::notifier::Notifier::new(store.clone(), trader);
    *n.fake.lock().unwrap() = Some(fake_send);

    assert_eq!(n.channels(&store.config()), vec!["imessage", "whatsapp"], "telegram needs a chat id first");
    let chat = n.telegram_chat_id().unwrap();
    assert_eq!(chat.s("chat_id"), "987654", "chat id found from /start message");
    store.update_config(json!({ "notify_telegram_chat": chat.s("chat_id") }).as_object().unwrap());
    assert_eq!(n.channels(&store.config()).len(), 3);

    let r = n.deliver("Проверка", "news", None, 0);
    assert!(r.as_object().unwrap().values().all(|v| v == "ok") && SENT.lock().unwrap().len() == 3, "sent once to every channel");
    let log = store.read(|s| s["notify"].arr("log"));
    assert!(!log.is_empty() && log[0]["results"].as_object().unwrap().values().all(|v| v == "ok"), "alert logged with result per channel");

    SENT.lock().unwrap().clear();
    TG_DOWN.store(true, std::sync::atomic::Ordering::SeqCst);
    n.deliver("Проверка повтора", "news", None, 0);
    let retries = store.read(|s| s["notify"].arr("retry"));
    assert!(
        retries.len() == 1
            && retries[0]["channels"] == json!(["telegram"])
            && SENT.lock().unwrap().iter().filter(|(c, _)| c == "imessage").count() == 1,
        "failed channel queued for retry, working ones not repeated"
    );
    TG_DOWN.store(false, std::sync::atomic::Ordering::SeqCst);
    n.retry_failed();
    assert!(SENT.lock().unwrap().iter().all(|(c, _)| c != "telegram"), "retry waits for its time");
    store.with(|s| {
        for r in arr_mut(&mut s["notify"], "retry").iter_mut() {
            r["due"] = json!(ago(1));
        }
    });
    n.retry_failed();
    assert!(
        SENT.lock().unwrap().iter().filter(|(c, t)| c == "telegram" && t == "Проверка повтора").count() == 1
            && store.read(|s| s["notify"].arr("retry").is_empty()),
        "retry delivered once the network is back"
    );
}
