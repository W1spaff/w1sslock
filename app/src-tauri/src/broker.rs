//! Demo (paper) broker for /trade — VIRTUAL MONEY ONLY.
//! Lots, contract sizes, leverage → margin; balance/equity/free margin/margin level; market and pending orders;
//! SL/TP; margin call at 100 %, stop-out at 50 %. Every trade = preview → one-time ticket (90 s) → execute(ticket).
use crate::feed::{spec, Feed};
use crate::store::Store;
use crate::tr;
use crate::util::*;
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

pub const START_BALANCE: f64 = 10_000.0;
pub const CURRENCY: &str = "USD";
pub const MARGIN_CALL: f64 = 100.0;
pub const STOP_OUT: f64 = 50.0;
pub const TICKET_TTL: i64 = 90;
const MAX_SLIPPAGE: f64 = 0.003;
const MIN_LOT: f64 = 0.01;
const LOT_STEP: f64 = 0.01;
const MAX_LOT: f64 = 50.0;
const MAX_MESSAGES: usize = 300;
const MAX_DEALS: usize = 5000;

pub struct Broker {
    store: Arc<Store>,
    feed: Arc<Feed>,
    exec_lock: Mutex<()>,
}

fn mt(s: &mut Value) -> &mut Value {
    if !s.get("mt").map(|v| v.is_object()).unwrap_or(false) {
        s["mt"] = json!({});
    }
    s.get_mut("mt").unwrap()
}

/// Ruby's num(): nil when empty, numbers with "," accepted, only positive values
pub fn pnum(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    let s = match v {
        Value::Null => return None,
        Value::String(s) => s.trim().replace(',', "."),
        x => x.to_string(),
    };
    if s.is_empty() {
        return None;
    }
    let f: f64 = s.parse().unwrap_or(0.0);
    if f > 0.0 {
        Some(f)
    } else {
        None
    }
}

fn fmtp(v: Option<f64>, sp: &Value) -> String {
    match v {
        None => "—".into(),
        Some(x) => fmt(x, sp.i("digits") as usize),
    }
}

pub fn money(v: f64, sign: bool) -> String {
    format!("{}{:.2} {CURRENCY}", if sign && v > 0.0 { "+" } else { "" }, v)
}

fn spread(q: &Value) -> f64 {
    q.f("ask") - q.f("bid")
}

fn order_name(side: &str, typ: &str) -> String {
    let cap = |s: &str| {
        let mut c = s.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    };
    format!("{} {}", cap(side), cap(typ))
}

impl Broker {
    pub fn new(store: Arc<Store>, feed: Arc<Feed>) -> Self {
        let b = Broker { store, feed, exec_lock: Mutex::new(()) };
        b.ensure_account();
        b
    }

    pub fn ensure_account(&self) {
        self.store.with(|s| {
            let m = mt(s);
            let o = m.as_object_mut().unwrap();
            o.entry("account")
                .or_insert_with(|| json!({ "currency": CURRENCY, "balance": START_BALANCE, "deposit": START_BALANCE, "created_at": iso() }));
            for k in ["positions", "orders", "deals", "messages"] {
                o.entry(k).or_insert(json!([]));
            }
            o.entry("tickets").or_insert(json!({}));
            o.entry("next_id").or_insert(json!(1_000_001));
        });
    }

