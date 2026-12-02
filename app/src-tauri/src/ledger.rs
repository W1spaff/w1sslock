//! Accounting for the two VIRTUAL accounts, built from recorded trades:
//!   auto — the automatic news trader (EUR): result before costs + fees and spread
//!   demo — the manual demo terminal /trade (USD): realised profit/loss
use crate::store::Store;
use crate::tr;
use crate::util::*;
use chrono::{Datelike, Local};
use serde_json::{json, Value};
use std::sync::Arc;

pub struct Ledger {
    store: Arc<Store>,
}

struct Deal {
    instrument: String,
    closed_at: String,
    gross: f64,
    fees: f64,
    net: f64,
}

pub fn currency(account: &str) -> &'static str {
    if account == "demo" {
        "USD"
    } else {
        "EUR"
    }
}

fn sum(it: impl Iterator<Item = f64>) -> f64 {
    it.sum()
}

impl Ledger {
    pub fn new(store: Arc<Store>) -> Self {
        Ledger { store }
    }

    /// oldest first, with running balance
    pub fn journal(&self, account: &str) -> Vec<Value> {
        let mut entries = if account == "demo" { self.demo_entries() } else { self.auto_entries() };
        entries.sort_by(|a, b| (a.s("at"), a.i("order")).cmp(&(b.s("at"), b.i("order"))));
        let mut balance = 0.0;
        entries
            .into_iter()
            .map(|mut e| {
                balance += e.f("amount");
                e["balance"] = fnum(round(balance, 2));
                e.as_object_mut().unwrap().remove("order");
                e
            })
            .collect()
    }

    /// profit-and-loss statement per period (day | week | month | year), newest first
    pub fn statement(&self, account: &str, period: &str) -> Vec<Value> {
        let key = |iso: &str| -> String {
            let Some(t) = parse_time(iso) else { return String::new() };
            let t = t.with_timezone(&Local);
            match period {
                "day" => t.format("%Y-%m-%d").to_string(),
                "week" => (t.date_naive() - chrono::Duration::days(t.weekday().num_days_from_monday() as i64)).format("%Y-%m-%d").to_string(),
                "year" => t.format("%Y").to_string(),
                _ => t.format("%Y-%m").to_string(),
            }
        };
        let mut groups: std::collections::BTreeMap<String, Vec<Deal>> = Default::default();
        for d in self.closed(account) {
            groups.entry(key(&d.closed_at)).or_default().push(d);
        }
        groups
            .into_iter()
            .rev()
            .map(|(k, ds)| {
                let wins = ds.iter().filter(|d| d.net > 0.0).count();
                json!({ "period": k, "trades": ds.len(), "wins": wins,
                        "gross_profit": round(sum(ds.iter().map(|d| d.gross).filter(|g| *g > 0.0)), 2),
                        "gross_loss": round(sum(ds.iter().map(|d| d.gross).filter(|g| *g < 0.0)), 2),
                        "fees": -round(sum(ds.iter().map(|d| d.fees)), 2), "net": round(sum(ds.iter().map(|d| d.net)), 2),
                        "win_rate": round(wins as f64 * 100.0 / ds.len() as f64, 1) })
            })
            .collect()
    }

