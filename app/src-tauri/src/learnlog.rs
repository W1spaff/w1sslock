//! Learning journal: a dated record of what the app learned and what it changed.
//! Every 10 minutes it compares the current state with the last review and writes down the differences.
use crate::analyzer::EVENT_TYPES;
use crate::i18n::t0;
use crate::research::Research;
use crate::shadow::Shadow;
use crate::store::Store;
use crate::tr;
use crate::trader::Learner;
use crate::util::*;
use serde_json::{json, Map, Value};
use std::sync::Arc;

pub fn event_ru(ev: &str) -> &str {
    match ev {
        "armed_conflict" => "Вооружённый конфликт",
        "peace_ceasefire" => "Перемирие / мир",
        "natural_disaster" => "Стихийное бедствие",
        "energy_supply" => "Нефть и энергия",
        "central_bank" => "Центробанк",
        "inflation_jobs_data" => "Инфляция / занятость",
        "trade_tariffs" => "Пошлины / торговля",
        "sanctions" => "Санкции",
        "health_outbreak" => "Эпидемия",
        "company_earnings" => "Отчёт компании",
        "company_news" => "Новость компании",
        "regulation_legal" => "Регулирование / суд",
        "technology_ai" => "Технологии / ИИ",
        "crypto" => "Криптовалюты",
        "politics_elections" => "Политика / выборы",
        "other" => "Другое",
        x => x,
    }
}

const KEEP: usize = 2000;
const EVERY_MIN: f64 = 10.0;
const MILESTONES: &[i64] = &[10, 50, 100, 250, 500, 1000, 2500, 5000, 10_000, 25_000, 50_000];

pub struct LearnLog {
    store: Arc<Store>,
    learner: Arc<Learner>,
    shadow: Arc<Shadow>,
    research: Option<Arc<Research>>,
}

impl LearnLog {
    pub fn new(store: Arc<Store>, learner: Arc<Learner>, shadow: Arc<Shadow>, research: Option<Arc<Research>>) -> Self {
        LearnLog { store, learner, shadow, research }
    }

    pub fn add(&self, kind: &str, text: &str) {
        let e = json!({ "at": iso(), "kind": kind, "text": text });
        self.store.with(|s| {
            let l = arr_mut(s, "learn_log");
            l.push(e);
            if l.len() > KEEP {
                let x = l.len() - KEEP;
                l.drain(0..x);
            }
        });
    }

    pub fn list(&self, limit: usize) -> Vec<Value> {
        self.store.read(|s| s.arr("learn_log").into_iter().rev().take(limit).collect())
    }

