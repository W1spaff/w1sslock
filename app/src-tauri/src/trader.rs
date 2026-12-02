//! Virtual trading on verified stories + learning from results. No real orders, ever.
use crate::market::Prices;
use crate::shadow::{Shadow, MIN_SAMPLES};
use crate::store::Store;
use crate::terminal::Terminal;
use crate::tr;
use crate::util::*;
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};

/// Cost per side (broker fee + half the spread) by liquidity; anything not listed uses Settings.
pub const LIQUID_ETFS: &[&str] = &[
    "SPY", "QQQ", "IWM", "DIA", "TLT", "IEF", "SHY", "GLD", "SLV", "XLE", "XLF", "XLK", "XLV", "XLU", "XLP", "XLY", "XLB", "XLI", "XLC", "XLRE",
    "EEM", "FXI", "EWG", "EWJ",
];
pub const LARGE_STOCKS: &[&str] = &[
    "AAPL", "MSFT", "NVDA", "AMZN", "GOOGL", "META", "TSLA", "AMD", "INTC", "JPM", "GS", "XOM", "CVX", "PFE", "LLY", "WMT", "BA", "TSM", "LMT",
    "RTX", "NOC", "GD", "CAT",
];

pub fn cost_pct(ticker: &str, cfg: &Value) -> f64 {
    if LIQUID_ETFS.contains(&ticker) {
        0.03
    } else if LARGE_STOCKS.contains(&ticker) {
        0.05
    } else if ticker.starts_with("BINANCE:") {
        0.10
    } else {
        cfg.f("fee_pct_per_side")
    }
}

// ---------------------------------------------------------------- Learner
const MIN_TRADES: f64 = 5.0;
const DISABLE_AFTER: f64 = 15.0;
const EXPLORE_P: f64 = 0.1;

pub struct Learner {
    store: Arc<Store>,
    pub shadow: OnceLock<Arc<Shadow>>,
}

pub fn rule_key(event: &str, ticker: &str, dir: &str) -> String {
    format!("{event}|{ticker}|{dir}")
}

fn weight_for_stats(r: &Value) -> (f64, &'static str) {
    let n = r.f("n");
    let avg = r.f("sum_ret") / n;
    let win = r.f("wins") / n;
    if avg < 0.0 && n >= DISABLE_AFTER {
        (0.0, "отключено: убыточно")
    } else if avg < 0.0 {
        (0.5, "на испытании: пока в минусе")
    } else if win > 0.5 {
        ((1.0 + avg).min(2.0), "работает — размер увеличен")
    } else {
        (1.0, "нейтрально")
    }
}

impl Learner {
    pub fn new(store: Arc<Store>) -> Self {
        Learner { store, shadow: OnceLock::new() }
    }

    pub fn record(&self, trade: &Value) {
        self.store.with(|s| {
            let rules = obj_mut(s, "rules");
            let r = rules.entry(trade.s("rule")).or_insert_with(|| json!({ "n": 0, "wins": 0, "sum_ret": 0.0, "sum_pnl": 0.0 }));
            r["n"] = json!(r.i("n") + 1);
            if trade.f("net_return_pct") > 0.0 {
                r["wins"] = json!(r.i("wins") + 1);
            }
            r["sum_ret"] = fnum(r.f("sum_ret") + trade.f("net_return_pct"));
            r["sum_pnl"] = fnum(r.f("sum_pnl") + trade.f("pnl_eur"));
            r["last_at"] = json!(trade.s("closed_at"));
        });
    }

    fn rule(&self, rule: &str) -> Option<Value> {
        self.store.read(|s| s.pointer("/rules").and_then(|r| r.get(rule)).cloned())
    }

    /// (weight, label)
    pub fn weight(&self, rule: &str) -> (f64, &'static str) {
        match self.rule(rule) {
            Some(r) if r.f("n") >= MIN_TRADES => {
                let (w, l) = weight_for_stats(&r);
                if w == 0.0 && rand::random::<f64>() < EXPLORE_P {
                    (0.25, "отключено, пробная сделка")
                } else {
                    (w, l)
                }
            }
            _ => self.shadow_weight(rule, true),
        }
    }

