//! monobank official personal API, read-only. Each endpoint at most once per 60 s;
//! one statement request covers at most 31 days + 1 hour. At most one request per 61 s in total.
use crate::finance::{categorize, currency, local_fmt};
use crate::store::Store;
use crate::tr;
use crate::util::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const API: &str = "https://api.monobank.ua";
const WINDOW: i64 = 31 * 86_400;
const MIN_GAP: i64 = 61;

pub struct Monobank {
    store: Arc<Store>,
    last_call: Mutex<i64>,
}

fn mono(s: &mut Value) -> &mut Value {
    let fin = &mut s["finance"];
    if !fin.get("mono").map(|v| v.is_object()).unwrap_or(false) {
        fin["mono"] = json!({});
    }
    &mut fin["mono"]
}

impl Monobank {
    pub fn new(store: Arc<Store>) -> Self {
        Monobank { store, last_call: Mutex::new(0) }
    }

    pub fn configured(&self) -> bool {
        !self.store.config().s("monobank_token").is_empty()
    }

    /// called every ~20 s; at most one API request
    pub fn tick(&self) {
        if !self.configured() || chrono::Utc::now().timestamp() - *self.last_call.lock().unwrap() < MIN_GAP {
            return;
        }
        let st = self.store.with(|s| mono(s).clone());
        if !st.has("accounts_at") || minutes_since(&st.s("accounts_at")) > 30.0 {
            self.fetch_client_info();
        } else if let Some((acc, from, to, back)) = self.next_statement_job() {
            self.fetch_statement(&acc, from, to, back);
        }
    }

    #[cfg(test)]
    pub fn unthrottle(&self) {
        *self.last_call.lock().unwrap() = 0;
    }

    pub fn reset(&self) {
        self.store.with(|s| s["finance"]["mono"] = json!({}));
    }

    fn call(&self, path: &str) -> Option<Value> {
        *self.last_call.lock().unwrap() = chrono::Utc::now().timestamp();
        let token = self.store.config().s("monobank_token");
        let r = match http("GET", &format!("{API}{path}"), &[("X-Token", token)], None, 30) {
            Ok(r) => r,
            Err(e) => {
                self.store.status("monobank", json!({ "error": format!("monobank: {e}") }));
                return None;
            }
        };
        let data = r.json();
        match r.code {
            200 => data,
            401 | 403 => {
                self.store.status("monobank", json!({ "error": tr!("monobank отклонил токен. Создайте новый на api.monobank.ua") }));
                None
            }
            429 => {
                self.store.status("monobank", json!({ "error": tr!("monobank: слишком частые запросы, подождём") }));
                None
            }
            c => {
                let msg = data.as_ref().map(|d| d.s("errorDescription")).filter(|m| !m.is_empty()).unwrap_or(format!("HTTP {c}"));
                self.store.status("monobank", json!({ "error": format!("monobank: {msg}") }));
                None
            }
        }
    }

    fn fetch_client_info(&self) {
        let Some(d) = self.call("/personal/client-info").filter(|d| d.is_object()) else { return };
        let cur_of = |v: &Value| currency(num(&v["currencyCode"]) as i64).map(String::from).unwrap_or_else(|| v["currencyCode"].to_string());
        let accounts: Vec<Value> = d
            .arr("accounts")
            .iter()
            .map(|a| {
                let cur = cur_of(a);
                let pan = a["maskedPan"].as_array().and_then(|p| p.first()).and_then(|p| p.as_str()).map(|p| {
                    let c: Vec<char> = p.chars().collect();
                    format!(" {}", c[c.len().saturating_sub(4)..].iter().collect::<String>())
                });
                json!({ "id": format!("mono:{}", a.s("id")), "api_id": a.s("id"), "bank": "monobank", "kind": "card",
                        "name": format!("monobank {} {cur}{}", type_ru(&a.s("type")), pan.unwrap_or_default()),
                        "currency": cur, "balance": num(&a["balance"]) / 100.0, "credit_limit": num(&a["creditLimit"]) / 100.0, "synced": true })
            })
            .collect();
        let jars: Vec<Value> = d
            .arr("jars")
            .iter()
            .map(|j| {
                json!({ "id": format!("mono:{}", j.s("id")), "api_id": j.s("id"), "bank": "monobank", "kind": "jar",
                        "name": tr!("Банка «{t}»", t = j.s("title")), "currency": cur_of(j), "balance": num(&j["balance"]) / 100.0,
                        "goal": if j.has("goal") { json!(num(&j["goal"]) / 100.0) } else { Value::Null }, "synced": false })
            })
            .collect();
        let (na, nj) = (accounts.len(), jars.len());
        self.store.with(|s| {
            let fin = &mut s["finance"];
            let mut all: Vec<Value> = fin.arr("accounts").into_iter().filter(|a| a.s("bank") != "monobank").collect();
            all.extend(accounts);
            all.extend(jars);
            fin["accounts"] = Value::Array(all);
            let m = mono(s);
            m["accounts_at"] = json!(iso());
            m["client_name"] = d["name"].clone();
        });
        self.store.status("monobank", json!({ "ok": true }));
        log(tr!("monobank: {a} счетов, {j} банок обновлено", a = na, j = nj));
    }