    pub fn balance_sheet(&self, account: &str) -> Value {
        let deals = self.closed(account);
        let (start, in_positions, unrealized, open_n);
        if account == "demo" {
            let mt = self.store.read(|s| s.get("mt").cloned().unwrap_or(json!({})));
            start = mt["account"].f("deposit");
            let pos = mt.arr("positions");
            in_positions = sum(pos.iter().map(|p| p.f("margin")));
            unrealized = None; // the terminal values open positions live
            open_n = pos.len();
        } else {
            start = self.store.config().f("start_capital_eur");
            let pos = self.store.read(|s| s.arr("positions"));
            in_positions = sum(pos.iter().map(|p| p.f("size_eur")));
            unrealized = Some(round(sum(pos.iter().map(|p| p.f("unrealized_eur"))), 2));
            open_n = pos.len();
        }
        let realized = round(sum(deals.iter().map(|d| d.net)), 2);
        let cash = round(start + realized, 2);
        json!({
            "currency": currency(account), "start_capital": round(start, 2), "realized": realized,
            "gross_profit": round(sum(deals.iter().map(|d| d.gross).filter(|g| *g > 0.0)), 2),
            "gross_loss": round(sum(deals.iter().map(|d| d.gross).filter(|g| *g < 0.0)), 2),
            "fees": -round(sum(deals.iter().map(|d| d.fees)), 2), "cash": cash, "in_positions": round(in_positions, 2),
            "free_cash": round(cash - in_positions, 2), "unrealized": opt_f(unrealized), "equity": opt_f(unrealized.map(|u| round(cash + u, 2))),
            "open_positions": open_n, "trades": deals.len(),
            "return_pct": if start > 0.0 { fnum(round(realized / start * 100.0, 3)) } else { Value::Null }
        })
    }

    pub fn by_instrument(&self, account: &str) -> Vec<Value> {
        let mut groups: Vec<(String, Vec<Deal>)> = vec![];
        for d in self.closed(account) {
            match groups.iter_mut().find(|(k, _)| *k == d.instrument) {
                Some((_, v)) => v.push(d),
                None => groups.push((d.instrument.clone(), vec![d])),
            }
        }
        let mut out: Vec<Value> = groups
            .into_iter()
            .map(|(k, ds)| {
                json!({ "instrument": k, "trades": ds.len(), "net": round(sum(ds.iter().map(|d| d.net)), 2), "fees": -round(sum(ds.iter().map(|d| d.fees)), 2),
                        "win_rate": round(ds.iter().filter(|d| d.net > 0.0).count() as f64 * 100.0 / ds.len() as f64, 1) })
            })
            .collect();
        out.sort_by(|a, b| a.f("net").partial_cmp(&b.f("net")).unwrap());
        out
    }

    pub fn csv(&self, account: &str) -> String {
        let cur = currency(account);
        let mut w = csv::Writer::from_writer(vec![]);
        let _ = w.write_record(["date", "type", "instrument", "description", &format!("amount_{cur}"), &format!("balance_{cur}"), "ref"]);
        for e in self.journal(account) {
            let n = |k: &str| match e.get(k) {
                Some(Value::Number(x)) => x.to_string(),
                _ => e.s(k),
            };
            let _ = w.write_record([e.s("at"), e.s("type"), e.s("instrument"), e.s("description"), n("amount"), n("balance"), e.s("ref")]);
        }
        format!("\u{feff}{}", String::from_utf8(w.into_inner().unwrap_or_default()).unwrap_or_default())
    }

    fn closed(&self, account: &str) -> Vec<Deal> {
        if account == "demo" {
            self.store
                .read(|s| s.pointer("/mt/deals").and_then(|v| v.as_array()).cloned().unwrap_or_default())
                .iter()
                .map(|d| Deal { instrument: d.s("symbol"), closed_at: d.s("close_time"), gross: d.f("profit"), fees: 0.0, net: d.f("profit") })
                .collect()
        } else {
            self.store
                .read(|s| s.arr("trades"))
                .iter()
                .map(|t| {
                    let gross = round(t.f("size_eur") * t.f("gross_return_pct") / 100.0, 2);
                    let net = t.f("pnl_eur");
                    Deal { instrument: t.s("ticker"), closed_at: t.s("closed_at"), gross, fees: round(gross - net, 2), net }
                })
                .collect()
        }
    }