    /// Status without the random test trade (for the learning journal)
    pub fn status(&self, rule: &str) -> &'static str {
        match self.rule(rule) {
            Some(r) if r.f("n") >= MIN_TRADES => weight_for_stats(&r).1,
            _ => self.shadow_weight(rule, false).1,
        }
    }

    /// Few real trades yet: decide by the shadow tests (15-minute result after costs).
    fn shadow_weight(&self, rule: &str, explore: bool) -> (f64, &'static str) {
        let Some(sh) = self.shadow.get() else { return (0.25, "мало данных — пробная сделка малым размером") };
        let a = sh.rule_result(rule, 15);
        if a.f("n") < MIN_SAMPLES as f64 {
            return (0.25, "мало данных — пробная сделка малым размером");
        }
        if a.f("avg") < 0.0 {
            if explore && rand::random::<f64>() < EXPLORE_P {
                (0.25, "отключено, пробная сделка")
            } else {
                (0.0, "отключено: теневые тесты убыточны")
            }
        } else if a.f("avg") > 0.05 {
            (1.25, "теневые тесты в плюсе — размер увеличен")
        } else {
            (1.0, "нейтрально")
        }
    }

    pub fn table(&self) -> Vec<Value> {
        let mut rows: Vec<Value> = self.store.read(|s| {
            s.get("rules")
                .and_then(|r| r.as_object())
                .map(|o| {
                    o.iter()
                        .map(|(k, r)| {
                            let p: Vec<&str> = k.split('|').collect();
                            let (w, label) =
                                if r.f("n") < MIN_TRADES { (1.0, "новое правило — проверяем") } else { weight_for_stats(r) };
                            let n = r.f("n").max(1.0);
                            json!({ "rule": k, "event_type": p.first(), "ticker": p.get(1), "direction": p.get(2), "trades": r.i("n"),
                                    "win_rate": round(r.f("wins") / n * 100.0, 1), "avg_return_pct": round(r.f("sum_ret") / n, 3),
                                    "pnl_eur": round(r.f("sum_pnl"), 2), "weight": round(w, 2), "status": label })
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        rows.sort_by(|a, b| b.i("trades").cmp(&a.i("trades")));
        rows
    }

    pub fn summary_for_prompt(&self) -> String {
        let rows = self.table();
        if rows.is_empty() {
            return "(no trades yet)".into();
        }
        rows.iter()
            .take(40)
            .map(|r| format!("{}: {} trades, {}% wins, avg net {}%", r.s("rule"), r.i("trades"), r.f("win_rate"), r.f("avg_return_pct")))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// ---------------------------------------------------------------- Trader
pub const HARD_STOP_PCT: f64 = 3.0; // proven strategy without a stop loss still gets a 3 % emergency stop

pub struct Trader {
    store: Arc<Store>,
    market: Arc<dyn Prices>,
    learner: Arc<Learner>,
    pub shadow: Arc<Shadow>,
    pub terminal: OnceLock<Arc<Terminal>>,
}

impl Trader {
    pub fn new(store: Arc<Store>, market: Arc<dyn Prices>, learner: Arc<Learner>) -> Self {
        let shadow = Arc::new(Shadow::new(store.clone(), market.clone()));
        let _ = learner.shadow.set(shadow.clone());
        Trader { store, market, learner, shadow, terminal: OnceLock::new() }
    }

    pub fn set_terminal(&self, t: Arc<Terminal>) {
        let _ = self.terminal.set(t.clone());
        let _ = self.shadow.terminal.set(t);
    }

    pub fn run_once(&self) {
        if !self.market.available() {
            return;
        }
        self.shadow.run_once();
        self.set_benchmark();
        self.open_new_positions();
        self.manage_positions();
        self.snapshot_equity();
    }

    pub fn equity(&self) -> f64 {
        let cap = self.store.config().f("start_capital_eur");
        self.store.read(|s| {
            let realized: f64 = s.arr("trades").iter().map(|t| t.f("pnl_eur")).sum();
            let unrealized: f64 = s.arr("positions").iter().map(|p| p.f("unrealized_eur")).sum();
            cap + realized + unrealized
        })
    }

    pub fn max_trades(cfg: &Value) -> i64 {
        if cfg.b("learning_mode") {
            cfg.i("max_trades_per_day").max(40)
        } else {
            cfg.i("max_trades_per_day")
        }
    }

    pub fn max_open(cfg: &Value) -> i64 {
        if cfg.b("learning_mode") {
            cfg.i("max_open_positions").max(15)
        } else {
            cfg.i("max_open_positions")
        }
    }

    fn set_benchmark(&self) {
        if self.store.read(|s| s.has("benchmark")) {
            return;
        }
        let Some(q) = self.market.quote("SPY") else { return };
        if !q.fresh {
            return;
        }
        self.store.with(|s| s["benchmark"] = json!({ "ticker": "SPY", "price": q.price, "at": iso() }));
    }

    pub fn open_new_positions(&self) {
        let cfg = self.store.config();
        let single_ok = cfg.b("learning_mode") && self.shadow.single_source_ok();
        let stories: Vec<Value> = self.store.read(|s| {
            s.get("stories")
                .and_then(|v| v.as_object())
                .map(|o| {
                    o.values()
                        .filter(|st| {
                            !st.b("traded")
                                && (st.has("verified_at") || (single_ok && st.s("status") == "single_source" && !st.arr("signals").is_empty()))
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        });
        for st in stories {
            let mut decisions: Vec<String> = vec![];
            let age = minutes_since(&st.s("first_seen"));
            if age > cfg.f("max_signal_age_min") {
                decisions.push(tr!("Пропущено: новости {n} мин — рынок уже учёл", n = age.round() as i64));
            } else if st.arr("signals").is_empty() {
                decisions.push(tr!("Нет торгового сигнала (событие не влияет на рынок)"));
            } else {
                let mut sigs = st.arr("signals");
                sigs.sort_by(|a, b| b.f("confidence").partial_cmp(&a.f("confidence")).unwrap_or(std::cmp::Ordering::Equal));
                for sg in sigs {
                    decisions.push(self.try_open(&st, &sg, &cfg));
                }
            }
            let key = st.s("key");
            self.store.with(|s| {
                if let Some(live) = s.get_mut("stories").and_then(|v| v.get_mut(&key)) {
                    live["traded"] = json!(true);
                    live["decisions"] = json!(decisions);
                }
            });
        }
    }

    pub fn try_open(&self, st: &Value, sg: &Value, cfg: &Value) -> String {
        let t = sg.s("ticker");
        let label = format!("{} {}", t, tr!(if sg.s("direction") == "long" { "рост" } else { "падение" }));
        if sg.f("confidence") < cfg.f("min_confidence") {
            return tr!("{l}: уверенность {c}% ниже порога", l = label, c = (sg.f("confidence") * 100.0).round() as i64);
        }
        let open: Vec<String> = self.store.read(|s| s.arr("positions").iter().map(|p| p.s("ticker")).collect());
        if open.contains(&t) {
            return tr!("{l}: уже есть открытая позиция", l = label);
        }
        if open.len() as i64 >= Self::max_open(cfg) {
            return tr!("{l}: достигнут лимит открытых позиций", l = label);
        }
        // risk limits for the day (~97 % of persistent day traders lose money: losses must stay small)
        let today = self.today_trades();
        let day_pnl: f64 = today.iter().map(|x| x.f("pnl_eur")).sum();
        if day_pnl <= -cfg.f("daily_loss_limit_eur").abs() {
            return tr!("{l}: дневной лимит убытка {lim} € достигнут — до завтра без новых сделок", l = label, lim = cfg.i("daily_loss_limit_eur"));
        }
        if today.len() as i64 >= Self::max_trades(cfg) {
            return tr!("{l}: достигнут лимит {n} сделок в день", l = label, n = Self::max_trades(cfg));
        }
        let rule = rule_key(&st.s("event_type"), &t, &sg.s("direction"));
        let (w, wlabel) = self.learner.weight(&rule);
        if w <= 0.0 {
            return tr!("{l}: правило отключено обучением ({w})", l = label, w = tr!(wlabel));
        }
        let Some(q) = self.market.quote(&t) else { return tr!("{l}: нет цены", l = label) };
        if !q.fresh {
            return tr!("{l}: биржа закрыта", l = label);
        }
        // prices absorb news within minutes: a big move already in our direction = priced in
        if q.prev_close > 0.0 {
            let moved = (q.price / q.prev_close - 1.0) * 100.0 * if sg.s("direction") == "long" { 1.0 } else { -1.0 };
            if moved > cfg.f("max_premove_pct") {
                return tr!("{l}: цена уже сдвинулась на {m}% — новость, скорее всего, уже учтена", l = label, m = round(moved, 1));
            }
        }
        let term = self.terminal.get();
        if let Some(term) = term {
            let macro_ev = ["central_bank", "inflation_jobs_data"].contains(&st.s("event_type").as_str());
            if !macro_ev {
                if let Some(ev) = term.big_event_near(cfg.f("event_pause_min")) {
                    return tr!("{l}: пауза — скоро важная публикация «{e}» ({c})", l = label, e = ev.s("title"), c = ev.s("country"));
                }
            }
            if term.earnings_today(&t) && st.s("event_type") != "company_earnings" {
                return tr!("{l}: сегодня отчёт компании — по другим новостям не торгуем", l = label);
            }
        }
        let regime = term.map(|t| t.regime()).unwrap_or_else(|| "unknown".into());
        let single = st.s("status") == "single_source";
        let mut size = round(cfg.f("position_size_eur") * w * if regime == "stress" { 0.5 } else { 1.0 } * if single { 0.5 } else { 1.0 }, 2);
        let strat = self.shadow.best_strategy(&st.s("event_type"));
        let hold = match &strat {
            Some(s) => s.i("hold"),
            None => self.shadow.best_hold(&st.s("event_type")).unwrap_or(cfg.i("hold_minutes")),
        };
        let tp_pct = match &strat {
            Some(s) => {
                if s.has("tp") {
                    s.f("tp")
                } else {
                    100.0
                }
            }
            None => cfg.f("take_profit_pct"),
        };
        let sl_pct = match &strat {
            Some(s) => {
                if s.has("sl") {
                    s.f("sl")
                } else {
                    HARD_STOP_PCT
                }
            }
            None => cfg.f("stop_loss_pct"),
        };
        let used: f64 = self.store.read(|s| s.arr("positions").iter().map(|p| p.f("size_eur")).sum());
        let free = self.equity() - used;
        size = size.min(free);
        if size < 50.0 {
            return tr!("{l}: нет свободного капитала", l = label);
        }
        let dir = if sg.s("direction") == "long" { 1.0 } else { -1.0 };
        let pos = json!({
            "id": id_for(&format!("{t}{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0))), "ticker": t, "direction": sg.s("direction"),
            "entry_price": q.price, "last_price": q.price, "opened_at": iso(), "size_eur": size,
            "take_profit": round(q.price * (1.0 + dir * tp_pct / 100.0), 4), "stop_loss": round(q.price * (1.0 - dir * sl_pct / 100.0), 4),
            "strategy": strat.as_ref().map(|s| slice(s, &["hold", "tp", "sl"])),
            "exit_due": iso_at(now() + chrono::Duration::minutes(hold)), "hold_minutes": hold, "unrealized_eur": 0.0,
            "story": st.s("key"), "headline": st.s("headline"), "event_type": st.s("event_type"),
            "verification": if single { "Один источник (учебный режим)".to_string() } else { st.s("status_ru") },
            "sources": st.get("sources").cloned().unwrap_or(json!([])), "confidence": sg.f("confidence"), "reason": sg.s("reason_ru"),
            "rule": rule, "weight": w, "weight_label": wlabel, "regime": regime, "demo": self.market.demo(), "fee_pct": cost_pct(&t, cfg)
        });
        self.store.with(|s| arr_mut(s, "positions").push(pos));
        log(tr!(
            "ОТКРЫТО {t} {dir} {size}€ @ {price} — {h}",
            t = t,
            dir = sg.s("direction"),
            size = size,
            price = q.price,
            h = st.s("headline").chars().take(70).collect::<String>()
        ));
        tr!("{l}: ОТКРЫТА позиция {size}€ (вес {w}, {wl})", l = label, size = size.round() as i64, w = round(w, 2), wl = tr!(wlabel))
    }

    pub fn manage_positions(&self) {
        let cfg = self.store.config();
        let positions = self.store.read(|s| s.arr("positions"));
        for p in positions {
            let Some(q) = self.market.quote(&p.s("ticker")) else { continue };
            let dir = if p.s("direction") == "long" { 1.0 } else { -1.0 };
            let gross = (q.price / p.f("entry_price") - 1.0) * dir * 100.0;
            let fee = if p.has("fee_pct") { p.f("fee_pct") } else { cfg.f("fee_pct_per_side") };
            let net_now = gross - 2.0 * fee;
            let reason = if dir * (q.price - p.f("take_profit")) >= 0.0 {
                Some("тейк-профит")
            } else if dir * (q.price - p.f("stop_loss")) <= 0.0 {
                Some("стоп-лосс")
            } else if parse_time(&p.s("exit_due")).map(|t| now() >= t).unwrap_or(false) {
                Some("время вышло")
            } else {
                None
            };
            if let Some(r) = reason {
                self.close(&p, q.price, gross, net_now, r);
            } else {
                let id = p.s("id");
                self.store.with(|s| {
                    if let Some(live) = arr_mut(s, "positions").iter_mut().find(|x| x.s("id") == id) {
                        live["last_price"] = json!(q.price);
                        live["unrealized_eur"] = fnum(round(p.f("size_eur") * net_now / 100.0, 2));
                        live["unrealized_pct"] = fnum(round(net_now, 3));
                    }
                });
            }
        }
    }

    fn close(&self, p: &Value, price: f64, gross: f64, net: f64, reason: &str) {
        let mut trade = p.clone();
        trade["exit_price"] = json!(price);
        trade["closed_at"] = json!(iso());
        trade["exit_reason"] = json!(reason);
        trade["gross_return_pct"] = fnum(round(gross, 3));
        trade["net_return_pct"] = fnum(round(net, 3));
        trade["pnl_eur"] = fnum(round(p.f("size_eur") * net / 100.0, 2));
        trade["minutes_held"] = fnum(round(minutes_since(&p.s("opened_at")), 1));
        if let Some(o) = trade.as_object_mut() {
            o.remove("unrealized_eur");
            o.remove("unrealized_pct");
        }
        let id = p.s("id");
        let t2 = trade.clone();
        self.store.with(|s| {
            arr_mut(s, "positions").retain(|x| x.s("id") != id);
            arr_mut(s, "trades").push(t2);
        });
        self.learner.record(&trade);
        log(tr!(
            "ЗАКРЫТО {t} {reason}: {pnl}€ ({pct}%)",
            t = p.s("ticker"),
            reason = tr!(reason),
            pnl = fmt_signed(trade.f("pnl_eur"), 2),
            pct = fmt_signed(net, 2)
        ));
    }

    fn snapshot_equity(&self) {
        let last = self.store.read(|s| s.arr("equity_log").last().cloned());
        if let Some(l) = last {
            if minutes_since(&l.s("at")) < 5.0 {
                return;
            }
        }
        let eq = round(self.equity(), 2);
        let bench = self.benchmark_equity();
        self.store.with(|s| {
            let log = arr_mut(s, "equity_log");
            log.push(json!({ "at": iso(), "equity": eq, "benchmark": opt_f(bench) }));
            while log.len() > 5000 {
                log.remove(0);
            }
        });
    }

    /// Trades closed today (local time) plus open positions count towards the daily limits.
    pub fn today_trades(&self) -> Vec<Value> {
        let start = chrono::Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(chrono::Local)
            .single()
            .map(|t| t.with_timezone(&chrono::Utc));
        self.store.read(|s| {
            let mut out: Vec<Value> = s
                .arr("trades")
                .into_iter()
                .filter(|x| match (parse_time(&x.s("closed_at")), start) {
                    (Some(t), Some(st)) => t >= st,
                    _ => false,
                })
                .collect();
            for p in s.arr("positions") {
                let mut q = p.clone();
                q["pnl_eur"] = fnum(p.f("unrealized_eur"));
                out.push(q);
            }
            out
        })
    }

    pub fn benchmark_equity(&self) -> Option<f64> {
        let b = self.store.read(|s| s.get("benchmark").cloned().filter(|v| !v.is_null()))?;
        let q = self.market.quote("SPY")?;
        Some(round(self.store.config().f("start_capital_eur") * q.price / b.f("price"), 2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::Quote;
    use crate::store::temp_store;
    use std::collections::HashMap;
    use std::sync::Mutex;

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

    fn setup(tag: &str, cfg: Value) -> (Arc<Store>, Arc<FakeMarket>, Trader) {
        crate::testkit::install();
        let store = temp_store(tag);
        store.update_config(cfg.as_object().unwrap());
        let market = Arc::new(FakeMarket(Mutex::new(HashMap::new())));
        let learner = Arc::new(Learner::new(store.clone()));
        let trader = Trader::new(store.clone(), market.clone(), learner);
        (store, market, trader)
    }

    fn set_price(m: &FakeMarket, t: &str, p: f64) {
        m.0.lock().unwrap().insert(t.into(), p);
    }

    /// An open position as try_open would store it (entry 100, TP ±2 %, SL ∓1 %, 0.05 % per side).
    fn position(dir: &str, due_in_min: i64) -> Value {
        let d = if dir == "long" { 1.0 } else { -1.0 };
        json!({ "id": format!("p-{dir}"), "ticker": "AAPL", "direction": dir, "entry_price": 100.0, "size_eur": 1000.0,
                "take_profit": 100.0 * (1.0 + d * 0.02), "stop_loss": 100.0 * (1.0 - d * 0.01), "fee_pct": 0.05,
                "opened_at": iso(), "exit_due": iso_at(now() + chrono::Duration::minutes(due_in_min)), "rule": "x|AAPL|long" })
    }

    fn story() -> (Value, Value) {
        let st = json!({ "key": "s1", "event_type": "sanctions", "headline": "h", "status": "verified", "first_seen": iso() });
        let sg = json!({ "ticker": "AAPL", "direction": "short", "confidence": 0.9 });
        (st, sg)
    }

    fn positions(store: &Store) -> Vec<Value> {
        store.read(|s| s.arr("positions"))
    }

    fn trades(store: &Store) -> Vec<Value> {
        store.read(|s| s.arr("trades"))
    }

    #[test]
    fn cost_pct_uses_liquidity_tiers_then_settings() {
        let cfg = json!({ "fee_pct_per_side": 0.2 });
        assert_eq!(cost_pct("SPY", &cfg), 0.03);
        assert_eq!(cost_pct("AAPL", &cfg), 0.05);
        assert_eq!(cost_pct("BINANCE:BTCUSDT", &cfg), 0.10);
        assert_eq!(cost_pct("ZZZZ", &cfg), 0.2);
    }

    #[test]
    fn rule_key_joins_event_ticker_direction() {
        assert_eq!(rule_key("sanctions", "XOM", "long"), "sanctions|XOM|long");
    }

    #[test]
    fn learner_scales_rules_by_results() {
        let store = temp_store("learn");
        let l = Learner::new(store.clone());
        let rec = |rule: &str, ret: f64| l.record(&json!({ "rule": rule, "net_return_pct": ret, "pnl_eur": ret * 10.0, "closed_at": iso() }));
        for _ in 0..15 {
            rec("lose|A|long", -0.2);
        }
        for _ in 0..5 {
            rec("trial|A|long", -0.2);
            rec("win|A|long", 0.5);
        }
        rec("win|A|long", -0.1); // 5 wins of 6, avg 0.4
        let w = |r: &str| l.table().into_iter().find(|x| x.s("rule") == r).unwrap();
        assert_eq!(w("lose|A|long").f("weight"), 0.0, "15 losing trades switch the rule off");
        assert_eq!(w("trial|A|long").f("weight"), 0.5, "fewer losing trades halve the size");
        assert_eq!(w("win|A|long").f("weight"), 1.4, "profitable rule grows by its average return");
        assert_eq!(w("win|A|long").i("trades"), 6);
        assert_eq!(w("win|A|long").f("pnl_eur"), 24.0);
        assert_eq!(l.status("lose|A|long"), weight_for_stats(&json!({ "n": 15, "wins": 0, "sum_ret": -3.0 })).1);
        assert_eq!(weight_for_stats(&json!({ "n": 5, "wins": 5, "sum_ret": 50.0 })).0, 2.0, "size boost capped at 2x");
    }

    #[test]
    fn long_take_profit_closes_with_fees_on_both_sides() {
        let (store, market, trader) = setup("tp", json!({}));
        store.with(|s| arr_mut(s, "positions").push(position("long", 60)));
        set_price(&market, "AAPL", 102.0);
        trader.manage_positions();
        assert!(positions(&store).is_empty());
        let t = &trades(&store)[0];
        assert_eq!(t.s("exit_reason"), "тейк-профит");
        assert_eq!(t.f("gross_return_pct"), 2.0);
        assert_eq!(t.f("net_return_pct"), 1.9, "0.05 % fee charged on entry and exit");
        assert_eq!(t.f("pnl_eur"), 19.0);
    }

    #[test]
    fn short_stop_loss_closes_on_price_rise_with_loss() {
        let (store, market, trader) = setup("sl", json!({}));
        store.with(|s| arr_mut(s, "positions").push(position("short", 60)));
        set_price(&market, "AAPL", 101.0);
        trader.manage_positions();
        assert!(positions(&store).is_empty(), "stop hit must close the short");
        let t = &trades(&store)[0];
        assert_eq!(t.s("exit_reason"), "стоп-лосс");
        assert_eq!(t.f("gross_return_pct"), -1.0);
        assert_eq!(t.f("pnl_eur"), -11.0);
    }

    #[test]
    fn short_gains_when_price_falls_and_stays_open_inside_band() {
        let (store, market, trader) = setup("short", json!({}));
        store.with(|s| arr_mut(s, "positions").push(position("short", 60)));
        set_price(&market, "AAPL", 99.0);
        trader.manage_positions();
        let p = &positions(&store)[0];
        assert_eq!(p.f("unrealized_pct"), 0.9, "short +1 % gross minus 2 x 0.05 % fees");
        assert_eq!(p.f("unrealized_eur"), 9.0);
        assert!(trades(&store).is_empty());
        assert_eq!(trader.equity(), 10_009.0, "equity includes unrealized result");
    }

    #[test]
    fn time_exit_closes_when_hold_is_over() {
        let (store, market, trader) = setup("time", json!({}));
        store.with(|s| arr_mut(s, "positions").push(position("long", -1)));
        set_price(&market, "AAPL", 100.0);
        trader.manage_positions();
        let t = &trades(&store)[0];
        assert_eq!(t.s("exit_reason"), "время вышло");
        assert_eq!(t.f("pnl_eur"), -1.0, "flat trade still pays costs");
    }

    #[test]
    fn try_open_sizes_new_rule_small_and_mirrors_short_targets() {
        let (store, market, trader) = setup("open", json!({ "take_profit_pct": 2.0, "stop_loss_pct": 1.0 }));
        set_price(&market, "AAPL", 200.0);
        let (st, sg) = story();
        trader.try_open(&st, &sg, &store.config());
        let p = &positions(&store)[0];
        assert_eq!(p.f("size_eur"), 250.0, "untested rule trades at 25 % of 1000");
        assert_eq!(p.f("take_profit"), 196.0, "short take-profit is below entry");
        assert_eq!(p.f("stop_loss"), 202.0, "short stop is above entry");
        assert_eq!(p.f("fee_pct"), 0.05);
        assert_eq!(p.s("rule"), "sanctions|AAPL|short");
    }

    #[test]
    fn daily_loss_limit_blocks_new_trades() {
        let (store, market, trader) = setup("dll", json!({ "daily_loss_limit_eur": 100 }));
        set_price(&market, "AAPL", 200.0);
        store.with(|s| arr_mut(s, "trades").push(json!({ "ticker": "MSFT", "pnl_eur": -100.0, "closed_at": iso() })));
        let (st, sg) = story();
        trader.try_open(&st, &sg, &store.config());
        assert!(positions(&store).is_empty());
    }

    #[test]
    fn open_losses_count_towards_daily_loss_limit() {
        let (store, market, trader) = setup("dll2", json!({ "daily_loss_limit_eur": 100 }));
        set_price(&market, "AAPL", 200.0);
        store.with(|s| arr_mut(s, "positions").push(json!({ "ticker": "MSFT", "size_eur": 1000.0, "unrealized_eur": -120.0 })));
        let (st, sg) = story();
        trader.try_open(&st, &sg, &store.config());
        assert_eq!(positions(&store).len(), 1, "no new position after open loss hits the limit");
    }

    #[test]
    fn max_trades_and_max_open_positions_are_enforced() {
        let (store, market, trader) = setup("caps", json!({ "learning_mode": false, "max_trades_per_day": 2, "max_open_positions": 5 }));
        set_price(&market, "AAPL", 200.0);
        store.with(|s| {
            for _ in 0..2 {
                arr_mut(s, "trades").push(json!({ "ticker": "MSFT", "pnl_eur": 5.0, "closed_at": iso() }));
            }
        });
        let (st, sg) = story();
        trader.try_open(&st, &sg, &store.config());
        assert!(positions(&store).is_empty(), "daily trade cap reached");

        store.with(|s| s["trades"] = json!([]));
        store.update_config(json!({ "max_open_positions": 1 }).as_object().unwrap());
        store.with(|s| arr_mut(s, "positions").push(json!({ "ticker": "MSFT", "size_eur": 100.0 })));
        trader.try_open(&st, &sg, &store.config());
        assert_eq!(positions(&store).len(), 1, "open-position cap reached");
    }

    #[test]
    fn learning_mode_raises_caps_but_never_lowers_them() {
        let cfg = |lm: bool, n: i64| json!({ "learning_mode": lm, "max_trades_per_day": n, "max_open_positions": n });
        assert_eq!((Trader::max_trades(&cfg(true, 5)), Trader::max_open(&cfg(true, 5))), (40, 15));
        assert_eq!((Trader::max_trades(&cfg(true, 99)), Trader::max_open(&cfg(true, 99))), (99, 99));
        assert_eq!((Trader::max_trades(&cfg(false, 5)), Trader::max_open(&cfg(false, 5))), (5, 5));
    }
}