    pub fn symbols_in_use(&self) -> Vec<String> {
        self.store.read(|s| {
            let mut out: Vec<String> = vec![];
            for k in ["positions", "orders"] {
                for p in s.pointer(&format!("/mt/{k}")).and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    if !out.contains(&p.s("symbol")) {
                        out.push(p.s("symbol"));
                    }
                }
            }
            out
        })
    }

    fn quotes_in_use(&self) -> Map<String, Value> {
        self.feed.quotes(&self.symbols_in_use(), None)
    }

    pub fn snapshot(&self, quotes: Option<&Map<String, Value>>) -> Value {
        let owned;
        let q = match quotes {
            Some(q) => q,
            None => {
                owned = self.quotes_in_use();
                &owned
            }
        };
        let m = self.store.read(|s| s.get("mt").cloned().unwrap_or(json!({})));
        let positions: Vec<Value> = m.arr("positions").iter().map(|p| valued(p, q.get(&p.s("symbol")))).collect();
        let mut out = account_figures(&m["account"], &positions);
        out["positions"] = Value::Array(positions);
        out["orders"] = json!(m.arr("orders"));
        out["unread"] = json!(m.arr("messages").iter().filter(|x| !x.b("read")).count());
        out
    }

    // ---------------------------------------------------------------- step 1: preview (no change to the account)
    pub fn preview(&self, params: &Value) -> Value {
        let mut t = if params.s("op") == "close" { self.preview_close(params) } else { self.preview_open(params) };
        if !t.arr("errors").is_empty() {
            return t;
        }
        let id = hex::encode(rand::random::<[u8; 12]>());
        let (p, pr) = (t["params"].clone(), t["price"].clone());
        let id2 = id.clone();
        self.store.with(|s| {
            let tk = obj_mut(mt(s), "tickets");
            let now_s = chrono::Utc::now().timestamp();
            tk.retain(|_, v| v.i("expires") >= now_s);
            tk.insert(id2, json!({ "params": p, "price": pr, "expires": now_s + TICKET_TTL }));
        });
        t["ticket"] = json!(id);
        t["expires_in"] = json!(TICKET_TTL);
        t
    }

    // ---------------------------------------------------------------- step 2: execute a confirmed ticket
    pub fn execute(&self, ticket_id: &str) -> Result<Value, String> {
        let _g = self.exec_lock.lock().unwrap();
        let tid = ticket_id.to_string();
        let ticket = self.store.with(|s| obj_mut(mt(s), "tickets").remove(&tid)); // one use only
        let Some(ticket) = ticket else {
            return Err(tr!("Подтверждение не найдено или уже использовано — ордер не отправлен повторно"));
        };
        if chrono::Utc::now().timestamp() > ticket.i("expires") {
            return Err(tr!("Подтверждение устарело — проверьте цену и подтвердите заново"));
        }
        let pr = &ticket["params"];
        if pr.s("op") == "close" {
            self.do_close(pr, ticket.f("price"))
        } else {
            self.do_open(pr, ticket.f("price"))
        }
    }

    // ---------------------------------------------------------------- modify / cancel (no trade happens)
    pub fn modify(&self, params: &Value) -> Result<bool, String> {
        let id = num(params.get("id").unwrap_or(&Value::Null)) as i64;
        let sl = pnum(params.get("sl"));
        let tp = pnum(params.get("tp"));
        let price = pnum(params.get("price"));
        let found = self.store.read(|s| {
            ["positions", "orders"]
                .iter()
                .find_map(|k| s.pointer(&format!("/mt/{k}")).and_then(|v| v.as_array()).and_then(|a| a.iter().find(|p| p.i("id") == id).cloned()))
        });
        let Some(found) = found else { return Err(tr!("Позиция или ордер не найдены")) };
        let q = self.feed.quote(&found.s("symbol"));
        let sp = spec(&found.s("symbol")).unwrap_or(json!({}));
        let is_order = found.s("kind") == "order";
        let reference = if is_order {
            let Some(p) = price else { return Err(tr!("Укажите цену ордера")) };
            if let Some(e) = check_pending(&found.s("side"), &found.s("type"), p, &q) {
                return Err(e);
            }
            p
        } else if found.s("side") == "buy" {
            q.f("bid")
        } else {
            q.f("ask")
        };
        if let Some(e) = check_stops(&found.s("side"), reference, sl, tp, &sp) {
            return Err(e);
        }
        let digits = sp.i("digits") as i32;
        self.store.with(|s| {
            let m = mt(s);
            for k in ["positions", "orders"] {
                if let Some(x) = arr_mut(m, k).iter_mut().find(|p| p.i("id") == id) {
                    x["sl"] = opt_f(sl);
                    x["tp"] = opt_f(tp);
                    if is_order {
                        x["price"] = opt_f(price.map(|p| round(p, digits)));
                    }
                }
            }
        });
        self.message(
            "modify",
            &tr!("#{id} {sym}: изменено — SL {sl}, TP {tp}", id = id, sym = found.s("symbol"), sl = fmtp(sl, &sp), tp = fmtp(tp, &sp)),
        );
        Ok(true)
    }

    pub fn cancel(&self, params: &Value) -> Result<bool, String> {
        let id = num(params.get("id").unwrap_or(&Value::Null)) as i64;
        let o = self.store.with(|s| {
            let orders = arr_mut(mt(s), "orders");
            let pos = orders.iter().position(|p| p.i("id") == id)?;
            Some(orders.remove(pos))
        });
        let Some(o) = o else { return Err(tr!("Ордер не найден")) };
        self.message("order", &tr!("#{id} {sym}: отложенный ордер удалён", id = id, sym = o.s("symbol")));
        Ok(true)
    }

    pub fn reset(&self) {
        self.store.with(|s| {
            let twelve = s.pointer("/mt/twelve").cloned();
            s["mt"] = json!({ "twelve": twelve });
        });
        self.ensure_account();
        self.message("account", &tr!("Демо-счёт сброшен: баланс {b} {c}", b = fmt(START_BALANCE, 2), c = CURRENCY));
    }

    /// background, every few seconds: SL/TP hits, pending orders, margin call and stop-out
    pub fn tick(&self) {
        let syms = self.symbols_in_use();
        if syms.is_empty() {
            return;
        }
        let quotes = self.feed.quotes(&syms, None);
        let _g = self.exec_lock.lock().unwrap();
        self.check_stops_hit(&quotes);
        self.trigger_pending(&quotes);
        self.check_margin(&quotes);
    }

    // ---------------------------------------------------------------- history and messages
    pub fn history(&self, f: &Value) -> Value {
        let all = self.store.read(|s| s.pointer("/mt/deals").and_then(|v| v.as_array()).cloned().unwrap_or_default());
        let mut symbols: Vec<String> = all.iter().map(|d| d.s("symbol")).collect();
        symbols.sort();
        symbols.dedup();
        let mut deals: Vec<Value> = all
            .into_iter()
            .filter(|d| {
                (f.s("from").is_empty() || d.s("close_time") >= f.s("from"))
                    && (f.s("to").is_empty() || d.s("close_time").chars().take(10).collect::<String>() <= f.s("to"))
                    && (f.s("symbol").is_empty() || d.s("symbol") == f.s("symbol"))
                    && (!["buy", "sell"].contains(&f.s("side").as_str()) || d.s("side") == f.s("side"))
            })
            .collect();
        let wins: Vec<f64> = deals.iter().map(|d| d.f("profit")).filter(|p| *p > 0.0).collect();
        let losses: Vec<f64> = deals.iter().map(|d| d.f("profit")).filter(|p| *p < 0.0).collect();
        let n = deals.len();
        let summary = json!({
            "count": n, "profit": round(wins.iter().sum(), 2), "loss": round(losses.iter().sum(), 2),
            "net": round(deals.iter().map(|d| d.f("profit")).sum(), 2),
            "win_rate": if n == 0 { Value::Null } else { fnum(round(wins.len() as f64 * 100.0 / n as f64, 1)) },
            "avg_win": if wins.is_empty() { Value::Null } else { fnum(round(wins.iter().sum::<f64>() / wins.len() as f64, 2)) },
            "avg_loss": if losses.is_empty() { Value::Null } else { fnum(round(losses.iter().sum::<f64>() / losses.len() as f64, 2)) },
            "volume": round(deals.iter().map(|d| d.f("volume")).sum(), 2)
        });
        deals.reverse();
        json!({ "deals": deals, "summary": summary, "symbols": symbols })
    }

    pub fn messages(&self, mark_read: bool) -> Vec<Value> {
        self.store.with(|s| {
            let m = arr_mut(mt(s), "messages");
            let list: Vec<Value> = m.iter().rev().cloned().collect();
            if mark_read {
                for x in m.iter_mut() {
                    x["read"] = json!(true);
                }
            }
            list
        })
    }

    pub fn message(&self, kind: &str, text: &str) {
        let item = json!({ "at": iso(), "kind": kind, "text": text, "read": false });
        self.store.with(|s| {
            let m = arr_mut(mt(s), "messages");
            m.push(item);
            if m.len() > MAX_MESSAGES {
                let x = m.len() - MAX_MESSAGES;
                m.drain(0..x);
            }
        });
        log(format!("{}: {text}", tr!("Демо-терминал")));
    }

    // ---------------------------------------------------------------- previews
    fn preview_open(&self, pr: &Value) -> Value {
        let sym = pr.s("symbol");
        let Some(sp) = spec(&sym) else { return fail_preview(tr!("Неизвестный инструмент")) };
        let side = if pr.s("side") == "sell" { "sell" } else { "buy" };
        let typ = if ["limit", "stop"].contains(&pr.s("type").as_str()) { pr.s("type") } else { "market".into() };
        let vol = pnum(pr.get("volume")).unwrap_or(0.0);
        let sl = pnum(pr.get("sl"));
        let tp = pnum(pr.get("tp"));
        let mut errors: Vec<String> = vec![];
        let mut warnings: Vec<String> = vec![];
        let steps = vol / LOT_STEP;
        if !(vol >= MIN_LOT - 1e-9 && vol <= MAX_LOT && (steps.round() - steps).abs() < 1e-6) {
            errors.push(tr!("Объём от {min} до {max} лота, шаг {step}", min = MIN_LOT, max = MAX_LOT, step = LOT_STEP));
        }
        let q = self.feed.quote(&sym);
        if !q.has("bid") {
            let note = if q.s("note").is_empty() { tr!("нет данных") } else { q.s("note") };
            return fail_preview(note);
        }
        let entry;
        if typ == "market" {
            if !q.b("tradable") {
                errors.push(if q.s("note").is_empty() { tr!("Торговля сейчас недоступна") } else { q.s("note") });
            }
            entry = if side == "buy" { q.f("ask") } else { q.f("bid") };
        } else {
            match pnum(pr.get("price")) {
                None => {
                    errors.push(tr!("Укажите цену ордера"));
                    entry = if side == "buy" { q.f("ask") } else { q.f("bid") };
                }
                Some(p) => {
                    if let Some(e) = check_pending(side, &typ, p, &q) {
                        errors.push(e);
                    }
                    entry = p;
                }
            }
        }
        if let Some(e) = check_stops(side, entry, sl, tp, &sp) {
            errors.push(e);
        }
        let units = vol * sp.f("contract");
        let notional = units * entry;
        let margin = notional / sp.f("leverage");
        let acc = self.snapshot(None);
        let free_after = acc.f("free_margin") - margin;
        let level_after = if acc.f("margin") + margin > 0.0 { Some(acc.f("equity") / (acc.f("margin") + margin) * 100.0) } else { None };
        let loss_sl =
            sl.map(|s| (if side == "buy" { entry - s } else { s - entry }) * units + if typ == "market" { 0.0 } else { spread(&q) * units });
        let profit_tp = tp.map(|t| (if side == "buy" { t - entry } else { entry - t }) * units);
        if typ == "market" && free_after < 0.0 {
            errors.push(tr!(
                "Недостаточно свободной маржи: нужно {m}, свободно {f}",
                m = money(margin, false),
                f = money(acc.f("free_margin"), false)
            ));
        }
        if sl.is_none() {
            warnings.push(tr!("Без стоп-лосса убыток ничем не ограничен"));
        }
        if let Some(l) = loss_sl {
            if acc.f("equity") > 0.0 && l / acc.f("equity") > 0.02 {
                warnings.push(tr!(
                    "При стопе потеря составит {p}% средств — профессионалы рискуют 0,5–2 % на сделку",
                    p = round(l / acc.f("equity") * 100.0, 1)
                ));
            }
        }
        if let Some(la) = level_after {
            if la < 300.0 && typ == "market" {
                warnings.push(tr!(
                    "Уровень маржи после сделки {l}% — при {so}% позиции закрываются принудительно",
                    l = la.round() as i64,
                    so = STOP_OUT as i64
                ));
            }
        }
        if acc.f("equity") > 0.0 && notional > acc.f("equity") * 3.0 {
            warnings.push(tr!(
                "Объём позиции {n} — в {x} раз больше средств на счёте",
                n = money(notional, false),
                x = round(notional / acc.f("equity"), 1)
            ));
        }
        if !q.b("spread_real") {
            warnings.push(tr!("Спред расчётный: бесплатный источник не даёт цен покупки и продажи"));
        }
        if typ != "market" {
            warnings.push(tr!("Отложенный ордер: маржа проверится в момент срабатывания"));
        }
        json!({
            "errors": errors, "warnings": warnings, "price": entry,
            "params": { "op": "open", "symbol": sym, "side": side, "type": typ, "volume": round(vol, 2), "price": entry, "sl": opt_f(sl), "tp": opt_f(tp) },
            "summary": {
                "symbol": sym, "name": sp.s("name"), "side": side, "type": typ, "volume": round(vol, 2), "units": units, "price": entry,
                "bid": q.get("bid"), "ask": q.get("ask"), "spread_cost": round(spread(&q) * units, 2), "spread_real": q.get("spread_real"),
                "notional": round(notional, 2), "margin": round(margin, 2), "leverage": sp.get("leverage"),
                "free_margin_after": round(free_after, 2), "margin_level_after": opt_f(level_after.map(|l| round(l, 1))),
                "loss_at_sl": opt_f(loss_sl.map(|l| -round(l, 2))), "profit_at_tp": opt_f(profit_tp.map(|p| round(p, 2))), "sl": opt_f(sl), "tp": opt_f(tp),
                "source": q.get("source"), "digits": sp.get("digits")
            }
        })
    }

    fn preview_close(&self, pr: &Value) -> Value {
        let id = num(pr.get("position_id").unwrap_or(&Value::Null)) as i64;
        let p = self.store.read(|s| s.pointer("/mt/positions").and_then(|v| v.as_array()).and_then(|a| a.iter().find(|x| x.i("id") == id).cloned()));
        let Some(p) = p else { return fail_preview(tr!("Позиция не найдена")) };
        let q = self.feed.quote(&p.s("symbol"));
        if !q.has("bid") {
            return fail_preview(if q.s("note").is_empty() { tr!("нет данных") } else { q.s("note") });
        }
        let mut errors = vec![];
        if !q.b("tradable") {
            errors.push(if q.s("note").is_empty() { tr!("Торговля сейчас недоступна") } else { q.s("note") });
        }
        let mut v = valued(&p, Some(&q));
        v["op"] = json!("close");
        v["digits"] = spec(&p.s("symbol")).map(|x| x["digits"].clone()).unwrap_or(json!(2));
        v["source"] = q.get("source").cloned().unwrap_or(Value::Null);
        v["spread_real"] = q.get("spread_real").cloned().unwrap_or(Value::Null);
        json!({ "errors": errors, "warnings": [], "price": v.get("price"), "params": { "op": "close", "position_id": id }, "summary": v })
    }

    // ---------------------------------------------------------------- executions
    fn do_open(&self, pr: &Value, preview_price: f64) -> Result<Value, String> {
        let sym = pr.s("symbol");
        let sp = spec(&sym).ok_or_else(|| tr!("Неизвестный инструмент"))?;
        let q = self.feed.quote(&sym);
        let digits = sp.i("digits") as i32;
        if pr.s("type") != "market" {
            let id = self.next_id();
            let o = json!({ "id": id, "kind": "order", "symbol": sym, "side": pr.s("side"), "type": pr.s("type"), "volume": pr.f("volume"),
                            "price": round(pr.f("price"), digits), "sl": pr.get("sl"), "tp": pr.get("tp"), "time": iso() });
            let o2 = o.clone();
            self.store.with(|s| arr_mut(mt(s), "orders").push(o2));
            self.message(
                "order",
                &tr!(
                    "#{id} {sym}: {t} {v} @ {p} — отложенный ордер размещён",
                    id = id,
                    sym = sym,
                    t = order_name(&pr.s("side"), &pr.s("type")),
                    v = pr.f("volume"),
                    p = fmtp(Some(o.f("price")), &sp)
                ),
            );
            return Ok(json!({ "ok": true, "order": o }));
        }
        if !q.b("tradable") {
            return Err(if q.s("note").is_empty() { tr!("Торговля сейчас недоступна") } else { q.s("note") });
        }
        let price = if pr.s("side") == "buy" { q.f("ask") } else { q.f("bid") };
        if preview_price > 0.0 && ((price - preview_price) / preview_price).abs() > MAX_SLIPPAGE {
            return Err(tr!(
                "Цена изменилась ({a} → {b}) — проверьте и подтвердите заново",
                a = fmtp(Some(preview_price), &sp),
                b = fmtp(Some(price), &sp)
            ));
        }
        let (sl, tp) = (pnum(pr.get("sl")), pnum(pr.get("tp")));
        if let Some(e) = check_stops(&pr.s("side"), price, sl, tp, &sp) {
            return Err(e);
        }
        let margin = pr.f("volume") * sp.f("contract") * price / sp.f("leverage");
        let acc = self.snapshot(None);
        if acc.f("free_margin") < margin {
            return Err(tr!(
                "Недостаточно свободной маржи: нужно {m}, свободно {f}",
                m = money(margin, false),
                f = money(acc.f("free_margin"), false)
            ));
        }
        let pos = self.open_position(&sym, &pr.s("side"), pr.f("volume"), price, sl, tp, None);
        Ok(json!({ "ok": true, "position": pos }))
    }

    fn do_close(&self, pr: &Value, preview_price: f64) -> Result<Value, String> {
        let id = pr.i("position_id");
        let p = self.store.read(|s| s.pointer("/mt/positions").and_then(|v| v.as_array()).and_then(|a| a.iter().find(|x| x.i("id") == id).cloned()));
        let Some(p) = p else { return Err(tr!("Позиция уже закрыта")) };
        let q = self.feed.quote(&p.s("symbol"));
        if !q.b("tradable") || !q.has("bid") {
            return Err(if q.s("note").is_empty() { tr!("Торговля сейчас недоступна") } else { q.s("note") });
        }
        let price = if p.s("side") == "buy" { q.f("bid") } else { q.f("ask") };
        let sp = spec(&p.s("symbol")).unwrap_or(json!({}));
        if preview_price > 0.0 && ((price - preview_price) / preview_price).abs() > MAX_SLIPPAGE {
            return Err(tr!(
                "Цена изменилась ({a} → {b}) — проверьте и подтвердите заново",
                a = fmtp(Some(preview_price), &sp),
                b = fmtp(Some(price), &sp)
            ));
        }
        Ok(json!({ "ok": true, "deal": self.close_position(id, price, "manual") }))
    }

    fn open_position(&self, sym: &str, side: &str, vol: f64, price: f64, sl: Option<f64>, tp: Option<f64>, from_order: Option<i64>) -> Value {
        let sp = spec(sym).unwrap();
        let id = from_order.unwrap_or_else(|| self.next_id());
        let digits = sp.i("digits") as i32;
        let pos = json!({ "id": id, "kind": "position", "symbol": sym, "side": side, "volume": vol, "open_price": round(price, digits), "open_time": iso(),
                          "sl": opt_f(sl), "tp": opt_f(tp), "margin": round(vol * sp.f("contract") * price / sp.f("leverage"), 2) });
        let p2 = pos.clone();
        self.store.with(|s| arr_mut(mt(s), "positions").push(p2));
        self.message(
            "deal",
            &tr!(
                "#{id} {sym}: {side} {v} @ {p} — позиция открыта",
                id = id,
                sym = sym,
                side = side,
                v = vol,
                p = fmtp(Some(pos.f("open_price")), &sp)
            ),
        );
        pos
    }

    /// reason: manual | sl | tp | so
    fn close_position(&self, id: i64, price: f64, reason: &str) -> Value {
        let deal = self.store.with(|s| {
            let m = mt(s);
            let positions = arr_mut(m, "positions");
            let idx = positions.iter().position(|x| x.i("id") == id)?;
            let p = positions.remove(idx);
            let sp = spec(&p.s("symbol"))?;
            let profit = round(
                (if p.s("side") == "buy" { price - p.f("open_price") } else { p.f("open_price") - price }) * p.f("volume") * sp.f("contract"),
                2,
            );
            let bal = m["account"].f("balance");
            m["account"]["balance"] = fnum(round(bal + profit, 2));
            let mut d = p.clone();
            if let Some(o) = d.as_object_mut() {
                o.remove("kind");
                o.remove("margin");
            }
            d["close_price"] = fnum(round(price, sp.i("digits") as i32));
            d["close_time"] = json!(iso());
            d["profit"] = fnum(profit);
            d["reason"] = json!(reason);
            let deals = arr_mut(m, "deals");
            deals.push(d.clone());
            if deals.len() > MAX_DEALS {
                deals.remove(0);
            }
            Some(d)
        });
        let Some(deal) = deal else { return Value::Null };
        let sp = spec(&deal.s("symbol")).unwrap_or(json!({}));
        let why = match reason {
            "manual" => tr!("закрыта"),
            "sl" => tr!("сработал стоп-лосс"),
            "tp" => tr!("сработал тейк-профит"),
            _ => tr!("ПРИНУДИТЕЛЬНО закрыта (стоп-аут)"),
        };
        self.message(
            if reason == "manual" { "deal" } else { reason },
            &tr!(
                "#{id} {sym}: {why} @ {p}, результат {pnl}",
                id = id,
                sym = deal.s("symbol"),
                why = why,
                p = fmtp(Some(deal.f("close_price")), &sp),
                pnl = money(deal.f("profit"), true)
            ),
        );
        deal
    }

    // ---------------------------------------------------------------- background checks
    fn check_stops_hit(&self, quotes: &Map<String, Value>) {
        let positions = self.store.read(|s| s.pointer("/mt/positions").and_then(|v| v.as_array()).cloned().unwrap_or_default());
        for p in positions {
            let Some(q) = quotes.get(&p.s("symbol")) else { continue };
            if !q.b("tradable") || !q.has("bid") {
                continue;
            }
            let px = if p.s("side") == "buy" { q.f("bid") } else { q.f("ask") };
            let buy = p.s("side") == "buy";
            if p.has("sl") && (if buy { px <= p.f("sl") } else { px >= p.f("sl") }) {
                self.close_position(p.i("id"), px, "sl");
            } else if p.has("tp") && (if buy { px >= p.f("tp") } else { px <= p.f("tp") }) {
                self.close_position(p.i("id"), px, "tp");
            }
        }
    }

    fn trigger_pending(&self, quotes: &Map<String, Value>) {
        let orders = self.store.read(|s| s.pointer("/mt/orders").and_then(|v| v.as_array()).cloned().unwrap_or_default());
        for o in orders {
            let Some(q) = quotes.get(&o.s("symbol")) else { continue };
            if !q.b("tradable") || !q.has("bid") {
                continue;
            }
            let px = if o.s("side") == "buy" { q.f("ask") } else { q.f("bid") };
            let hit = match (o.s("side").as_str(), o.s("type").as_str()) {
                ("buy", "limit") => px <= o.f("price"),
                ("buy", "stop") => px >= o.f("price"),
                ("sell", "limit") => px >= o.f("price"),
                ("sell", "stop") => px <= o.f("price"),
                _ => false,
            };
            if !hit {
                continue;
            }
            let sp = spec(&o.s("symbol")).unwrap();
            let oid = o.i("id");
            self.store.with(|s| arr_mut(mt(s), "orders").retain(|x| x.i("id") != oid));
            let margin = o.f("volume") * sp.f("contract") * px / sp.f("leverage");
            if self.snapshot(Some(quotes)).f("free_margin") < margin {
                self.message(
                    "order",
                    &tr!("#{id} {sym}: ордер сработал, но свободной маржи не хватило — ордер отменён", id = oid, sym = o.s("symbol")),
                );
                continue;
            }
            self.open_position(&o.s("symbol"), &o.s("side"), o.f("volume"), px, pnum(o.get("sl")), pnum(o.get("tp")), Some(oid));
        }
    }

    fn check_margin(&self, quotes: &Map<String, Value>) {
        let acc = self.snapshot(Some(quotes));
        let level = acc.get("margin_level").and_then(|v| v.as_f64());
        match level {
            Some(l) if l < STOP_OUT => {
                let worst =
                    acc.arr("positions").into_iter().filter(|p| p.b("tradable")).min_by(|a, b| a.f("profit").partial_cmp(&b.f("profit")).unwrap());
                if let Some(w) = worst {
                    self.message("so", &tr!("Стоп-аут: уровень маржи {l}% ниже {so}%", l = round(l, 1), so = STOP_OUT as i64));
                    self.close_position(w.i("id"), w.f("price"), "so");
                    let q2 = self.quotes_in_use();
                    self.check_margin(&q2); // one by one until the level is back above stop-out
                }
            }
            Some(l) if l < MARGIN_CALL => {
                if !self.store.read(|s| s.pointer("/mt/margin_call").map(truthy).unwrap_or(false)) {
                    self.store.with(|s| mt(s)["margin_call"] = json!(true));
                    self.message(
                        "margin",
                        &tr!(
                            "Маржин-колл: уровень маржи {l}%. Пополните счёт или закройте позиции — при {so}% начнётся принудительное закрытие",
                            l = round(l, 1),
                            so = STOP_OUT as i64
                        ),
                    );
                }
            }
            _ => {
                if self.store.read(|s| s.pointer("/mt/margin_call").map(truthy).unwrap_or(false)) {
                    self.store.with(|s| mt(s)["margin_call"] = json!(false));
                }
            }
        }
    }

    fn next_id(&self) -> i64 {
        self.store.with(|s| {
            let m = mt(s);
            let n = m.i("next_id") + 1;
            m["next_id"] = json!(n);
            n
        })
    }
}

