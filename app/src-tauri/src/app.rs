//! The application: owns every component, runs the background workers and
//! builds the JSON the frontend asks for. Virtual money only — this program never places real orders.
use crate::analyzer::{Analyzer, EVENT_TYPES, UNIVERSE};
use crate::auth::Auth;
use crate::broker::Broker;
use crate::feed::{Feed, INSTRUMENTS};
use crate::finance::{self, FinanceAssistant, Rates};
use crate::importer;
use crate::learnlog::LearnLog;
use crate::ledger::Ledger;
use crate::llm;
use crate::market::{Market, Prices};
use crate::monobank::{add_transactions, Monobank};
use crate::news::{NewsCollector, FINNHUB_ALLOWED, SOURCES};
use crate::notifier::Notifier;
use crate::reader::Reader;
use crate::research::{self, Research, QUESTIONS};
use crate::shadow::{MIN_SAMPLES, PROVEN_SAMPLES};
use crate::store::{Store, SECRET_KEYS};
use crate::strategies::{ManualAssets, Strategies};
use crate::terminal::{self, Terminal};
use crate::tls::Tls;
use crate::tr;
use crate::trader::{Learner, Trader};
use crate::translator::{self, Translator};
use crate::util::*;
use crate::verifier::Verifier;
use chrono::{Datelike, Local, Timelike};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub type R<T> = Result<T, String>;

/// The only settings a phone may change. Everything else (keys, notification targets, broker link, AI engine and
/// limits, price mode, data import window) stays Mac-only. A new setting is Mac-only until it is added here.
const PHONE_SETTINGS: &[&str] = &[
    "language",
    "start_capital_eur",
    "monthly_target_eur",
    "monthly_stretch_eur",
    "position_size_eur",
    "max_open_positions",
    "hold_minutes",
    "take_profit_pct",
    "stop_loss_pct",
    "fee_pct_per_side",
    "min_confidence",
    "learning_mode",
    "max_signal_age_min",
    "max_premove_pct",
    "daily_loss_limit_eur",
    "max_trades_per_day",
    "event_pause_min",
    "corroboration_window_min",
    "min_independent_sources",
    "notify_econ",
    "notify_health",
    "notify_news",
    "notify_news_min_importance",
    "notify_digest_min_importance",
    "notify_trades",
    "notify_trade_min_eur",
    "notify_trade_instant_eur",
    "notify_morning",
    "notify_morning_hour",
    "notify_daily",
    "notify_daily_hour",
    "notify_weekly",
    "notify_quiet_from",
    "notify_quiet_to",
    "notify_max_per_hour",
];

static TICKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z.\-]{1,10}$").unwrap());
static MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}$").unwrap());
static CUR3: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z]{3}$").unwrap());

pub struct App {
    pub data_dir: PathBuf,
    pub store: Arc<Store>,
    pub market: Arc<Market>,
    pub learner: Arc<Learner>,
    pub news: NewsCollector,
    pub analyzer: Analyzer,
    pub verifier: Verifier,
    pub trader: Arc<Trader>,
    pub rates: Arc<Rates>,
    pub mono: Monobank,
    pub fin_ai: FinanceAssistant,
    imports: Mutex<Vec<(String, Vec<Vec<String>>)>>,
    pub notifier: Notifier,
    pub reader: Reader,
    pub translator: Translator,
    pub terminal: Arc<Terminal>,
    pub feed: Arc<Feed>,
    pub broker: Broker,
    pub auth: Auth,
    pub research: Arc<Research>,
    pub ledger: Ledger,
    pub learnlog: LearnLog,
    pub strategies: Strategies,
    pub manual: ManualAssets,
    pub tls: Tls,
    wake_tx: Mutex<Sender<()>>,
    wake_rx: Mutex<Option<Receiver<()>>>,
}

fn local_of(iso_s: &str) -> Option<chrono::DateTime<Local>> {
    parse_time(iso_s).map(|t| t.with_timezone(&Local))
}

fn group_trades(trades: &[Value], key: impl Fn(&Value) -> String) -> Vec<Value> {
    let mut groups: Vec<(String, Vec<&Value>)> = vec![];
    for t in trades {
        let k = key(t);
        match groups.iter_mut().find(|(g, _)| *g == k) {
            Some((_, v)) => v.push(t),
            None => groups.push((k, vec![t])),
        }
    }
    groups
        .into_iter()
        .map(|(k, ts)| {
            json!({ "name": k, "trades": ts.len(), "win_rate": round(ts.iter().filter(|t| t.f("pnl_eur") > 0.0).count() as f64 * 100.0 / ts.len() as f64, 1),
                    "pnl_eur": round(ts.iter().map(|t| t.f("pnl_eur")).sum(), 2) })
        })
        .collect()
}

fn str_or_empty(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(x) => x.to_string(),
    }
}

impl App {
    pub fn new(data_dir: PathBuf) -> Arc<App> {
        let store = Arc::new(Store::open(data_dir.clone()));
        let market = Arc::new(Market::new(store.clone()));
        let prices: Arc<dyn Prices> = market.clone();
        let learner = Arc::new(Learner::new(store.clone()));
        let trader = Arc::new(Trader::new(store.clone(), prices.clone(), learner.clone()));
        let terminal = Arc::new(Terminal::new(store.clone(), prices.clone()));
        trader.set_terminal(terminal.clone());
        let rates = Arc::new(Rates::new());
        let notifier = Notifier::new(store.clone(), trader.clone());
        let _ = notifier.market.set(prices.clone());
        let _ = notifier.terminal.set(terminal.clone());
        let feed = Arc::new(Feed::new(store.clone(), prices.clone(), data_dir.join("ticks.json")));
        let research = Arc::new(Research::new(store.clone()));
        let (tx, rx) = channel();
        Arc::new(App {
            news: NewsCollector::new(store.clone()),
            analyzer: Analyzer::new(store.clone(), learner.clone()),
            verifier: Verifier::new(store.clone()),
            mono: Monobank::new(store.clone()),
            fin_ai: FinanceAssistant::new(store.clone(), rates.clone()),
            imports: Mutex::new(vec![]),
            reader: Reader::new(store.clone()),
            translator: Translator::new(store.clone()),
            broker: Broker::new(store.clone(), feed.clone()),
            auth: Auth::new(store.clone(), data_dir.join("sessions.json")),
            ledger: Ledger::new(store.clone()),
            learnlog: LearnLog::new(store.clone(), learner.clone(), trader.shadow.clone(), Some(research.clone())),
            strategies: Strategies::new(store.clone(), prices.clone(), rates.clone(), trader.clone()),
            manual: ManualAssets::new(store.clone(), rates.clone()),
            tls: Tls::new(&data_dir),
            wake_tx: Mutex::new(tx),
            wake_rx: Mutex::new(Some(rx)),
            data_dir,
            store,
            market,
            learner,
            trader,
            rates,
            notifier,
            terminal,
            feed,
            research,
        })
    }

