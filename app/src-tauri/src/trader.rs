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