fn fail_preview(msg: String) -> Value {
    json!({ "errors": [msg], "warnings": [], "params": {}, "summary": {} })
}

fn valued(p: &Value, q: Option<&Value>) -> Value {
    let sp = spec(&p.s("symbol")).unwrap_or(json!({ "contract": 1, "digits": 2 }));
    let mut v = p.clone();
    match q.filter(|q| q.has("bid")) {
        Some(q) => {
            let price = if p.s("side") == "buy" { q.f("bid") } else { q.f("ask") };
            v["price"] = json!(price);
            v["profit"] = fnum(round(
                (if p.s("side") == "buy" { price - p.f("open_price") } else { p.f("open_price") - price }) * p.f("volume") * sp.f("contract"),
                2,
            ));
            v["tradable"] = json!(q.b("tradable"));
        }
        None => {
            v["price"] = Value::Null;
            v["profit"] = json!(0.0);
            v["tradable"] = json!(false);
        }
    }
    v["digits"] = sp["digits"].clone();
    v
}

fn account_figures(acc: &Value, positions: &[Value]) -> Value {
    let floating: f64 = positions.iter().map(|p| p.f("profit")).sum();
    let margin: f64 = positions.iter().map(|p| p.f("margin")).sum();
    let equity = acc.f("balance") + floating;
    json!({ "currency": acc.s("currency"), "balance": round(acc.f("balance"), 2), "equity": round(equity, 2), "margin": round(margin, 2),
            "free_margin": round(equity - margin, 2), "margin_level": if margin > 0.0 { fnum(round(equity / margin * 100.0, 2)) } else { Value::Null },
            "profit": round(floating, 2), "deposit": acc.get("deposit"), "created_at": acc.get("created_at"), "stop_out": STOP_OUT, "margin_call": MARGIN_CALL })
}