    // ------------------------------------------------------------ background work
    pub fn start_workers(self: &Arc<Self>) {
        let me = self.clone();
        std::thread::Builder::new().name("ai".into()).spawn(move || me.ai_worker()).ok();
        let me = self.clone();
        std::thread::Builder::new()
            .name("translator".into())
            .spawn(move || loop {
                let n = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.translator.tick())).unwrap_or_else(|_| {
                    log(tr!("Ошибка цикла: {e}", e = "translator panic"));
                    0
                });
                std::thread::sleep(Duration::from_secs(if n == 0 { 15 } else { 1 }));
            })
            .ok();
        let me = self.clone();
        std::thread::Builder::new()
            .name("mt".into())
            .spawn(move || {
                let mut last_sample = Instant::now() - Duration::from_secs(120);
                loop {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        me.broker.tick();
                        if last_sample.elapsed() >= Duration::from_secs(60) {
                            last_sample = Instant::now();
                            me.feed.sample_stocks();
                        }
                    }));
                    std::thread::sleep(Duration::from_secs(2));
                }
            })
            .ok();
        let me = self.clone();
        let rx = self.wake_rx.lock().unwrap().take();
        std::thread::Builder::new()
            .name("main-loop".into())
            .spawn(move || {
                let mut last_news = Instant::now() - Duration::from_secs(3600);
                loop {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if last_news.elapsed() > Duration::from_secs(180) {
                            me.news.run_once();
                            last_news = Instant::now();
                        }
                        me.analyzer.quick_pass();
                        me.verifier.run_once();
                        me.trader.run_once();
                        me.learnlog.review(false);
                        me.strategies.tick();
                        me.mono.tick();
                        me.notifier.tick();
                        me.store.save_if_dirty();
                    }));
                    if let Err(e) = r {
                        let msg = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                        log(tr!("Ошибка цикла: {e}", e = msg));
                    }
                    if let Some(rx) = &rx {
                        if rx.recv_timeout(Duration::from_secs(20)).is_ok() {
                            while rx.try_recv().is_ok() {}
                            last_news = Instant::now() - Duration::from_secs(3600);
                        }
                    } else {
                        std::thread::sleep(Duration::from_secs(20));
                    }
                }
            })
            .ok();
    }

    fn ai_worker(&self) {
        let mut last_categorize = Instant::now() - Duration::from_secs(3600);
        let mut last_research = Instant::now() - Duration::from_secs(3600);
        loop {
            let mut analysed = 0;
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                for _ in 0..3 {
                    analysed += self.analyzer.ai_pass();
                }
                self.research.fetch(false);
                // news first; research when the AI is free, and at least one article every 8 minutes anyway
                if analysed == 0 || last_research.elapsed() > Duration::from_secs(480) {
                    let n = self.research.analyse_one();
                    if n > 0 {
                        last_research = Instant::now();
                    }
                    analysed += n;
                }
                if last_categorize.elapsed() > Duration::from_secs(300) {
                    self.fin_ai.categorize_pending();
                    last_categorize = Instant::now();
                }
            }));
            if r.is_err() {
                log(tr!("Ошибка цикла: {e}", e = "AI worker panic"));
            }
            std::thread::sleep(Duration::from_secs(if analysed == 0 { 20 } else { 2 }));
        }
    }

    pub fn wake(&self) {
        let _ = self.wake_tx.lock().unwrap().send(());
    }

    // ------------------------------------------------------------ demo terminal
    pub fn mt_symbols(&self) -> Value {
        let list: Vec<Value> = INSTRUMENTS
            .iter()
            .map(|(sym, sp)| {
                let mut x = sp.clone();
                if let Some(o) = x.as_object_mut() {
                    o.remove("id");
                    o.insert("symbol".into(), json!(sym));
                }
                x
            })
            .collect();
        json!({ "symbols": list, "status": { "twelvedata": self.feed.twelve_status(), "errors": Value::Object(self.feed.errors.lock().unwrap().clone()), "live": false } })
    }

    pub fn mt_quotes(&self, syms: &str, focus: &str) -> Value {
        let mut list: Vec<String> = syms.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if list.is_empty() {
            list = INSTRUMENTS.iter().map(|(s, _)| s.to_string()).collect();
        }
        let mut f: Vec<String> = focus.split(',').map(String::from).collect();
        f.extend(self.broker.symbols_in_use());
        Value::Object(self.feed.quotes(&list, Some(&f)))
    }

    // ------------------------------------------------------------ terminal
    pub fn terminal_payload(&self) -> Value {
        let watch: Vec<String> = self.store.read(|s| {
            let mut w: Vec<String> = s.arr("watchlist").iter().filter_map(|v| v.as_str().map(String::from)).collect();
            w.extend(s.arr("holdings").iter().map(|h| h.s("ticker")));
            w.extend(s.arr("positions").iter().map(|p| p.s("ticker")));
            w
        });
        let mut mine: Vec<String> = UNIVERSE.keys().cloned().collect();
        mine.extend(watch);
        let earnings = self.terminal.earnings();
        json!({
            "overview": self.terminal.overview(), "groups": terminal::groups_json(), "names": terminal::names_json(),
            "regime": self.terminal.regime(), "status": self.terminal.market_status(), "sessions": self.terminal.sessions(),
            "economic": self.terminal.economic(false), "next_big_event": self.terminal.next_big_event(),
            "earnings_mine": earnings.iter().filter(|e| mine.contains(&e.s("ticker"))).collect::<Vec<_>>(),
            "earnings_count": earnings.len(), "event_pause_min": self.store.config()["event_pause_min"]
        })
    }

    pub fn alerts_payload(&self) -> Value {
        let mut a = self.store.read(|s| s.arr("alerts"));
        a.sort_by_key(|x| x.s("created_at"));
        a.reverse();
        json!(a)
    }

    pub fn add_alert(&self, b: &Value) -> R<Value> {
        let mut a = json!({ "id": id_for(&format!("{b}{}", now().timestamp_nanos_opt().unwrap_or(0))), "type": b.s("type"), "active": true,
                            "created_at": iso(), "note": b.s("note").chars().take(120).collect::<String>() });
        match b.s("type").as_str() {
            "price" => {
                let t = b.s("ticker").to_uppercase().trim().to_string();
                if !TICKER.is_match(&t) {
                    return Err(tr!("Неверный тикер"));
                }
                let v = num(b.get("value").unwrap_or(&Value::Null));
                if v <= 0.0 {
                    return Err(tr!("Укажите цену"));
                }
                a["ticker"] = json!(t);
                a["op"] = json!(if b.s("op") == "below" { "below" } else { "above" });
                a["value"] = json!(v);
            }
            "keyword" => {
                let w = b.s("words").trim().to_string();
                if w.is_empty() {
                    return Err(tr!("Укажите слова для поиска"));
                }
                a["words"] = json!(w.chars().take(80).collect::<String>());
            }
            _ => return Err(tr!("Неизвестный тип оповещения")),
        }
        let a2 = a.clone();
        self.store.with(|s| arr_mut(s, "alerts").push(a2));
        Ok(a)
    }

    pub fn delete_alert(&self, b: &Value) {
        let id = b.s("id");
        self.store.with(|s| arr_mut(s, "alerts").retain(|a| a.s("id") != id));
    }

    // ------------------------------------------------------------ statistics and risk
    pub fn analytics(&self) -> Value {
        let cfg = self.store.config();
        let cap = cfg.f("start_capital_eur");
        let (trades, elog, positions) = self.store.read(|s| (s.arr("trades"), s.arr("equity_log"), s.arr("positions")));
        let mut by_day: Vec<(String, f64)> = vec![];
        for t in &trades {
            let d = local_of(&t.s("closed_at")).map(|x| x.format("%Y-%m-%d").to_string()).unwrap_or_default();
            match by_day.iter_mut().find(|(k, _)| *k == d) {
                Some(x) => x.1 += t.f("pnl_eur"),
                None => by_day.push((d, t.f("pnl_eur"))),
            }
        }
        let daily: Vec<f64> = by_day.iter().map(|(_, p)| p / cap).collect();
        let mean = if daily.is_empty() { 0.0 } else { daily.iter().sum::<f64>() / daily.len() as f64 };
        let sd = (daily.len() > 1).then(|| (daily.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / (daily.len() - 1) as f64).sqrt());
        let down: Vec<f64> = daily.iter().copied().filter(|r| *r < 0.0).collect();
        let dsd = (down.len() > 1).then(|| (down.iter().map(|r| r * r).sum::<f64>() / down.len() as f64).sqrt());
        let mut peak: Option<f64> = None;
        let mut max_dd = 0.0f64;
        for e in &elog {
            let p = peak.map(|p| p.max(e.f("equity"))).unwrap_or(e.f("equity"));
            peak = Some(p);
            if p > 0.0 {
                max_dd = max_dd.max((p - e.f("equity")) / p * 100.0);
            }
        }
        let today = self.trader.today_trades();
        let day_pnl: f64 = today.iter().map(|t| t.f("pnl_eur")).sum();
        let pick = |t: &Value| slice(t, &["ticker", "pnl_eur", "closed_at"]);
        let cmp = |a: &&Value, b: &&Value| a.f("pnl_eur").partial_cmp(&b.f("pnl_eur")).unwrap();
        let mut by_hour = group_trades(&trades, |t| local_of(&t.s("opened_at")).map(|x| x.hour().to_string()).unwrap_or_default());
        by_hour.sort_by_key(|x| x.s("name").parse::<i64>().unwrap_or(0));
        let mut by_wd =
            group_trades(&trades, |t| local_of(&t.s("opened_at")).map(|x| x.weekday().num_days_from_sunday().to_string()).unwrap_or_default());
        by_wd.sort_by_key(|x| (x.s("name").parse::<i64>().unwrap_or(0) + 6) % 7);
        let mut by_ticker = group_trades(&trades, |t| t.s("ticker"));
        by_ticker.sort_by_key(|x| -x.i("trades"));
        by_ticker.truncate(15);
        let mut by_source = group_trades(&trades, |t| t.arr("sources").first().and_then(|v| v.as_str()).unwrap_or("—").to_string());
        by_source.sort_by_key(|x| -x.i("trades"));
        by_source.truncate(15);
        let mut exposure: Map<String, Value> = Map::new();
        for p in &positions {
            let cur = exposure.get(&p.s("ticker")).map(num).unwrap_or(0.0);
            exposure.insert(p.s("ticker"), json!(round(cur + p.f("size_eur"), 2)));
        }
        let n = trades.len() as f64;
        json!({
            "trades": trades.len(), "days": by_day.len(),
            "sharpe": sd.filter(|s| *s > 0.0).map(|s| round(mean / s * 252f64.sqrt(), 2)),
            "sortino": dsd.filter(|s| *s > 0.0).map(|s| round(mean / s * 252f64.sqrt(), 2)),
            "expectancy_eur": (!trades.is_empty()).then(|| round(trades.iter().map(|t| t.f("pnl_eur")).sum::<f64>() / n, 2)),
            "avg_hold_min": (!trades.is_empty()).then(|| round(trades.iter().map(|t| t.f("minutes_held")).sum::<f64>() / n, 1)),
            "best_trade": trades.iter().max_by(cmp).map(pick), "worst_trade": trades.iter().min_by(cmp).map(pick),
            "max_drawdown_pct": round(max_dd, 2), "by_hour": by_hour, "by_weekday": by_wd, "by_ticker": by_ticker, "by_source": by_source,
            "risk": {
                "exposure_eur": round(positions.iter().map(|p| p.f("size_eur")).sum(), 2),
                "open_risk_eur": round(positions.iter().map(|p| p.f("size_eur") * cfg.f("stop_loss_pct") / 100.0).sum(), 2),
                "unrealized_eur": round(positions.iter().map(|p| p.f("unrealized_eur")).sum(), 2),
                "day_pnl_eur": round(day_pnl, 2), "daily_loss_limit_eur": cfg["daily_loss_limit_eur"],
                "trades_today": today.len(), "max_trades_per_day": cfg["max_trades_per_day"],
                "regime": self.terminal.regime(), "next_big_event": self.terminal.next_big_event(), "by_ticker": exposure,
                "capital_eur": cfg["start_capital_eur"], "stop_loss_pct": cfg["stop_loss_pct"], "take_profit_pct": cfg["take_profit_pct"]
            }
        })
    }

    pub fn export_csv(&self, kind: &str) -> String {
        let mut w = csv::Writer::from_writer(vec![]);
        let cell = |v: Option<&Value>| str_or_empty(v);
        self.store.read(|s| {
            if kind == "trades" {
                let _ = w.write_record([
                    "opened_at",
                    "closed_at",
                    "ticker",
                    "direction",
                    "size_eur",
                    "entry_price",
                    "exit_price",
                    "net_return_pct",
                    "pnl_eur",
                    "exit_reason",
                    "event_type",
                    "verification",
                    "headline",
                    "sources",
                ]);
                for t in s.arr("trades") {
                    let mut r: Vec<String> = [
                        "opened_at",
                        "closed_at",
                        "ticker",
                        "direction",
                        "size_eur",
                        "entry_price",
                        "exit_price",
                        "net_return_pct",
                        "pnl_eur",
                        "exit_reason",
                        "event_type",
                        "verification",
                        "headline",
                    ]
                    .iter()
                    .map(|k| cell(t.get(*k)))
                    .collect();
                    r.push(t.arr("sources").iter().map(|x| str_or_empty(Some(x))).collect::<Vec<_>>().join("; "));
                    let _ = w.write_record(r);
                }
            } else {
                let _ = w.write_record([
                    "published_at",
                    "source",
                    "title",
                    "url",
                    "topic",
                    "importance",
                    "content_type",
                    "credibility",
                    "summary_ru",
                    "summary_en",
                    "verification",
                ]);
                for n in s.arr("news") {
                    let a = &n["analysis"];
                    let topic = if a.has("topic") { cell(a.get("topic")) } else { cell(n.get("topic")) };
                    let _ = w.write_record([
                        cell(n.get("published_at")),
                        cell(n.get("source")),
                        cell(n.get("title")),
                        cell(n.get("url")),
                        topic,
                        cell(a.get("importance")),
                        cell(a.get("content_type")),
                        cell(a.get("credibility")),
                        cell(a.get("summary_ru")),
                        cell(a.get("summary_en")),
                        cell(n.pointer("/verification/status")),
                    ]);
                }
            }
        });
        format!("\u{feff}{}", String::from_utf8(w.into_inner().unwrap_or_default()).unwrap_or_default())
    }

    pub fn translator_status(&self) -> Value {
        json!({ "ru": self.translator.available("ru"), "en": self.translator.available("en"),
                "names": { "ru": translator::name("ru"), "en": translator::name("en") },
                "status": self.store.read(|s| s.pointer("/status/translator").cloned()) })
    }

    // ------------------------------------------------------------ main dashboard
    pub fn dashboard(&self) -> Value {
        let cfg = self.store.config();
        let eq = self.trader.equity();
        let fx = self.market.fx_info();
        let ai_ok = llm::available(&self.store);
        let ai_err = llm::local_error();
        let logs = log_recent(40);
        self.store.read(|s| {
            let trades = s.arr("trades");
            let month = Local::now().format("%Y-%m").to_string();
            let month_trades: Vec<&Value> = trades.iter().filter(|t| local_of(&t.s("closed_at")).map(|x| x.format("%Y-%m").to_string()) == Some(month.clone())).collect();
            let wins: Vec<&Value> = trades.iter().filter(|t| t.f("pnl_eur") > 0.0).collect();
            let losses: Vec<&Value> = trades.iter().filter(|t| t.f("pnl_eur") <= 0.0).collect();
            let days = parse_time(&s.s("account_started")).map(|t| (now() - t).num_seconds() as f64 / 86_400.0).unwrap_or(0.0).max(0.01);
            let realized: f64 = trades.iter().map(|t| t.f("pnl_eur")).sum();
            let sum = |v: &[&Value]| v.iter().map(|t| t.f("pnl_eur")).sum::<f64>();
            let loss_sum = -sum(&losses);
            let elog = s.arr("equity_log");
            let mut usage = s.get("claude_usage").cloned().unwrap_or(json!({}));
            if let Some(o) = usage.as_object_mut() {
                o.remove("recent_calls");
            }
            let fee_side = cfg.f("fee_pct_per_side");
            json!({
                "equity": round(eq, 2), "start_capital": cfg["start_capital_eur"], "realized": round(realized, 2),
                "unrealized": round(s.arr("positions").iter().map(|p| p.f("unrealized_eur")).sum(), 2),
                "month_pnl": round(sum(&month_trades), 2), "month_trades": month_trades.len(),
                "target": cfg["monthly_target_eur"], "stretch": cfg["monthly_stretch_eur"],
                "per_month_pace": (days >= 3.0).then(|| round(realized / days * 30.0, 2)), "days_running": round(days, 1),
                "trades": trades.len(),
                "win_rate": (!trades.is_empty()).then(|| round(wins.len() as f64 * 100.0 / trades.len() as f64, 1)),
                "avg_win": (!wins.is_empty()).then(|| round(sum(&wins) / wins.len() as f64, 2)),
                "avg_loss": (!losses.is_empty()).then(|| round(sum(&losses) / losses.len() as f64, 2)),
                "profit_factor": (loss_sum > 0.0).then(|| round(sum(&wins) / loss_sum, 2)),
                "fees_paid": round(trades.iter().map(|t| t.f("size_eur") * 2.0 * (if t.has("fee_pct") { t.f("fee_pct") } else { fee_side }) / 100.0).sum(), 2),
                "max_drawdown": max_drawdown(&elog),
                "benchmark": if s.has("benchmark") { elog.last().map(|e| e["benchmark"].clone()).unwrap_or(Value::Null) } else { Value::Null },
                "benchmark_since": s.pointer("/benchmark/at"),
                "positions": s["positions"], "recent_trades": trades.iter().rev().take(8).collect::<Vec<_>>(),
                "equity_log": downsample(&elog, 300), "status": s["status"], "claude_usage": usage, "fx": fx,
                "setup": { "finnhub": !cfg.s("finnhub_key").is_empty(), "claude": !cfg.s("anthropic_key").is_empty(), "ai": cfg["ai_engine"],
                           "ai_ok": ai_ok, "ai_error": ai_err, "demo": cfg["demo_prices"] },
                "news_count": s.arr("news").len(),
                "verified_today": s.get("stories").and_then(|v| v.as_object()).map(|o| o.values().filter(|st| st.has("verified_at") && minutes_since(&st.s("verified_at")) < 1440.0).count()).unwrap_or(0),
                "log": logs
            })
        })
    }

    pub fn news_payload(&self) -> Value {
        self.store.read(|s| {
            let mut stories: Vec<&Value> = s.get("stories").and_then(|v| v.as_object()).map(|o| o.values().collect()).unwrap_or_default();
            stories.sort_by(|a, b| b.s("first_seen").cmp(&a.s("first_seen")));
            stories.truncate(800);
            let mut keys: std::collections::HashMap<String, Vec<Value>> = stories.iter().map(|st| (st.s("key"), vec![])).collect();
            let news = s.get("news").and_then(|n| n.as_array());
            for n in news.into_iter().flatten() {
                if let Some(list) = n.get("story").and_then(|k| k.as_str()).and_then(|k| keys.get_mut(k)) {
                    list.push(slice(n, &["id", "source", "tier", "title", "url", "published_at", "analysis", "topic"]));
                }
            }
            let out: Vec<Value> = stories
                .iter()
                .map(|st| {
                    let mut x = (*st).clone();
                    if let Some(o) = x.as_object_mut() {
                        o.remove("tokens");
                        o.insert("items".into(), Value::Array(keys.remove(&st.s("key")).unwrap_or_default()));
                    }
                    x
                })
                .collect();
            let mut sources: Vec<Value> = vec![];
            for x in SOURCES.iter() {
                let v = slice(x, &["name", "tier"]);
                if !sources.contains(&v) {
                    sources.push(v);
                }
            }
            json!({ "stories": out, "pending": news.map(|a| a.iter().filter(|n| !n.has("analysis")).count()).unwrap_or(0),
                    "sources": sources, "feeds": s.pointer("/status/news/feeds") })
        })
    }

    /// what research says vs what the app measured itself
    pub fn questions_payload(&self) -> Vec<Value> {
        let ev = self.trader.shadow.evidence();
        let rc = self.research.counts()["by_question"].clone();
        let v = &ev["by_variant"];
        let h = &ev["by_horizon"];
        let g = |x: &Value, a: &str, b: &str| x.get(a).and_then(|y| y.get(b)).cloned().unwrap_or(json!({ "n": 0, "avg": 0.0 }));
        let (ver, single, late) = (g(v, "verified", "15"), g(v, "single", "15"), g(v, "late", "15"));
        let hz = |k: &str| h.get(k).cloned().unwrap_or(json!({ "n": 0, "avg": 0.0 }));
        let (h5, h60) = (hz("5"), hz("60"));
        let fresh = json!({ "n": ver.i("n") + single.i("n"), "avg": weighted(&ver, &single) });
        let enough = |xs: &[&Value]| xs.iter().all(|x| x.i("n") >= MIN_SAMPLES);
        let pct = |x: &Value| format!("{:+.2}%", x.f("avg"));
        let verdict = |k: &str| -> Option<(&'static str, String)> {
            match k {
                "priced_in" if enough(&[&fresh, &late]) => Some((
                    if late.f("avg") < fresh.f("avg") { "yes" } else { "no" },
                    tr!("свежие сигналы {a}, поздние {b} за 15 мин", a = pct(&fresh), b = pct(&late)),
                )),
                "verification" if enough(&[&ver, &single]) => Some((
                    if ver.f("avg") > single.f("avg") { "yes" } else { "no" },
                    tr!("подтверждённые {a}, один источник {b} за 15 мин", a = pct(&ver), b = pct(&single)),
                )),
                "drift" if enough(&[&h5, &h60]) => Some((
                    if h60.f("avg") > h5.f("avg") && h60.f("avg") > 0.0 { "yes" } else { "no" },
                    tr!("через 5 мин {a}, через 60 мин {b}", a = pct(&h5), b = pct(&h60)),
                )),
                "reversal" if enough(&[&h5, &h60]) => Some((
                    if h60.f("avg") < h5.f("avg") { "yes" } else { "no" },
                    tr!("через 5 мин {a}, через 60 мин {b}", a = pct(&h5), b = pct(&h60)),
                )),
                _ => None,
            }
        };
        QUESTIONS
            .iter()
            .filter(|(k, _)| *k != "not_relevant")
            .map(|(k, text)| {
                let checked = ["priced_in", "verification", "drift", "reversal"].contains(k);
                let vd = verdict(k);
                json!({ "key": k, "text": text, "articles": rc.get(*k).map(num).unwrap_or(0.0) as i64, "checked": checked,
                        "verdict": vd.as_ref().map(|x| x.0), "detail": vd.map(|x| x.1) })
            })
            .collect()
    }

    pub fn ledger_payload(&self, q: &Value) -> Value {
        let acc = if q.s("account") == "demo" { "demo" } else { "auto" };
        let period = if ["day", "week", "month", "year"].contains(&q.s("period").as_str()) { q.s("period") } else { "month".into() };
        let journal = self.ledger.journal(acc);
        let total = journal.len();
        json!({ "account": acc, "currency": crate::ledger::currency(acc), "balance": self.ledger.balance_sheet(acc),
                "statement": self.ledger.statement(acc, &period), "by_instrument": self.ledger.by_instrument(acc),
                "journal": journal.into_iter().rev().take(500).collect::<Vec<_>>(), "journal_total": total })
    }

    pub fn experiments_payload(&self, q: &Value) -> Value {
        let sh = &self.trader.shadow;
        let cfg = self.store.config();
        let hq = q.s("horizon").parse::<i64>().unwrap_or(0);
        let horizon = if [5, 15, 30, 60].contains(&hq) { hq } else { 15 };
        let f = json!({ "event": q.s("event") });
        let all = sh.samples(&f);
        let proven: Map<String, Value> = EVENT_TYPES.iter().filter_map(|e| sh.best_strategy(e).map(|b| (e.to_string(), b))).collect();
        let mut events: Vec<String> = sh.samples(&json!({ "all_variants": true })).iter().map(|x| x.s("event")).collect();
        events.sort();
        events.dedup();
        json!({ "strategies": sh.strategies(&f), "slices": sh.slices(horizon, &f), "horizon": horizon, "samples": all.len(),
                "with_path": all.iter().filter(|x| !x.arr("path").is_empty()).count(),
                "current": { "hold": cfg["hold_minutes"], "tp": cfg["take_profit_pct"], "sl": cfg["stop_loss_pct"] },
                "proven": proven, "events": events, "min_samples": MIN_SAMPLES, "proven_samples": PROVEN_SAMPLES,
                "reality": sh.reality_check(horizon) })
    }

    pub fn library_payload(&self, q: &Value) -> Value {
        let mut x = self.research.library(q);
        x["by_source"] = json!(self.research.by_source());
        x["counts"] = self.research.counts();
        x["foundations"] = research::foundations();
        x["questions"] = Value::Object(QUESTIONS.iter().map(|(k, v)| (k.to_string(), json!(v))).collect());
        x
    }

    pub fn learning_payload(&self) -> Value {
        let rows = self.learner.table();
        let trades = self.store.read(|s| s.arr("trades"));
        let by = |key: &str| -> Vec<Value> {
            let mut g: Vec<(Value, Vec<&Value>)> = vec![];
            for t in &trades {
                let k = t.get(key).cloned().unwrap_or(Value::Null);
                match g.iter_mut().find(|(x, _)| *x == k) {
                    Some((_, v)) => v.push(t),
                    None => g.push((k, vec![t])),
                }
            }
            let mut out: Vec<Value> = g
                .into_iter()
                .map(|(k, ts)| {
                    let n = ts.len() as f64;
                    json!({ "name": k, "trades": ts.len(), "win_rate": round(ts.iter().filter(|t| t.f("pnl_eur") > 0.0).count() as f64 * 100.0 / n, 1),
                            "pnl_eur": round(ts.iter().map(|t| t.f("pnl_eur")).sum(), 2), "avg_return_pct": round(ts.iter().map(|t| t.f("net_return_pct")).sum::<f64>() / n, 3) })
                })
                .collect();
            out.sort_by_key(|x| -x.i("trades"));
            out
        };
        let sh = &self.trader.shadow;
        let cfg = self.store.config();
        let hold: Map<String, Value> = EVENT_TYPES.iter().filter_map(|e| sh.best_hold(e).map(|h| (e.to_string(), json!(h)))).collect();
        json!({
            "shadow": { "evidence": sh.evidence(), "rules": sh.table().into_iter().take(40).collect::<Vec<_>>(), "recent": sh.recent(60),
                        "hold": hold, "default_hold": cfg["hold_minutes"] },
            "research": { "items": self.research.list(40), "counts": self.research.counts() }, "questions": self.questions_payload(),
            "learning_mode": cfg["learning_mode"], "rules": rows, "by_event": by("event_type"), "by_verification": by("verification"),
            "by_exit": by("exit_reason"), "trades": trades.iter().rev().take(300).collect::<Vec<_>>()
        })
    }

    pub fn portfolio_payload(&self) -> Value {
        let fx = self.market.usd_to_eur();
        let holdings = self.store.read(|s| s.arr("holdings"));
        let rows: Vec<Value> = holdings
            .into_iter()
            .map(|mut h| {
                let q = self.market.quote(&h.s("ticker"));
                let price = q.as_ref().map(|q| q.price);
                let cost = h.f("qty") * h.f("buy_price");
                let value = price.map(|p| h.f("qty") * p);
                h["price"] = opt_f(price);
                h["prev_close"] = opt_f(q.as_ref().map(|q| q.prev_close));
                h["day_change_pct"] = opt_f(q.as_ref().filter(|q| q.prev_close > 0.0).map(|q| round((q.price / q.prev_close - 1.0) * 100.0, 2)));
                h["cost_usd"] = json!(round(cost, 2));
                h["value_usd"] = opt_f(value.map(|v| round(v, 2)));
                h["pnl_usd"] = opt_f(value.map(|v| round(v - cost, 2)));
                h["pnl_pct"] = opt_f(value.filter(|_| cost > 0.0).map(|v| round((v / cost - 1.0) * 100.0, 2)));
                h["value_eur"] = opt_f(value.map(|v| round(v * fx, 2)));
                h["pnl_eur"] = opt_f(value.map(|v| round((v - cost) * fx, 2)));
                h
            })
            .collect();
        json!({ "holdings": rows, "usd_eur": fx, "prices_available": self.market.available() })
    }

    pub fn settings_payload(&self) -> Value {
        let mut cfg = self.store.config();
        if let Some(o) = cfg.as_object_mut() {
            o.remove("auth_hash"); // never leaves the app, not even masked
            for k in SECRET_KEYS {
                let v = o.get(*k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                let chars: Vec<char> = v.chars().collect();
                let masked = if v.is_empty() {
                    String::new()
                } else {
                    format!("••••{}", chars[chars.len().saturating_sub(4)..].iter().collect::<String>())
                };
                o.insert(k.to_string(), json!(masked));
            }
        }
        cfg
    }

    /// `local`: the request comes from the Mac itself. A phone may only change the settings in PHONE_SETTINGS
    /// (trading limits, notification switches and times, language): never keys, where notifications go, the
    /// broker link, the AI engine or the price mode. Returns the keys that were ignored, so the phone can say so.
    pub fn save_settings(&self, body: &Value, local: bool) -> Vec<String> {
        let mut changes = body.as_object().cloned().unwrap_or_default();
        let mut ignored = vec![];
        if !local {
            // the settings form sends every field; only report the Mac-only ones the phone actually tried to change
            let current = self.store.config();
            changes.retain(|k, v| {
                let ok = PHONE_SETTINGS.contains(&k.as_str());
                let masked = v.as_str().is_some_and(|s| s.starts_with("••••"));
                // secrets are never compared with the stored value: that would let a phone confirm a guessed key
                let secret = SECRET_KEYS.contains(&k.as_str());
                let tried = if secret { v.as_str().is_some_and(|s| !s.is_empty()) } else { current.get(k) != Some(&*v) };
                if !ok && !masked && tried {
                    ignored.push(k.clone());
                }
                ok
            });
        }
        for k in SECRET_KEYS {
            if changes.get(*k).and_then(|v| v.as_str()).map(|s| s.starts_with("••••")).unwrap_or(false) {
                changes.remove(*k);
            }
        }
        if let Some(t) = changes.get("broker_url_template").and_then(|v| v.as_str()) {
            if !t.is_empty() && !is_web_url(t) {
                changes.remove("broker_url_template"); // only http(s) links, never javascript: or file:
            }
        }
        changes.remove("auth_hash");
        changes.remove("lan_access"); // only through the Mac-only access endpoints
        let before = self.store.config();
        self.store.update_config(&changes);
        let after = self.store.config();
        if let Some(l) = after.get("language").and_then(|v| v.as_str()) {
            crate::i18n::set_language(l);
        }
        if before.s("monobank_token") != after.s("monobank_token") {
            self.mono.reset();
            log(tr!("Токен monobank изменён — начинаю загрузку выписок"));
        }
        if before.get("demo_prices") != after.get("demo_prices") {
            self.store.reset_account();
            log(tr!("Режим цен изменён — виртуальный счёт сброшен, чтобы не смешивать демо и реальные данные"));
        }
        self.wake();
        ignored
    }

    pub fn add_holding(&self, b: &Value) -> R<()> {
        let t = b.s("ticker").to_uppercase().trim().to_string();
        if !TICKER.is_match(&t) {
            return Err(tr!("Укажите тикер"));
        }
        let qty = num(b.get("qty").unwrap_or(&Value::Null));
        let price = num(b.get("buy_price").unwrap_or(&Value::Null));
        if !(qty > 0.0 && price > 0.0) {
            return Err(tr!("Количество и цена должны быть больше 0"));
        }
        let h = json!({ "id": id_for(&format!("{t}{}", now().timestamp_nanos_opt().unwrap_or(0))), "ticker": t, "qty": qty, "buy_price": price,
                        "buy_date": b.s("buy_date"), "note": b.s("note").chars().take(120).collect::<String>() });
        self.store.with(|s| arr_mut(s, "holdings").push(h));
        Ok(())
    }

    pub fn delete_holding(&self, id: &str) {
        self.store.with(|s| arr_mut(s, "holdings").retain(|h| h.s("id") != id));
    }

    // ------------------------------------------------------------ market (watchlist + instrument page)
    pub fn market_payload(&self) -> Value {
        let groups = self.store.read(|s| {
            let uniq = |v: Vec<String>| {
                let mut o: Vec<String> = vec![];
                for x in v {
                    if !o.contains(&x) {
                        o.push(x);
                    }
                }
                o
            };
            let mut signals: Vec<String> = vec![];
            if let Some(st) = s.get("stories").and_then(|v| v.as_object()) {
                for x in st.values().filter(|x| x.has("verified_at") && minutes_since(&x.s("first_seen")) < 1440.0) {
                    signals.extend(x.arr("signals").iter().map(|g| g.s("ticker")));
                }
            }
            json!({
                "positions": uniq(s.arr("positions").iter().map(|p| p.s("ticker")).collect()),
                "signals": uniq(signals),
                "portfolio": uniq(s.arr("holdings").iter().map(|h| h.s("ticker")).collect()),
                "watchlist": s["watchlist"]
            })
        });
        let mut tickers: Vec<String> = vec![];
        for k in ["positions", "signals", "portfolio", "watchlist"] {
            for t in groups.arr(k) {
                let t = t.as_str().unwrap_or("").to_string();
                if !tickers.contains(&t) {
                    tickers.push(t);
                }
            }
        }
        tickers.truncate(40);
        let quotes: Map<String, Value> = tickers
            .iter()
            .map(|t| {
                let q = self.market.quote(t).map(|q| {
                    json!({ "price": q.price, "change_pct": if q.prev_close > 0.0 { json!(round((q.price / q.prev_close - 1.0) * 100.0, 2)) } else { Value::Null }, "fresh": q.fresh })
                });
                (t.clone(), q.unwrap_or(Value::Null))
            })
            .collect();
        let names: Map<String, Value> = UNIVERSE.iter().filter(|(k, _)| tickers.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        json!({ "groups": groups, "quotes": quotes, "names": names, "universe": *UNIVERSE, "prices_available": self.market.available(),
                "broker_url_template": self.store.config()["broker_url_template"] })
    }

    pub fn ticker_payload(&self, t: &str) -> R<Value> {
        let t = t.to_uppercase();
        if !TICKER.is_match(&t) {
            return Err(tr!("Неверный тикер"));
        }
        let q = self.market.quote(&t);
        let profile = self.market.finnhub(&format!("/stock/profile2?symbol={t}"), 86_400);
        let recs = self.market.finnhub(&format!("/stock/recommendation?symbol={t}"), 6 * 3600);
        let from = (Local::now() - chrono::Duration::days(7)).format("%Y-%m-%d").to_string();
        let to = Local::now().format("%Y-%m-%d").to_string();
        let news = self.market.finnhub(&format!("/company-news?symbol={t}&from={from}&to={to}"), 900);
        let news: Vec<Value> = news
            .and_then(|n| n.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|n| FINNHUB_ALLOWED.iter().any(|(k, _, _)| n.s("source").to_lowercase().contains(k)))
            .take(15)
            .map(|n| {
                json!({ "source": n["source"], "headline": n["headline"], "url": n["url"],
                             "time": chrono::DateTime::from_timestamp(n.i("datetime"), 0).map(iso_at) })
            })
            .collect();
        let mut out = self.store.read(|s| {
            let mut stories: Vec<Value> = s
                .get("stories")
                .and_then(|v| v.as_object())
                .map(|o| o.values().filter(|st| st.arr("signals").iter().any(|g| g.s("ticker") == t)).cloned().collect())
                .unwrap_or_default();
            stories.sort_by(|a, b| b.s("first_seen").cmp(&a.s("first_seen")));
            let stories: Vec<Value> = stories
                .into_iter()
                .take(15)
                .map(|st| {
                    let mut x = slice(&st, &["headline", "status", "status_ru", "first_seen", "sources", "decisions"]);
                    x["signal"] = st.arr("signals").into_iter().find(|g| g.s("ticker") == t).unwrap_or(Value::Null);
                    x
                })
                .collect();
            json!({
                "stories": stories,
                "positions": s.arr("positions").into_iter().filter(|p| p.s("ticker") == t).collect::<Vec<_>>(),
                "trades": s.arr("trades").into_iter().filter(|x| x.s("ticker") == t).rev().take(30).collect::<Vec<_>>(),
                "holding": s.arr("holdings").into_iter().filter(|h| h.s("ticker") == t).collect::<Vec<_>>(),
                "watched": s.arr("watchlist").iter().any(|w| w.as_str() == Some(&t))
            })
        });
        let rules: Vec<Value> = self.learner.table().into_iter().filter(|r| r.s("ticker") == t).collect();
        let prof = profile.clone().filter(|p| p.as_object().map(|o| !o.is_empty()).unwrap_or(false));
        let name = prof
            .as_ref()
            .map(|p| p.s("name"))
            .filter(|n| !n.is_empty())
            .map(Value::String)
            .or_else(|| UNIVERSE.get(&t).cloned())
            .unwrap_or(Value::Null);
        out["ticker"] = json!(t);
        out["name"] = name;
        out["quote"] =
            q.map(|q| json!({ "price": q.price, "prev_close": q.prev_close, "time": iso_at(q.time), "fresh": q.fresh })).unwrap_or(Value::Null);
        out["profile"] = prof.unwrap_or(Value::Null);
        out["recommendations"] = json!(recs.and_then(|r| r.as_array().cloned()).unwrap_or_default().into_iter().take(4).collect::<Vec<_>>());
        out["company_news"] = json!(news);
        out["rules"] = json!(rules);
        out["broker_url_template"] = self.store.config()["broker_url_template"].clone();
        Ok(out)
    }

    pub fn watch(&self, b: &Value) -> R<()> {
        let t = b.s("ticker").to_uppercase().trim().to_string();
        if !TICKER.is_match(&t) {
            return Err(tr!("Неверный тикер"));
        }
        let on = b.b("on");
        self.store.with(|s| {
            let w = arr_mut(s, "watchlist");
            if on {
                if !w.iter().any(|x| x.as_str() == Some(&t)) {
                    w.push(json!(t));
                }
            } else {
                w.retain(|x| x.as_str() != Some(&t));
            }
            w.truncate(30);
        });
        Ok(())
    }

    pub fn translate_first(&self, b: &Value) -> Value {
        let ids: Vec<String> = b.arr("ids").iter().map(|v| str_or_empty(Some(v))).collect();
        json!({ "queued": self.analyzer.prioritize(&ids) })
    }

    /// quick search (⌘K): news of the last 48 h, bank transactions, tickers; every word must match
    pub fn search(&self, q: &str, scope: &str) -> Value {
        let words: Vec<String> = q.to_lowercase().split_whitespace().take(8).map(String::from).collect();
        if words.is_empty() {
            return json!({ "news": [], "transactions": [], "tickers": [] });
        }
        let hit = |text: &str| {
            let t = text.to_lowercase();
            words.iter().all(|w| t.contains(w.as_str()))
        };
        let mut out = Map::new();
        self.store.read(|s| {
            if scope == "all" || scope == "news" {
                let mut by_story: Vec<(String, &Value)> = vec![];
                for n in s.get("news").and_then(|v| v.as_array()).into_iter().flatten() {
                    let a = &n["analysis"];
                    let text = [n.get("title"), n.get("summary"), a.get("summary_ru"), a.get("summary_en"), n.get("source")]
                        .iter()
                        .filter_map(|x| x.and_then(|v| v.as_str()))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !hit(&text) {
                        continue;
                    }
                    let k = if n.has("story") { n.s("story") } else { n.s("id") };
                    match by_story.iter_mut().find(|(x, _)| *x == k) {
                        Some(e) if n.s("published_at") > e.1.s("published_at") => e.1 = n,
                        Some(_) => {}
                        None => by_story.push((k, n)),
                    }
                }
                let mut list: Vec<&Value> = by_story.into_iter().map(|(_, n)| n).collect();
                list.sort_by(|a, b| b.s("published_at").cmp(&a.s("published_at")));
                let news: Vec<Value> = list
                    .into_iter()
                    .take(40)
                    .map(|n| {
                        let st = s.get("stories").and_then(|x| x.get(n.s("story"))).cloned().unwrap_or(json!({}));
                        let mut x = slice(n, &["id", "source", "title", "url", "published_at"]);
                        x["story"] = n.get("story").cloned().unwrap_or(Value::Null);
                        x["summary_ru"] = st.get("summary_ru").cloned().unwrap_or(Value::Null);
                        x["summary_en"] = st.get("summary_en").cloned().unwrap_or(Value::Null);
                        x["importance"] = st
                            .get("importance")
                            .filter(|v| !v.is_null())
                            .cloned()
                            .or_else(|| n.pointer("/analysis/importance").cloned())
                            .unwrap_or(Value::Null);
                        x["status"] = st.get("status").cloned().unwrap_or(Value::Null);
                        x["topic"] = st.get("topic").filter(|v| !v.is_null()).cloned().or_else(|| n.get("topic").cloned()).unwrap_or(Value::Null);
                        x
                    })
                    .collect();
                out.insert("news".into(), json!(news));
            }
            if scope == "all" || scope == "tx" {
                let fin = &s["finance"];
                let names: std::collections::HashMap<String, Value> = fin.arr("accounts").iter().map(|a| (a.s("id"), a["name"].clone())).collect();
                let tx: Vec<Value> = fin
                    .get("transactions")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter(|t| {
                        hit(&[t.s("description"), t.s("comment"), t.s("counter_name"), t.s("category"), str_or_empty(t.get("amount"))].join(" "))
                    })
                    .take(30)
                    .map(|t| {
                        let mut x = slice(t, &["id", "time", "amount", "currency", "description", "category"]);
                        x["account"] = names.get(&t.s("account")).cloned().unwrap_or(Value::Null);
                        x
                    })
                    .collect();
                out.insert("transactions".into(), json!(tx));
            }
        });
        if scope == "all" || scope == "tickers" {
            let t: Vec<Value> = UNIVERSE
                .iter()
                .filter(|(t, n)| hit(&format!("{t} {}", str_or_empty(Some(n)))))
                .take(10)
                .map(|(t, n)| json!({ "ticker": t, "name": n }))
                .collect();
            out.insert("tickers".into(), json!(t));
        }
        Value::Object(out)
    }

    // ------------------------------------------------------------ phone alerts
    pub fn notify_payload(&self) -> Value {
        let cfg = self.store.config();
        json!({ "channels": self.notifier.channels(&cfg),
                "log": self.store.read(|s| s.pointer("/notify/log").and_then(|v| v.as_array()).map(|a| a.iter().take(30).cloned().collect::<Vec<_>>()).unwrap_or_default()) })
    }

    pub fn notify_test(&self, b: &Value) -> R<Value> {
        let ch = b.s("channel");
        if !["telegram", "imessage", "whatsapp"].contains(&ch.as_str()) {
            return Err(tr!("Неизвестный канал"));
        }
        if !self.notifier.channels(&self.store.config()).contains(&ch.as_str()) {
            return Err(tr!("Сначала заполните и сохраните настройки этого канала"));
        }
        let text = format!("{}\n{}", tr!("✅ W1ssLock: тестовое уведомление. Канал работает."), Local::now().format("%d.%m.%Y %H:%M"));
        let r = self.notifier.deliver(&text, "test", Some(&ch), 0);
        Ok(json!({ "result": r.get(&ch).cloned().unwrap_or(Value::Null) }))
    }

    pub fn telegram_chat(&self) -> R<Value> {
        let r = self.notifier.telegram_chat_id()?;
        let mut m = Map::new();
        m.insert("notify_telegram_chat".into(), r["chat_id"].clone());
        self.store.update_config(&m);
        Ok(r)
    }

    // ------------------------------------------------------------ personal finance
    pub fn finance_payload(&self, month: &str) -> Value {
        let month = if MONTH.is_match(month) { month.to_string() } else { Local::now().format("%Y-%m").to_string() };
        let rates = self.rates.get();
        let fx = self.market.usd_to_eur();
        let cfg = self.store.config();
        let ai = llm::available(&self.store);
        let usd = rates.get("USD").copied().unwrap_or(0.0);
        let now_s = chrono::Utc::now().timestamp();
        self.store.read(|s| {
            let invest_usd: f64 = s.arr("holdings").iter().map(|h| h.f("qty") * h.f("buy_price")).sum();
            let fin = &s["finance"];
            let accounts: Vec<Value> = fin
                .arr("accounts")
                .into_iter()
                .map(|mut a| {
                    a["balance_uah"] = json!(round(finance::to_uah(a.f("balance"), &a.s("currency"), &rates), 2));
                    a
                })
                .collect();
            let start = now_s - cfg.i("finance_backfill_months") * 30 * 86_400;
            let cursors = fin.pointer("/mono/cursors").cloned().unwrap_or(json!({}));
            let progress: Vec<f64> = fin
                .arr("accounts")
                .iter()
                .filter(|a| a.s("bank") == "monobank" && a.b("synced"))
                .map(|a| {
                    let back = cursors.get(a.s("id")).filter(|c| c.has("back")).map(|c| c.i("back")).unwrap_or(now_s);
                    ((now_s - back) as f64 / (now_s - start).max(1) as f64).min(1.0)
                })
                .collect();
            let cash: f64 = accounts.iter().map(|a| a.f("balance_uah")).sum();
            let total = cash + invest_usd * usd;
            let r3: Map<String, Value> = ["USD", "EUR", "PLN"].iter().filter_map(|c| rates.get(*c).map(|v| (c.to_string(), json!(v)))).collect();
            json!({
                "summary": finance::summary(fin, &rates, &month), "accounts": accounts,
                "net_worth": { "cash_uah": round(cash, 2), "investments_uah": round(invest_usd * usd, 2), "total_uah": round(total, 2),
                               "total_eur": rates.get("EUR").map(|e| round(total / e, 2)) },
                "subscriptions": finance::subscriptions(fin, &rates), "categories": finance::CATEGORIES,
                "rates": r3, "rates_date": self.rates.date(), "usd_eur": fx,
                "monobank": { "configured": !cfg.s("monobank_token").is_empty(),
                              "progress": (!progress.is_empty()).then(|| (progress.iter().sum::<f64>() / progress.len() as f64 * 100.0).round() as i64),
                              "status": s.pointer("/status/monobank"), "client": fin.pointer("/mono/client_name") },
                "claude": ai, "transactions_total": fin.arr("transactions").len(), "import_mappings": fin.get("import_mappings").cloned().unwrap_or(json!({}))
            })
        })
    }

    pub fn transactions_payload(&self, q: &Value) -> Value {
        self.store.read(|s| {
            let fin = &s["finance"];
            let needle = q.s("q").trim().to_lowercase();
            let list: Vec<&Value> = fin
                .get("transactions")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter(|t| !MONTH.is_match(&q.s("month")) || finance::month_of(t) == q.s("month"))
                .filter(|t| q.s("category").is_empty() || t.s("category") == q.s("category"))
                .filter(|t| q.s("account").is_empty() || t.s("account") == q.s("account"))
                .filter(|t| {
                    needle.is_empty() || format!("{} {} {}", t.s("description"), t.s("comment"), t.s("counter_name")).to_lowercase().contains(&needle)
                })
                .collect();
            let names: std::collections::HashMap<String, Value> = fin.arr("accounts").iter().map(|a| (a.s("id"), a["name"].clone())).collect();
            json!({ "total": list.len(), "transactions": list.iter().take(500).map(|t| {
                let mut x = (*t).clone();
                x["account_name"] = names.get(&t.s("account")).cloned().unwrap_or_else(|| t["bank"].clone());
                x
            }).collect::<Vec<_>>() })
        })
    }

    pub fn set_category(&self, b: &Value) -> R<()> {
        let cat = b.s("category");
        if !finance::CATEGORIES.contains(&cat.as_str()) {
            return Err(tr!("Неизвестная категория"));
        }
        let id = b.s("id");
        let all = b.b("apply_all");
        self.store.with(|s| {
            let fin = &mut s["finance"];
            let desc = fin.arr("transactions").iter().find(|t| t.s("id") == id).map(|t| t.s("description"));
            let Some(desc) = desc else { return Err(tr!("Операция не найдена")) };
            if all {
                let key = finance::norm_desc(&desc);
                if !key.is_empty() {
                    obj_mut(fin, "rules").insert(key.clone(), json!(cat));
                }
                for t in arr_mut(fin, "transactions").iter_mut() {
                    if finance::norm_desc(&t.s("description")) == key {
                        t["category"] = json!(cat);
                        t["category_source"] = json!("rule");
                    }
                }
            } else if let Some(t) = arr_mut(fin, "transactions").iter_mut().find(|t| t.s("id") == id) {
                t["category"] = json!(cat);
                t["category_source"] = json!("manual");
            }
            Ok(())
        })
    }

    pub fn set_budget(&self, b: &Value) -> R<()> {
        let cat = b.s("category");
        if !finance::CATEGORIES.contains(&cat.as_str()) {
            return Err(tr!("Неизвестная категория"));
        }
        let limit = num(b.get("limit").unwrap_or(&Value::Null));
        self.store.with(|s| {
            let bud = obj_mut(&mut s["finance"], "budgets");
            if limit > 0.0 {
                bud.insert(cat, json!(round(limit, 2)));
            } else {
                bud.remove(&cat);
            }
        });
        Ok(())
    }

    pub fn import_preview(&self, b: &Value) -> R<Value> {
        let rows = importer::parse(&b.s("filename"), &b.s("data"))?;
        if rows.is_empty() {
            return Err(tr!("В файле нет строк"));
        }
        let token = id_for(&format!("{}{}", b.s("filename"), now().timestamp_nanos_opt().unwrap_or(0)));
        let header = importer::guess_header(&rows);
        let out = json!({ "token": token, "rows": rows.iter().take(header + 12).collect::<Vec<_>>(), "header_row": header, "row_count": rows.len() });
        let mut im = self.imports.lock().unwrap();
        while im.len() > 5 {
            im.remove(0);
        }
        im.push((token, rows));
        Ok(out)
    }

    pub fn import_commit(&self, b: &Value) -> R<Value> {
        let token = b.s("token");
        let rows = self.imports.lock().unwrap().iter().find(|(t, _)| *t == token).map(|(_, r)| r.clone());
        let Some(rows) = rows else { return Err(tr!("Файл устарел — загрузите его ещё раз")) };
        let mut m = b.get("mapping").cloned().filter(|v| v.is_object()).unwrap_or(json!({}));
        let empty = |k: &str| str_or_empty(m.get(k)).is_empty();
        if empty("date") {
            return Err(tr!("Выберите колонку с датой"));
        }
        if empty("amount") && empty("debit") && empty("credit") {
            return Err(tr!("Выберите колонку суммы (или списание/зачисление)"));
        }
        let bank = if m.s("bank").trim().is_empty() { "Sense Bank".to_string() } else { m.s("bank").trim().to_string() };
        m["bank"] = json!(bank);
        m["account"] = json!(if m.s("account").trim().is_empty() { format!("{bank} карта") } else { m.s("account").trim().to_string() });
        m["account_currency"] = json!(if CUR3.is_match(&m.s("account_currency")) { m.s("account_currency") } else { "UAH".into() });
        let (txs, skipped) = importer::build_transactions(&rows, &m);
        if txs.is_empty() {
            return Err(tr!("Не найдено ни одной операции — проверьте выбор колонок"));
        }
        let n = txs.len();
        let acc_id = format!("imp:{}", id_for(&m.s("account")));
        let added = self.store.with(|s| {
            let fin = &mut s["finance"];
            let accs = arr_mut(fin, "accounts");
            if !accs.iter().any(|a| a.s("id") == acc_id) {
                accs.push(json!({ "id": acc_id, "bank": m["bank"], "kind": "card", "name": m["account"], "currency": m["account_currency"],
                                  "balance": 0.0, "synced": false, "manual": true }));
            }
            let added = add_transactions(fin, txs);
            let mut saved = m.clone();
            saved.as_object_mut().unwrap().remove("account");
            obj_mut(fin, "import_mappings").insert(m.s("bank"), saved);
            added
        });
        self.imports.lock().unwrap().retain(|(t, _)| *t != token);
        log(tr!("Импорт {bank}: +{n} операций (пропущено строк: {s})", bank = m.s("bank"), n = added, s = skipped));
        Ok(json!({ "added": added, "duplicates": n - added, "skipped": skipped }))
    }

    pub fn update_account(&self, b: &Value) -> R<()> {
        let id = b.s("id");
        self.store.with(|s| {
            let accs = arr_mut(&mut s["finance"], "accounts");
            let Some(a) = accs.iter_mut().find(|x| x.s("id") == id) else { return Err(tr!("Счёт не найден")) };
            if !b.s("name").trim().is_empty() {
                a["name"] = json!(b.s("name").trim());
            }
            if a.b("manual") && b.get("balance").map(|v| !v.is_null()).unwrap_or(false) {
                a["balance"] = json!(num(&b["balance"]));
            }
            Ok(())
        })
    }

    pub fn ask(&self, b: &Value) -> R<Value> {
        let q = b.s("question").trim().to_string();
        if q.is_empty() {
            return Err(tr!("Введите вопрос"));
        }
        Ok(json!({ "answer": self.fin_ai.answer(&q.chars().take(1000).collect::<String>())? }))
    }

    pub fn categorize_now(&self) -> Value {
        json!({ "changed": self.fin_ai.categorize_pending() })
    }

    pub fn stats(&self) -> Value {
        let cfg = self.store.config();
        self.store.read(|s| {
            json!({ "trades": s.arr("trades").iter().map(|t| json!([t["closed_at"], t["pnl_eur"], t["ticker"], t["net_return_pct"]])).collect::<Vec<_>>(),
                    "account_started": s["account_started"], "start_capital": cfg["start_capital_eur"],
                    "target": cfg["monthly_target_eur"], "stretch": cfg["monthly_stretch_eur"] })
        })
    }
}

fn weighted(a: &Value, b: &Value) -> f64 {
    let n = a.i("n") + b.i("n");
    if n == 0 {
        0.0
    } else {
        round((a.f("avg") * a.i("n") as f64 + b.f("avg") * b.i("n") as f64) / n as f64, 3)
    }
}

fn max_drawdown(elog: &[Value]) -> f64 {
    let mut peak: Option<f64> = None;
    let mut dd = 0.0f64;
    for e in elog {
        let p = peak.map(|p| p.max(e.f("equity"))).unwrap_or(e.f("equity"));
        peak = Some(p);
        dd = dd.max(p - e.f("equity"));
    }
    round(dd, 2)
}