    pub fn review(&self, force: bool) {
        let prev = self.store.read(|s| s.get("learn_state").cloned().filter(|v| v.is_object()).unwrap_or(json!({})));
        if !force && prev.has("at") && minutes_since(&prev.s("at")) < EVERY_MIN {
            return;
        }
        let had = prev.has("at");
        let mut now_rules = Map::new();
        let mut now_strats = Map::new();

        let rules: Vec<String> = self.store.read(|s| {
            let mut r: Vec<String> = s.get("rules").and_then(|v| v.as_object()).map(|o| o.keys().cloned().collect()).unwrap_or_default();
            if let Some(st) = s.pointer("/shadow/stats").and_then(|v| v.as_object()) {
                for k in st.keys() {
                    if !r.contains(k) {
                        r.push(k.clone());
                    }
                }
            }
            r
        });
        let fresh = ["новое правило — проверяем", "мало данных — пробная сделка малым размером"]; // both mean "no data yet"
        for rule in rules {
            let st = self.learner.status(&rule);
            now_rules.insert(rule.clone(), json!(st));
            let old = prev.get("rules").and_then(|r| r.get(&rule)).and_then(|v| v.as_str()).map(String::from);
            if old.as_deref() == Some(st) || (fresh.contains(&st) && old.as_deref().map(|o| fresh.contains(&o)).unwrap_or(true)) {
                continue;
            }
            self.add(
                "rule",
                &tr!("Правило «{r}»: {a} → {b}", r = pretty(&rule), a = t0(old.as_deref().unwrap_or("новое правило — проверяем")), b = t0(st)),
            );
        }

        for ev in EVENT_TYPES {
            let bs = self.shadow.best_strategy(ev);
            let key = bs.as_ref().map(|b| format!("{}|{}|{}", rb(&b["hold"]), rb(&b["tp"]), rb(&b["sl"])));
            now_strats.insert(ev.to_string(), opt_s(&key));
            let old = prev.get("strategies").and_then(|r| r.get(*ev)).and_then(|v| v.as_str()).map(String::from);
            if old == key {
                continue;
            }
            if let Some(b) = &bs {
                self.add(
                    "strategy",
                    &tr!(
                        "{e}: принята доказанная стратегия — {s} (в среднем {m}% за сделку, {n} тестов, 95% интервал {lo}…{hi}%)",
                        e = t0(event_ru(ev)),
                        s = describe(b),
                        m = format!("{:+.2}", b.f("mean")),
                        n = b.i("n"),
                        lo = format!("{:+.2}", b.f("lo")),
                        hi = format!("{:+.2}", b.f("hi"))
                    ),
                );
            } else if old.is_some() {
                self.add(
                    "strategy",
                    &tr!("{e}: стратегия больше не доказана новыми данными — вернулись настройки по умолчанию", e = t0(event_ru(ev))),
                );
            }
        }

        let mut now = json!({ "at": iso(), "rules": now_rules, "strategies": now_strats, "cost_model": 2 });
        if had && prev.i("cost_model") != 2 {
            self.add("milestone", &tr!("Издержки теперь считаются по ликвидности инструмента: крупные ETF 0,03%, крупные акции 0,05%, остальные и крипта 0,10% за сторону"));
        }
        let ok = self.shadow.single_source_ok();
        now["single_ok"] = json!(ok);
        if had && prev.get("single_ok").and_then(|v| v.as_bool()) != Some(ok) {
            self.add(
                "strategy",
                &if ok {
                    tr!("Новости из одного источника: тесты показали плюс после комиссий — снова разрешены сделки (половинным размером)")
                } else {
                    tr!("Новости из одного источника: в тестах минус после комиссий — по ним только теневые тесты, без сделок")
                },
            );
        }
        let done = self.shadow.evidence().i("samples");
        let read = self.research.as_ref().map(|r| r.counts().i("analysed")).unwrap_or(0);
        for (k, val, text) in [("shadow_done", done, "Завершено {n} теневых тестов"), ("research_read", read, "Прочитано {n} исследований")]
        {
            let crossed = MILESTONES.iter().filter(|m| **m <= val && **m > prev.i(k)).max();
            if let (Some(c), true) = (crossed, had) {
                self.add("milestone", &tr!(text, n = c));
            }
            now[k] = json!(val);
        }
        self.store.with(|s| s["learn_state"] = now);
    }
}

/// a JSON value as Ruby's to_s would print it inside a string ("" for nil)
fn rb(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.as_f64().filter(|f| f.fract() == 0.0 && n.is_f64()).map(|f| format!("{f:.1}")).unwrap_or_else(|| n.to_string()),
        x => x.to_string(),
    }
}

fn opt_s(s: &Option<String>) -> Value {
    s.as_ref().map(|x| json!(x)).unwrap_or(Value::Null)
}

pub fn describe(bs: &Value) -> String {
    let mut parts = vec![tr!("держать {m} мин", m = rb(&bs["hold"]))];
    if bs.has("tp") {
        parts.push(tr!("тейк-профит {p}%", p = rb(&bs["tp"])));
    }
    if bs.has("sl") {
        parts.push(tr!("стоп-лосс {p}%", p = rb(&bs["sl"])));
    }
    parts.join(", ")
}

fn pretty(rule: &str) -> String {
    let p: Vec<&str> = rule.split('|').collect();
    let (ev, t, d) = (p.first().copied().unwrap_or(""), p.get(1).copied().unwrap_or(""), p.get(2).copied().unwrap_or(""));
    format!("{} → {t} {}", t0(event_ru(ev)), if d == "long" { tr!("рост") } else { tr!("падение") })
}