fn check_stops(side: &str, reference: f64, sl: Option<f64>, tp: Option<f64>, sp: &Value) -> Option<String> {
    let p = fmtp(Some(reference), sp);
    if let Some(s) = sl {
        if side == "buy" && s >= reference {
            return Some(tr!("Стоп-лосс для покупки должен быть ниже цены {p}", p = p));
        }
        if side == "sell" && s <= reference {
            return Some(tr!("Стоп-лосс для продажи должен быть выше цены {p}", p = p));
        }
    }
    if let Some(t) = tp {
        if side == "buy" && t <= reference {
            return Some(tr!("Тейк-профит для покупки должен быть выше цены {p}", p = p));
        }
        if side == "sell" && t >= reference {
            return Some(tr!("Тейк-профит для продажи должен быть ниже цены {p}", p = p));
        }
    }
    None
}

fn check_pending(side: &str, typ: &str, price: f64, q: &Value) -> Option<String> {
    if !q.has("bid") {
        return None;
    }
    match (side, typ) {
        ("buy", "limit") if price >= q.f("ask") => Some(tr!("Buy Limit ставится ниже текущей цены покупки")),
        ("buy", "stop") if price <= q.f("ask") => Some(tr!("Buy Stop ставится выше текущей цены покупки")),
        ("sell", "limit") if price <= q.f("bid") => Some(tr!("Sell Limit ставится выше текущей цены продажи")),
        ("sell", "stop") if price >= q.f("bid") => Some(tr!("Sell Stop ставится ниже текущей цены продажи")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::Market;
    use std::collections::HashMap;

    fn set(feed: &Feed, prices: &[(&str, f64, f64, bool)]) {
        let mut m = HashMap::new();
        for (s, bid, ask, open) in prices {
            m.insert(
                s.to_string(),
                json!({ "bid": bid, "ask": ask, "last": (bid + ask) / 2.0, "tradable": open, "spread_real": true, "source": "test",
                                            "note": if *open { Value::Null } else { json!("closed") } }),
            );
        }
        *feed.fake.lock().unwrap() = Some(m);
    }
    fn p(v: Value) -> Value {
        v
    }

    #[test]
    fn broker_end_to_end() {
        let store = crate::store::temp_store("broker");
        let market = Arc::new(Market::new(store.clone()));
        let feed = Arc::new(Feed::new(store.clone(), market, std::env::temp_dir().join(format!("w1ss-ticks-{}.json", std::process::id()))));
        let mut prices = vec![("XAUUSD", 4000.0, 4000.3, true), ("BTCUSD", 60000.0, 60000.5, true), ("AAPL", 250.0, 250.05, false)];
        set(&feed, &prices);
        let b = Broker::new(store.clone(), feed.clone());
        let acc = b.snapshot(None);
        assert!(acc.f("balance") == 10000.0 && acc.f("equity") == 10000.0 && acc.f("margin") == 0.0 && acc["margin_level"].is_null());

        let pv = b.preview(&p(json!({"op":"open","symbol":"XAUUSD","side":"buy","volume":"0.10","sl":"3980","tp":"4040"})));
        assert!(pv.has("ticket") && b.snapshot(None).arr("positions").is_empty());
        let s = &pv["summary"];
        assert_eq!(s.f("price"), 4000.3);
        assert_eq!(s.f("margin"), 2000.15);
        assert_eq!(s.f("notional"), 40003.0);
        assert_eq!(s.f("loss_at_sl"), -203.0);
        assert_eq!(s.f("profit_at_tp"), 397.0);
        assert!(pv.arr("warnings").iter().any(|w| w.as_str().unwrap().contains("раз больше")));
        let r = b.execute(&pv.s("ticket")).unwrap();
        assert_eq!(r["position"].f("open_price"), 4000.3);
        assert!(b.execute(&pv.s("ticket")).unwrap_err().contains("уже использовано"));
        let acc = b.snapshot(None);
        assert_eq!(acc.f("profit"), -3.0);
        assert!(acc.f("equity") == 9997.0 && acc.f("margin") == 2000.15 && acc.f("free_margin") == 7996.85);
        assert_eq!(acc.f("margin_level"), round(9997.0 / 2000.15 * 100.0, 2));

        let errs = |v: Value, w: &str| b.preview(&v).arr("errors").iter().any(|x| x.as_str().unwrap().contains(w));
        assert!(errs(json!({"op":"open","symbol":"XAUUSD","side":"buy","volume":"0.10","sl":"4010"}), "Стоп-лосс"));
        assert!(errs(json!({"op":"open","symbol":"XAUUSD","side":"sell","volume":"0.10","tp":"4010"}), "Тейк-профит"));
        assert!(errs(json!({"op":"open","symbol":"XAUUSD","side":"buy","volume":"0.005"}), "Объём"));
        assert!(errs(json!({"op":"open","symbol":"XAUUSD","side":"buy","volume":"5"}), "маржи"));
        assert!(!b.preview(&json!({"op":"open","symbol":"AAPL","side":"buy","volume":"1"})).has("ticket"));
        let e = b.preview(&json!({"op":"open","symbol":"EURUSD","side":"buy","volume":"1"}));
        assert!(!e.has("ticket") && !e.arr("errors").is_empty());

        let pv = b.preview(&json!({"op":"open","symbol":"BTCUSD","side":"buy","volume":"0.01"}));
        prices[1] = ("BTCUSD", 61000.0, 61000.5, true);
        set(&feed, &prices);
        assert!(b.execute(&pv.s("ticket")).unwrap_err().contains("Цена изменилась"));
        prices[1] = ("BTCUSD", 60000.0, 60000.5, true);
        set(&feed, &prices);

        let pos = b.snapshot(None).arr("positions")[0].clone();
        b.modify(&json!({"id": pos["id"], "sl":"3990","tp":"4020"})).unwrap();
        let pos = b.snapshot(None).arr("positions")[0].clone();
        assert!(pos.f("sl") == 3990.0 && pos.f("tp") == 4020.0);
        assert!(b.modify(&json!({"id": pos["id"], "sl":"4005"})).unwrap_err().contains("Стоп-лосс"));
        prices[0] = ("XAUUSD", 4020.5, 4020.8, true);
        set(&feed, &prices);
        b.tick();
        let last = || store.read(|x| x["mt"]["deals"].as_array().unwrap().last().cloned().unwrap());
        let d = last();
        assert!(b.snapshot(None).arr("positions").is_empty() && d.s("reason") == "tp" && d.f("close_price") == 4020.5);
        assert!(d.f("profit") == 202.0 && b.snapshot(None).f("balance") == 10202.0);

        let pv = b.preview(&json!({"op":"open","symbol":"XAUUSD","side":"sell","volume":"0.05","sl":"4030"}));
        b.execute(&pv.s("ticket")).unwrap();
        assert_eq!(b.snapshot(None).arr("positions")[0].f("open_price"), 4020.5);
        prices[0] = ("XAUUSD", 4030.2, 4030.5, true);
        set(&feed, &prices);
        b.tick();
        let d = last();
        assert!(d.s("reason") == "sl" && d.f("close_price") == 4030.5 && d.f("profit") == -50.0);

        let pv = b.preview(&json!({"op":"open","symbol":"BTCUSD","side":"buy","volume":"0.02"}));
        let id = b.execute(&pv.s("ticket")).unwrap()["position"]["id"].clone();
        let cl = b.preview(&json!({"op":"close","position_id": id}));
        assert!(cl["summary"].f("profit") == -0.01 && b.snapshot(None).arr("positions").len() == 1);
        b.execute(&cl.s("ticket")).unwrap();
        assert!(b.snapshot(None).arr("positions").is_empty());
        assert!(b.execute(&cl.s("ticket")).unwrap_err().contains("уже использовано"));

        assert!(errs(json!({"op":"open","symbol":"BTCUSD","side":"buy","type":"limit","volume":"0.01","price":"61000"}), "Buy Limit"));
        let pv = b.preview(&json!({"op":"open","symbol":"BTCUSD","side":"buy","type":"limit","volume":"0.01","price":"59500","tp":"60500"}));
        let oid = b.execute(&pv.s("ticket")).unwrap()["order"].i("id");
        assert!(b.snapshot(None).arr("orders").len() == 1 && b.snapshot(None).arr("positions").is_empty());
        b.tick();
        assert_eq!(b.snapshot(None).arr("orders").len(), 1);
        prices[1] = ("BTCUSD", 59499.0, 59499.5, true);
        set(&feed, &prices);
        b.tick();
        let acc = b.snapshot(None);
        assert!(acc.arr("orders").is_empty() && acc.arr("positions").len() == 1 && acc.arr("positions")[0].i("id") == oid);
        prices[1] = ("BTCUSD", 60600.0, 60600.5, true);
        set(&feed, &prices);
        b.tick();
        assert!(b.snapshot(None).arr("positions").is_empty());
        let pv = b.preview(&json!({"op":"open","symbol":"BTCUSD","side":"sell","type":"stop","volume":"0.01","price":"59000"}));
        let oid = b.execute(&pv.s("ticket")).unwrap()["order"]["id"].clone();
        b.cancel(&json!({"id": oid})).unwrap();
        assert!(b.snapshot(None).arr("orders").is_empty());

        store.with(|x| x["mt"]["account"]["balance"] = json!(1000.0));
        prices[0] = ("XAUUSD", 4000.0, 4000.0, true);
        set(&feed, &prices);
        for _ in 0..3 {
            let pv = b.preview(&json!({"op":"open","symbol":"XAUUSD","side":"buy","volume":"0.01"}));
            b.execute(&pv.s("ticket")).unwrap();
        }
        let acc = b.snapshot(None);
        assert!(acc.f("margin") == 600.0 && acc.f("margin_level") == 166.67);
        let has_kind = |k: &str| store.read(|x| x["mt"]["messages"].as_array().unwrap().iter().any(|m| m.s("kind") == k));
        prices[0] = ("XAUUSD", 3900.0, 3900.0, true);
        set(&feed, &prices);
        b.tick();
        assert!(!has_kind("margin"));
        prices[0] = ("XAUUSD", 3850.0, 3850.0, true);
        set(&feed, &prices);
        b.tick();
        assert!(has_kind("margin") && b.snapshot(None).arr("positions").len() == 3);
        prices[0] = ("XAUUSD", 3750.0, 3750.0, true);
        set(&feed, &prices);
        b.tick();
        let acc = b.snapshot(None);
        let so = store.read(|x| x["mt"]["deals"].as_array().unwrap().iter().filter(|d| d.s("reason") == "so").count());
        assert!(acc.arr("positions").len() == 2 && acc.f("margin_level") == 62.5 && so == 1, "{acc}");
        assert_eq!(acc.f("balance"), 750.0);

        let h = b.history(&json!({}));
        let sm = &h["summary"];
        assert!(
            sm.i("count") as usize == h.arr("deals").len()
                && sm.f("net") == round(sm.f("profit") + sm.f("loss"), 2)
                && sm.has("win_rate")
                && sm.has("avg_loss")
        );
        assert!(b.history(&json!({"symbol":"BTCUSD"})).arr("deals").iter().all(|d| d.s("symbol") == "BTCUSD"));
        assert!(b.history(&json!({"side":"sell"})).arr("deals").iter().all(|d| d.s("side") == "sell"));
        let msgs = b.messages(false);
        assert!(msgs.iter().any(|m| m.s("kind") == "tp") && msgs.iter().any(|m| m.s("kind") == "so"));

        b.reset();
        let acc = b.snapshot(None);
        assert!(acc.f("balance") == 10000.0 && acc.arr("positions").is_empty() && b.history(&json!({})).arr("deals").is_empty());
    }
}