    fn auto_entries(&self) -> Vec<Value> {
        let cfg = self.store.config();
        let (started, trades) = self.store.read(|s| (s.s("account_started"), s.arr("trades")));
        let mut list = vec![json!({ "at": started, "type": "deposit", "instrument": "", "amount": cfg.f("start_capital_eur"),
                                    "description": tr!("Стартовый виртуальный капитал"), "ref": "", "order": 0 })];
        for t in trades {
            let gross = round(t.f("size_eur") * t.f("gross_return_pct") / 100.0, 2);
            let fee = round(gross - t.f("pnl_eur"), 2);
            let p = |k: &str| match t.get(k) {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(x) => x.to_string(),
            };
            let what = format!(
                "{} {:.0} € · {} → {} · {}",
                if t.s("direction") == "long" { tr!("рост") } else { tr!("падение") },
                t.f("size_eur"),
                p("entry_price"),
                p("exit_price"),
                crate::i18n::t0(&t.s("exit_reason"))
            );
            let fee_pct = if t.has("fee_pct") { p("fee_pct") } else { cfg["fee_pct_per_side"].to_string() };
            list.push(json!({ "at": t.s("closed_at"), "type": "trade_result", "instrument": t.s("ticker"), "amount": gross,
                              "description": tr!("Результат сделки до комиссий: {w}", w = what), "ref": p("id"), "order": 1 }));
            list.push(json!({ "at": t.s("closed_at"), "type": "fees", "instrument": t.s("ticker"), "amount": -fee,
                              "description": tr!("Комиссия и спред ({p}% за сторону)", p = fee_pct), "ref": p("id"), "order": 2 }));
        }
        list
    }

    fn demo_entries(&self) -> Vec<Value> {
        let mt = self.store.read(|s| s.get("mt").cloned().unwrap_or(json!({})));
        let acc = &mt["account"];
        let mut list = vec![json!({ "at": acc.s("created_at"), "type": "deposit", "instrument": "", "amount": acc.f("deposit"),
                                    "description": tr!("Демо-счёт открыт"), "ref": "", "order": 0 })];
        for d in mt.arr("deals") {
            let why = match d.s("reason").as_str() {
                "manual" => "закрыта вручную".to_string(),
                "sl" => "стоп-лосс".into(),
                "tp" => "тейк-профит".into(),
                "so" => "стоп-аут".into(),
                r => r.to_string(),
            };
            let p = |k: &str| match d.get(k) {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(x) => x.to_string(),
            };
            list.push(json!({ "at": d.s("close_time"), "type": "trade_result", "instrument": d.s("symbol"), "amount": d.f("profit"),
                              "description": format!("{} {} · {} → {} · {}", d.s("side"), p("volume"), p("open_price"), p("close_price"), crate::i18n::t0(&why)),
                              "ref": format!("#{}", p("id")), "order": 1 }));
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::temp_store;

    fn trade(id: &str, ticker: &str, dir: &str, size: f64, gross_pct: f64, fee_pct: f64, at: &str) -> Value {
        let net = gross_pct - 2.0 * fee_pct;
        json!({ "id": id, "ticker": ticker, "direction": dir, "size_eur": size, "gross_return_pct": gross_pct,
                "net_return_pct": net, "pnl_eur": round(size * net / 100.0, 2), "fee_pct": fee_pct, "closed_at": at,
                "entry_price": 100.0, "exit_price": 101.0, "exit_reason": "тейк-профит" })
    }

    fn ledger_with(trades: Vec<Value>, positions: Vec<Value>) -> Ledger {
        let store = temp_store("ledger");
        store.with(|s| {
            s["account_started"] = json!("2026-01-01T00:00:00Z");
            s["trades"] = json!(trades);
            s["positions"] = json!(positions);
        });
        Ledger::new(store)
    }

    fn sample() -> Vec<Value> {
        vec![
            trade("a", "AAPL", "long", 1000.0, 2.0, 0.05, "2026-03-10T10:00:00Z"), // +20 gross, +19 net
            trade("b", "XOM", "short", 500.0, -1.0, 0.05, "2026-03-11T10:00:00Z"), // -5 gross, -5.5 net
            trade("c", "AAPL", "short", 800.0, 0.5, 0.10, "2026-04-02T10:00:00Z"), // +4 gross, +2.4 net
        ]
    }

    #[test]
    fn journal_running_balance_ends_at_start_plus_realised() {
        let l = ledger_with(sample(), vec![]);
        let j = l.journal("auto");
        assert_eq!(j.len(), 7, "deposit + result and fee line per trade");
        assert_eq!(j[0].s("type"), "deposit");
        let total: f64 = j.iter().map(|e| e.f("amount")).sum();
        assert_eq!(round(total, 2), 10_015.9);
        assert_eq!(j.last().unwrap().f("balance"), 10_015.9);
        assert_eq!(l.balance_sheet("auto").f("cash"), 10_015.9);
    }

    #[test]
    fn fee_lines_carry_both_sides_of_costs() {
        let l = ledger_with(sample(), vec![]);
        let fees: Vec<f64> = l.journal("auto").iter().filter(|e| e.s("type") == "fees").map(|e| e.f("amount")).collect();
        assert_eq!(fees, vec![-1.0, -0.5, -1.6]);
    }

    #[test]
    fn balance_sheet_reconciles_gross_fees_and_realised() {
        let pos = json!({ "ticker": "SPY", "size_eur": 2000.0, "unrealized_eur": -12.5 });
        let b = ledger_with(sample(), vec![pos]).balance_sheet("auto");
        assert_eq!((b.f("gross_profit"), b.f("gross_loss"), b.f("fees")), (24.0, -5.0, -3.1));
        assert_eq!(round(b.f("gross_profit") + b.f("gross_loss") + b.f("fees"), 2), b.f("realized"));
        assert_eq!(b.f("realized"), 15.9);
        assert_eq!(b.f("free_cash"), 8_015.9, "money in open positions is not free");
        assert_eq!(b.f("equity"), 10_003.4, "equity = cash + unrealized");
        assert_eq!(b.f("return_pct"), 0.159);
        assert_eq!(b.i("trades"), 3);
    }

    #[test]
    fn monthly_statement_and_instruments_sum_to_realised() {
        let l = ledger_with(sample(), vec![]);
        let st = l.statement("auto", "month");
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].s("period"), "2026-04", "newest first");
        assert_eq!((st[1].f("net"), st[1].i("trades"), st[1].f("win_rate")), (13.5, 2, 50.0));
        for p in &st {
            assert_eq!(round(p.f("gross_profit") + p.f("gross_loss") + p.f("fees"), 2), p.f("net"));
        }
        let by = l.by_instrument("auto");
        assert_eq!(by[0].s("instrument"), "XOM", "worst instrument first");
        assert_eq!(by[1].f("net"), 21.4);
        let realised = l.balance_sheet("auto").f("realized");
        assert_eq!(round(st.iter().map(|p| p.f("net")).sum::<f64>(), 2), realised);
        assert_eq!(round(by.iter().map(|p| p.f("net")).sum::<f64>(), 2), realised);
    }