    /// backfill each card account month by month, then keep it current
    fn next_statement_job(&self) -> Option<(Value, i64, i64, bool)> {
        let cfg = self.store.config();
        let now = chrono::Utc::now().timestamp();
        self.store.with(|s| {
            let accounts: Vec<Value> = s["finance"].arr("accounts").into_iter().filter(|a| a.s("bank") == "monobank" && a.b("synced")).collect();
            let start = now - cfg.i("finance_backfill_months") * 30 * 86_400;
            let m = mono(s);
            let cursors = obj_mut(m, "cursors").clone();
            // 1) history not loaded yet
            if let Some(acc) = accounts.iter().find(|a| cursors.get(&a.s("id")).map(|c| c.i("back") > start).unwrap_or(true)) {
                let c = cursors.get(&acc.s("id")).cloned().unwrap_or(json!({ "back": now, "fwd": now - 60 }));
                let to = c.i("back");
                let from = (to - WINDOW + 3600).max(start);
                if from < to {
                    return Some((acc.clone(), from, to, true));
                }
            }
            // 2) keep fresh, at most every 5 min, least recently synced first
            let acc = accounts.iter().min_by_key(|a| cursors.get(&a.s("id")).map(|c| c.s("fwd_at")).unwrap_or_default())?;
            let c = cursors.get(&acc.s("id"))?;
            if c.has("fwd_at") && minutes_since(&c.s("fwd_at")) < 5.0 {
                return None;
            }
            Some((acc.clone(), c.i("fwd") - 3600, now, false))
        })
    }

    fn fetch_statement(&self, acc: &Value, from: i64, to: i64, back: bool) {
        let Some(items) = self.call(&format!("/personal/statement/{}/{from}/{to}", acc.s("api_id"))) else { return };
        let Some(items) = items.as_array() else { return };
        let txs: Vec<Value> = items.iter().map(|i| convert(i, acc)).collect();
        let full = items.len() >= 500;
        let oldest = items.iter().map(|i| i.i("time")).min().unwrap_or(from);
        let id = acc.s("id");
        let added = self.store.with(|s| {
            let added = add_transactions(&mut s["finance"], txs);
            let cursors = obj_mut(mono(s), "cursors");
            let c = cursors.entry(id).or_insert(json!({ "back": to, "fwd": to }));
            if back {
                c["back"] = json!(if full { oldest } else { from });
            } else {
                c["fwd"] = json!(to);
                c["fwd_at"] = json!(iso());
            }
            added
        });
        self.store.status("monobank", json!({ "ok": true }));
        if added > 0 {
            log(tr!(
                "monobank: {acc} {from}–{to}: +{n} операций",
                acc = acc.s("name"),
                from = local_fmt(from, "%d.%m.%Y"),
                to = local_fmt(to, "%d.%m.%Y"),
                n = added
            ));
        }
    }
}

fn type_ru(t: &str) -> String {
    let ru = match t {
        "black" => "чёрная",
        "white" => "белая",
        "platinum" => "platinum",
        "iron" => "iron",
        "fop" => "ФОП",
        "yellow" => "жёлтая",
        "eAid" => "еПідтримка",
        _ => return t.to_string(),
    };
    crate::i18n::t0(ru)
}

fn convert(i: &Value, acc: &Value) -> Value {
    json!({
        "id": format!("mono:{}", i.s("id")), "account": acc.s("id"), "bank": "monobank", "time": i.i("time"),
        "amount": num(&i["amount"]) / 100.0, "currency": acc.s("currency"), "operation_amount": num(&i["operationAmount"]) / 100.0,
        "description": i.s("description"), "comment": i.get("comment"), "counter_name": i.get("counterName"), "mcc": i.get("mcc"),
        "cashback": num(&i["cashbackAmount"]) / 100.0, "commission": num(&i["commissionRate"]) / 100.0,
        "balance": if i.has("balance") { json!(num(&i["balance"]) / 100.0) } else { Value::Null }, "hold": i.b("hold")
    })
}

/// Insert or update (a held transaction can later settle). Returns the number of new transactions.
pub fn add_transactions(fin: &mut Value, txs: Vec<Value>) -> usize {
    let rules = fin.get("rules").and_then(|r| r.as_object()).cloned().unwrap_or_default();
    let list = arr_mut(fin, "transactions");
    let mut index: std::collections::HashMap<String, usize> = list.iter().enumerate().map(|(i, t)| (t.s("id"), i)).collect();
    let mut added = 0;
    for mut t in txs {
        if let Some(&i) = index.get(&t.s("id")) {
            if let (Some(old), Some(new)) = (list[i].as_object_mut(), t.as_object()) {
                for (k, v) in new {
                    if !["category", "category_source", "note"].contains(&k.as_str()) {
                        old.insert(k.clone(), v.clone());
                    }
                }
            }
        } else {
            let (c, src) = categorize(&t, &rules);
            t["category"] = json!(c);
            t["category_source"] = json!(src);
            index.insert(t.s("id"), list.len());
            list.push(t);
            added += 1;
        }
    }
    list.sort_by_key(|t| -t.i("time"));
    added
}