    #[test]
    fn empty_account_shows_only_the_deposit() {
        let l = ledger_with(vec![], vec![]);
        let b = l.balance_sheet("auto");
        assert_eq!((b.f("cash"), b.f("realized"), b.i("trades")), (10_000.0, 0.0, 0));
        assert_eq!(l.journal("auto").len(), 1);
        assert!(l.statement("auto", "day").is_empty());
    }

    #[test]
    fn demo_account_journal_matches_deal_profits() {
        let store = temp_store("ledger-demo");
        store.with(|s| {
            s["mt"] = json!({ "account": { "deposit": 5000.0, "created_at": "2026-01-01T00:00:00Z" },
                              "positions": [{ "margin": 300.0 }],
                              "deals": [{ "id": 1, "symbol": "EURUSD", "profit": 42.5, "close_time": "2026-02-01T00:00:00Z", "reason": "tp" },
                                        { "id": 2, "symbol": "XAUUSD", "profit": -17.25, "close_time": "2026-02-02T00:00:00Z", "reason": "sl" }] });
        });
        let l = Ledger::new(store);
        assert_eq!(l.journal("demo").last().unwrap().f("balance"), 5_025.25);
        let b = l.balance_sheet("demo");
        assert_eq!((b.s("currency"), b.f("cash"), b.f("free_cash"), b.f("fees")), ("USD".to_string(), 5_025.25, 4_725.25, 0.0));
        assert!(b["equity"].is_null(), "terminal values open demo positions itself");
    }
}
