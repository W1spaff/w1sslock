//! Phone alerts: important verified news, virtual trade results, morning/evening digests,
//! weekly/monthly summaries, your own price/keyword alerts, warnings before big economic releases.
//! Channels: Telegram bot, iMessage (Messages app on this Mac), WhatsApp via CallMeBot. Failed sends retry at 2/5/10/20 min.
use crate::market::Prices;
use crate::store::Store;
use crate::terminal::Terminal;
use crate::tr;
use crate::trader::Trader;
use crate::util::*;
use chrono::{Datelike, Local, TimeZone, Timelike};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const RETRY_MINUTES: [i64; 4] = [2, 5, 10, 20];

/// tests replace the real channels: (channel, text) -> "ok" or an error text
pub type FakeSend = fn(&str, &str) -> String;

pub struct Notifier {
    store: Arc<Store>,
    trader: Arc<Trader>,
    pub market: OnceLock<Arc<dyn Prices>>,
    pub terminal: OnceLock<Arc<Terminal>>,
    pub fake: Mutex<Option<FakeSend>>,
}

fn notify<'a>(s: &'a mut Value) -> &'a mut Value {
    if !s.get("notify").map(|v| v.is_object()).unwrap_or(false) {
        s["notify"] = json!({});
    }
    s.get_mut("notify").unwrap()
}

impl Notifier {
    pub fn new(store: Arc<Store>, trader: Arc<Trader>) -> Self {
        Notifier { store, trader, market: OnceLock::new(), terminal: OnceLock::new(), fake: Mutex::new(None) }
    }

    pub fn channels(&self, cfg: &Value) -> Vec<&'static str> {
        let mut ch = vec![];
        if !cfg.s("notify_telegram_token").is_empty() && !cfg.s("notify_telegram_chat").is_empty() {
            ch.push("telegram");
        }
        if !cfg.s("notify_imessage_to").is_empty() {
            ch.push("imessage");
        }
        if !cfg.s("notify_whatsapp_phone").is_empty() && !cfg.s("notify_whatsapp_key").is_empty() {
            ch.push("whatsapp");
        }
        ch
    }

    pub fn tick(&self) {
        let cfg = self.store.config();
        if self.channels(&cfg).is_empty() {
            return;
        }
        self.store.with(|s| {
            notify(s);
        });
        self.retry_failed();
        self.news_alerts(&cfg);
        self.trade_alerts(&cfg);
        self.user_alerts();
        self.econ_alerts(&cfg);
        self.health(&cfg);
        self.summaries(&cfg);
    }

    // ---------------------------------------------------------------- your own alerts
    pub fn user_alerts(&self) {
        let alerts: Vec<Value> = self.store.read(|s| s.arr("alerts").into_iter().filter(|a| a.b("active")).collect());
        for a in alerts {
            match a.s("type").as_str() {
                "price" => self.check_price_alert(&a),
                "keyword" => self.check_keyword_alert(&a),
                _ => {}
            }
        }
    }

    fn check_price_alert(&self, a: &Value) {
        let Some(m) = self.market.get() else { return };
        let Some(q) = m.quote(&a.s("ticker")) else { return };
        if !q.fresh {
            return;
        }
        let hit = if a.s("op") == "above" { q.price >= a.f("value") } else { q.price <= a.f("value") };
        if !hit {
            return;
        }
        let id = a.s("id");
        self.store.with(|s| {
            if let Some(x) = arr_mut(s, "alerts").iter_mut().find(|y| y.s("id") == id) {
                x["active"] = json!(false);
                x["fired_at"] = json!(iso());
            }
        });
        let word = if a.s("op") == "above" { tr!("выше") } else { tr!("ниже") };
        let mut text = format!("🔔 {}", tr!("{t}: цена {p} $ — {w} {v} $", t = a.s("ticker"), p = round(q.price, 2), w = word, v = a.f("value")));
        if !a.s("note").is_empty() {
            text.push_str(&format!("\n{}", a.s("note")));
        }
        self.deliver(&text, "alert", None, 0);
    }

    fn check_keyword_alert(&self, a: &Value) {
        let words: Vec<String> = a.s("words").to_lowercase().split_whitespace().map(String::from).collect();
        if words.is_empty() {
            return;
        }
        let id = a.s("id");
        let hits: Vec<Value> = self.store.read(|s| {
            let seen: Vec<String> = s
                .pointer(&format!("/notify/kw_seen/{id}"))
                .and_then(|v| v.as_array())
                .map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
                .unwrap_or_default();
            s.get("stories")
                .and_then(|v| v.as_object())
                .map(|o| {
                    o.values()
                        .filter(|st| {
                            if seen.contains(&st.s("key")) || minutes_since(&st.s("first_seen")) > 180.0 {
                                return false;
                            }
                            let text = ["headline", "summary_ru", "summary_en", "title_ru", "title_en", "description"]
                                .iter()
                                .map(|k| st.s(k))
                                .collect::<Vec<_>>()
                                .join(" ")
                                .to_lowercase();
                            words.iter().all(|w| text.contains(w))
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        });
        if hits.is_empty() {
            return;
        }
        let keys: Vec<Value> = hits.iter().map(|st| json!(st.s("key"))).collect();
        self.store.with(|s| {
            let n = notify(s);
            let kw = obj_mut(n, "kw_seen");
            let mut list: Vec<Value> = kw.get(&id).and_then(|v| v.as_array()).cloned().unwrap_or_default();
            list.extend(keys);
            let start = list.len().saturating_sub(300);
            kw.insert(id.clone(), Value::Array(list[start..].to_vec()));
        });
        let cfg = self.store.config();
        for st in hits.iter().take(5) {
            let text = format!(
                "🔎 {}\n{}\n{} · {}\n{}",
                tr!("Слово «{w}» в новостях", w = a.s("words")),
                story_summary(st),
                st.arr("sources").iter().take(3).map(|x| x.as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(", "),
                tr!(&st.s("status_ru")),
                st.s("url")
            );
            if self.allowed_now(&cfg) {
                self.deliver(text.trim(), "alert", None, 0);
            } else {
                self.queue("news", &format!("• {}", story_summary(st)), 4);
            }
        }
    }

    /// 15 minutes before high-impact USD/EUR releases
    pub fn econ_alerts(&self, cfg: &Value) {
        if !cfg.b("notify_econ") {
            return;
        }
        let Some(term) = self.terminal.get() else { return };
        for e in term.economic(false) {
            if e.s("impact") != "high" || !["USD", "EUR"].contains(&e.s("country").as_str()) {
                continue;
            }
            let Some(t) = parse_time(&e.s("time")) else { continue };
            let mins = (t - now()).num_seconds() as f64 / 60.0;
            if !(0.0..=16.0).contains(&mins) {
                continue;
            }
            let key = format!("{}|{}", e.s("time"), e.s("title"));
            if self.store.read(|s| {
                s.pointer("/notify/econ_done").and_then(|v| v.as_array()).map(|a| a.iter().any(|x| x.as_str() == Some(&key))).unwrap_or(false)
            }) {
                continue;
            }
            let k2 = key.clone();
            self.store.with(|s| {
                let list = arr_mut(notify(s), "econ_done");
                list.push(json!(k2));
                if list.len() > 200 {
                    let x = list.len() - 200;
                    list.drain(0..x);
                }
            });
            let dash = |v: String| if v.is_empty() { "—".to_string() } else { v };
            let text = format!(
                "📅 {}\n{}\n{}",
                tr!("Через {m} мин: {t} ({c})", m = mins.round() as i64, t = e.s("title"), c = e.s("country")),
                tr!("Прогноз: {f} · Было: {p}", f = dash(e.s("forecast")), p = dash(e.s("previous"))),
                tr!("Новые сделки приостановлены на ±{n} мин.", n = cfg.i("event_pause_min"))
            );
            if self.allowed_now(cfg) {
                self.deliver(&text, "econ", None, 0);
            }
        }
    }

    /// Sends to one channel or all; failed channels are retried later. Returns {channel: "ok" | error}.
    pub fn deliver(&self, text: &str, kind: &str, only: Option<&str>, attempt: usize) -> Value {
        let cfg = self.store.config();
        let chans: Vec<String> = match only {
            Some(c) => vec![c.to_string()],
            None => self.channels(&cfg).iter().map(|c| c.to_string()).collect(),
        };
        let mut results = serde_json::Map::new();
        for ch in &chans {
            let r = if let Some(f) = *self.fake.lock().unwrap() {
                f(ch, text)
            } else {
                match ch.as_str() {
                    "telegram" => send_telegram(text, &cfg),
                    "whatsapp" => send_whatsapp(text, &cfg),
                    "imessage" => send_imessage(text, &cfg),
                    _ => "?".into(),
                }
            };
            results.insert(ch.clone(), json!(r));
        }
        let failed: Vec<String> = results.iter().filter(|(_, r)| r.as_str() != Some("ok")).map(|(k, _)| k.clone()).collect();
        let res_v = Value::Object(results.clone());
        let (text2, kind2) = (text.to_string(), kind.to_string());
        self.store.with(|s| {
            let n = notify(s);
            let log = arr_mut(n, "log");
            log.insert(0, json!({ "at": iso(), "kind": kind2, "text": text2, "results": res_v, "attempt": attempt + 1 }));
            log.truncate(100);
            let sent = arr_mut(n, "sent_times");
            sent.push(json!(iso()));
            sent.retain(|t| minutes_since(t.as_str().unwrap_or("")) < 60.0);
            if !failed.is_empty() && kind2 != "test" && attempt < RETRY_MINUTES.len() {
                arr_mut(n, "retry").push(json!({ "text": text2, "kind": kind2, "channels": failed, "attempt": attempt + 1,
                                                  "due": iso_at(now() + chrono::Duration::minutes(RETRY_MINUTES[attempt])) }));
            }
        });
        let summary = results
            .iter()
            .map(|(k, v)| format!("{k} {}", if v.as_str() == Some("ok") { "✓".to_string() } else { v.as_str().unwrap_or("").to_string() }))
            .collect::<Vec<_>>()
            .join(", ");
        log(tr!("Уведомление ({kind}): {res}", kind = kind, res = summary));
        Value::Object(results)
    }

    pub(crate) fn retry_failed(&self) {
        let due: Vec<Value> = self.store.with(|s| {
            let list = std::mem::take(arr_mut(notify(s), "retry"));
            let (ready, later): (Vec<Value>, Vec<Value>) =
                list.into_iter().partition(|r| parse_time(&r.s("due")).map(|t| t <= now()).unwrap_or(true));
            notify(s)["retry"] = Value::Array(later);
            ready
        });
        let chans = self.channels(&self.store.config());
        for r in due {
            for ch in r.arr("channels") {
                let c = ch.as_str().unwrap_or("");
                if chans.contains(&c) {
                    self.deliver(&r.s("text"), &r.s("kind"), Some(c), r.i("attempt") as usize);
                }
            }
        }
    }

    pub fn telegram_chat_id(&self) -> Result<Value, String> {
        let token = self.store.config().s("notify_telegram_token");
        if token.is_empty() {
            return Err(tr!("Сначала вставьте токен бота"));
        }
        let (code, d) = get_json(&format!("https://api.telegram.org/bot{token}/getUpdates"), &[]);
        if code == 409 {
            return Err(tr!("Этот бот уже подключён к другому сервису (вебхук), поэтому найти чат через него нельзя. Создайте для W1ssLock отдельного бота в @BotFather или впишите ID чата вручную — свой ID покажет бот @userinfobot."));
        }
        if code != 200 || !d.b("ok") {
            return Err(tr!("Telegram отклонил токен"));
        }
        let msg = d.arr("result").iter().rev().find_map(|u| u.get("message").or_else(|| u.get("edited_message")).cloned());
        let Some(msg) = msg else {
            return Err(tr!("Напишите вашему боту в Telegram любое сообщение (например /start) и нажмите ещё раз"));
        };
        let chat = &msg["chat"];
        let name = [chat.s("first_name"), chat.s("last_name")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ");
        Ok(json!({ "chat_id": chat.s("id"), "name": name }))
    }

    // ---------------------------------------------------------------- the app's own health
    /// A problem that lasts 15 min is sent once (outside quiet hours); when it clears, one "fixed" message follows.
    fn health(&self, cfg: &Value) {
        if !cfg.b("notify_health") {
            return;
        }
        let problems = self.store.read(|s| health_problems(s, cfg));
        let (mut send, mut fixed) = (vec![], vec![]);
        self.store.with(|s| {
            if s.b("unclean_start") {
                s["unclean_start"] = json!(false);
                obj_mut(notify(s), "health").insert(
                    "restart".into(),
                    json!({ "since": "", "sent": false, "once": true, "text": tr!("W1ssLock перезапустился после неожиданной остановки — проверьте журнал") }),
                );
            }
            let h = obj_mut(notify(s), "health");
            let gone: Vec<String> = h.iter().filter(|(k, v)| !v.b("once") && !problems.iter().any(|p| &p.0 == *k)).map(|(k, _)| k.clone()).collect();
            for k in gone {
                // an alert already sent stays until its "fixed" message goes out (it may wait for quiet hours to end)
                if h.get(&k).map(|v| v.b("sent")).unwrap_or(false) {
                    h[&k]["resolved"] = json!(true);
                } else {
                    h.remove(&k);
                }
            }
            for (k, text) in &problems {
                let e = h.entry(k.clone()).or_insert_with(|| json!({ "since": iso(), "sent": false }));
                e["text"] = json!(text);
                e["resolved"] = json!(false);
            }
            for (k, v) in h.iter() {
                if !v.b("sent") && (v.b("once") || minutes_since(&v.s("since")) >= HEALTH_PERSIST_MIN) {
                    send.push((k.clone(), v.s("text")));
                }
                if v.b("resolved") {
                    fixed.push(k.clone());
                }
            }
        });
        if self.quiet_now(cfg) {
            return; // alerts and "fixed" messages wait for the end of quiet hours, if they still matter
        }
        if !fixed.is_empty() {
            self.store.with(|s| {
                let h = obj_mut(notify(s), "health");
                for k in &fixed {
                    h.remove(k);
                }
            });
        }
        for (k, text) in send {
            self.deliver(&format!("⚠️ W1ssLock: {text}"), "health", None, 0);
            self.store.with(|s| {
                let h = obj_mut(notify(s), "health");
                if h.get(&k).map(|v| v.b("once")).unwrap_or(false) {
                    h.remove(&k);
                } else if let Some(v) = h.get_mut(&k) {
                    v["sent"] = json!(true);
                }
            });
        }
        if !fixed.is_empty() {
            let what: Vec<String> = fixed.iter().map(|k| health_label(k)).collect();
            self.deliver(&tr!("✅ W1ssLock снова в порядке: {what}", what = what.join(", ")), "health", None, 0);
        }
    }

    // ---------------------------------------------------------------- what to send
    fn quiet_now(&self, cfg: &Value) -> bool {
        let (from, to) = (cfg.i("notify_quiet_from"), cfg.i("notify_quiet_to"));
        if from >= 0 && to >= 0 && from != to {
            let h = Local::now().hour() as i64;
            return if from < to { h >= from && h < to } else { h >= from || h < to };
        }
        false
    }

    fn allowed_now(&self, cfg: &Value) -> bool {
        if self.quiet_now(cfg) {
            return false;
        }
        let sent = self.store.read(|s| {
            s.pointer("/notify/sent_times")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter(|t| minutes_since(t.as_str().unwrap_or("")) < 60.0).count())
                .unwrap_or(0)
        });
        (sent as i64) < cfg.i("notify_max_per_hour")
    }

    fn news_alerts(&self, cfg: &Value) {
        if !cfg.b("notify_news") {
            return;
        }
        let instant = cfg.i("notify_news_min_importance");
        let digest_min = cfg.i("notify_digest_min_importance").min(instant);
        let stories: Vec<Value> = self.store.read(|s| {
            let done: Vec<String> = s
                .pointer("/notify/stories")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
                .unwrap_or_default();
            s.get("stories")
                .and_then(|v| v.as_object())
                .map(|o| {
                    o.values()
                        .filter(|st| {
                            st.has("verified_at")
                                && minutes_since(&st.s("verified_at")) < 180.0
                                && !done.contains(&st.s("key"))
                                && st.i("importance") >= digest_min
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        });
        for st in stories {
            let mut sigs = st.arr("signals");
            sigs.sort_by(|a, b| b.f("confidence").partial_cmp(&a.f("confidence")).unwrap_or(std::cmp::Ordering::Equal));
            let sig: Vec<String> = sigs
                .iter()
                .take(4)
                .map(|g| {
                    format!(
                        "{} {} {}%",
                        g.s("ticker"),
                        tr!(if g.s("direction") == "long" { "▲ рост" } else { "▼ падение" }),
                        (g.f("confidence") * 100.0).round() as i64
                    )
                })
                .collect();
            let srcs: Vec<String> = st.arr("sources").iter().map(|x| x.as_str().unwrap_or("").to_string()).collect();
            if st.i("importance") >= instant && self.allowed_now(cfg) {
                let text = format!(
                    "{} {}\n{}\n\n{}\n{}\n{}",
                    if st.i("importance") >= 5 { "🚨" } else { "⚠️" },
                    tr!("Важная новость ({i}/5)", i = st.i("importance")),
                    story_summary(&st),
                    tr!("Проверка: {s} — {src}", s = tr!(&st.s("status_ru")), src = srcs.join(", ")),
                    if sig.is_empty() { tr!("Торгового сигнала нет.") } else { tr!("Сигнал: {s}", s = sig.join(", ")) },
                    st.s("url")
                );
                self.deliver(text.trim(), "news", None, 0);
            } else {
                let line = format!(
                    "• {} ({}{})",
                    story_summary(&st),
                    srcs.iter().take(2).cloned().collect::<Vec<_>>().join(", "),
                    if sig.is_empty() { String::new() } else { format!("; {}", sig.iter().take(2).cloned().collect::<Vec<_>>().join(", ")) }
                );
                self.queue("news", &line, st.i("importance"));
            }
            let key = st.s("key");
            self.store.with(|s| {
                let list = arr_mut(notify(s), "stories");
                list.push(json!(key));
                if list.len() > 500 {
                    let x = list.len() - 500;
                    list.drain(0..x);
                }
            });
        }
    }

    fn queue(&self, typ: &str, line: &str, importance: i64) {
        let item = json!({ "type": typ, "line": line, "importance": importance, "at": iso() });
        self.store.with(|s| {
            let q = arr_mut(notify(s), "pending");
            q.push(item);
            if q.len() > 100 {
                let x = q.len() - 100;
                q.drain(0..x);
            }
        });
    }

    fn trade_alerts(&self, cfg: &Value) {
        if !cfg.b("notify_trades") {
            return;
        }
        let key = |t: &Value| if t.has("id") { t.s("id") } else { format!("{}|{}|{}", t.s("closed_at"), t.s("ticker"), t.f("pnl_eur")) };
        let seen: Option<Vec<String>> = self.store.read(|s| {
            s.pointer("/notify/trades_seen").and_then(|v| v.as_array()).map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
        });
        let Some(seen) = seen else {
            // first run: don't send old trades
            self.store.with(|s| {
                let ids: Vec<Value> = s.arr("trades").iter().map(|t| json!(key(t))).collect();
                let start = ids.len().saturating_sub(2000);
                notify(s)["trades_seen"] = Value::Array(ids[start..].to_vec());
            });
            return;
        };
        let fresh: Vec<Value> = self.store.read(|s| s.arr("trades").into_iter().filter(|t| !seen.contains(&key(t))).collect());
        if fresh.is_empty() {
            return;
        }
        let new_ids: Vec<Value> = fresh.iter().map(|t| json!(key(t))).collect();
        self.store.with(|s| {
            let list = arr_mut(notify(s), "trades_seen");
            list.extend(new_ids);
            if list.len() > 2000 {
                let x = list.len() - 2000;
                list.drain(0..x);
            }
        });
        let fresh: Vec<Value> = fresh.into_iter().filter(|t| t.f("pnl_eur").abs() >= cfg.f("notify_trade_min_eur")).collect();
        if fresh.is_empty() {
            return;
        }
        let line = |t: &Value| {
            format!(
                "{} {} · {} {} · {} ({})\n   {}",
                if t.f("pnl_eur") >= 0.0 { "✅" } else { "❌" },
                eur(t.f("pnl_eur")),
                t.s("ticker"),
                tr!(if t.s("direction") == "long" { "рост" } else { "падение" }),
                tr!(&t.s("exit_reason")),
                tr!("{m} мин", m = t.f("minutes_held").round() as i64),
                t.s("headline").chars().take(90).collect::<String>()
            )
        };
        let (big, mut small): (Vec<Value>, Vec<Value>) = fresh.into_iter().partition(|t| t.f("pnl_eur").abs() >= cfg.f("notify_trade_instant_eur"));
        if !big.is_empty() && self.allowed_now(cfg) {
            let (pnl, n, _, _) = self.day_stats(Local::now());
            let text = format!(
                "{}\n{}\n\n{}",
                tr!("Виртуальные сделки закрыты:"),
                big.iter().map(line).collect::<Vec<_>>().join("\n"),
                tr!("За сегодня: {pnl} ({n} сделок)", pnl = eur(pnl), n = n)
            );
            self.deliver(&text, "trades", None, 0);
        } else {
            small.extend(big);
        }
        for t in small {
            self.queue("trade", &line(&t), 0);
        }
    }

    fn summaries(&self, cfg: &Value) {
        let n = Local::now();
        let nv = self.store.read(|s| s.get("notify").cloned().unwrap_or(json!({})));
        let today = n.format("%Y-%m-%d").to_string();
        let weekday = !matches!(n.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun);
        let pending = nv.arr("pending");
        let hour = n.hour() as i64;
        if cfg.b("notify_morning") && hour >= cfg.i("notify_morning_hour") && hour < cfg.i("notify_daily_hour") && nv.s("morning") != today {
            let t2 = today.clone();
            self.store.with(|s| notify(s)["morning"] = json!(t2));
            let (ypnl, yn, _, _) = self.day_stats(n - chrono::Duration::days(1));
            if !(pending.is_empty() && yn == 0) {
                let mut head = vec![tr!("🌅 Утренняя сводка")];
                if yn > 0 {
                    head.push(tr!("Вчера: {pnl} ({n} сделок)", pnl = eur(ypnl), n = yn));
                }
                head.extend(digest_sections(&pending));
                self.deliver(&head.join("\n"), "morning", None, 0);
                self.clear_pending(&pending);
            }
        }
        if cfg.b("notify_daily") && hour >= cfg.i("notify_daily_hour") && nv.s("daily") != today {
            let t2 = today.clone();
            self.store.with(|s| notify(s)["daily"] = json!(t2));
            if weekday || !pending.is_empty() {
                let mut parts = vec![self.daily_text(n)];
                let sections = digest_sections(&pending);
                if !sections.is_empty() {
                    parts.push(sections.join("\n"));
                }
                self.deliver(&parts.join("\n\n"), "daily", None, 0);
                self.clear_pending(&pending);
            }
        }
        let week = n.format("%G-W%V").to_string();
        if cfg.b("notify_weekly") && n.weekday() == chrono::Weekday::Sat && hour >= 10 && nv.s("weekly") != week {
            let w2 = week.clone();
            self.store.with(|s| notify(s)["weekly"] = json!(w2));
            let from = n - chrono::Duration::days(6);
            if !self.trades_between(from, n).is_empty() {
                self.deliver(&self.period_text(&tr!("Итог недели"), from, n), "weekly", None, 0);
            }
        }
        let month = n.format("%Y-%m").to_string();
        if cfg.b("notify_weekly") && n.day() == 1 && hour >= 10 && nv.s("monthly") != month {
            let m2 = month.clone();
            self.store.with(|s| notify(s)["monthly"] = json!(m2));
            let first_this = Local.with_ymd_and_hms(n.year(), n.month(), 1, 0, 0, 0).unwrap();
            let prev = first_this - chrono::Duration::days(1);
            let from = Local.with_ymd_and_hms(prev.year(), prev.month(), 1, 0, 0, 0).unwrap();
            let to = first_this - chrono::Duration::seconds(1);
            if !self.trades_between(from, to).is_empty() {
                self.deliver(&self.period_text(&tr!("Итог месяца ({m})", m = prev.format("%m.%Y")), from, to), "monthly", None, 0);
            }
        }
    }

    fn clear_pending(&self, sent: &[Value]) {
        let ids: Vec<String> = sent.iter().map(|p| format!("{}{}", p.s("at"), p.s("line"))).collect();
        self.store.with(|s| arr_mut(notify(s), "pending").retain(|p| !ids.contains(&format!("{}{}", p.s("at"), p.s("line")))));
    }

    fn trades_between(&self, from: chrono::DateTime<Local>, to: chrono::DateTime<Local>) -> Vec<Value> {
        let (f, t) = (from.with_timezone(&chrono::Utc), to.with_timezone(&chrono::Utc));
        self.store
            .read(|s| s.arr("trades").into_iter().filter(|x| parse_time(&x.s("closed_at")).map(|c| c >= f && c <= t).unwrap_or(false)).collect())
    }

    /// (pnl, n, wins, trades) for a local calendar day
    fn day_stats(&self, day: chrono::DateTime<Local>) -> (f64, usize, usize, Vec<Value>) {
        let start = Local.with_ymd_and_hms(day.year(), day.month(), day.day(), 0, 0, 0).unwrap();
        let ts = self.trades_between(start, start + chrono::Duration::seconds(86_399));
        (ts.iter().map(|t| t.f("pnl_eur")).sum(), ts.len(), ts.iter().filter(|t| t.f("pnl_eur") > 0.0).count(), ts)
    }

    fn daily_text(&self, n: chrono::DateTime<Local>) -> String {
        let cfg = self.store.config();
        let (pnl, cnt, wins, trades) = self.day_stats(n);
        let day0 = Local.with_ymd_and_hms(n.year(), n.month(), n.day(), 0, 0, 0).unwrap();
        let week_start = day0 - chrono::Duration::days(n.weekday().num_days_from_monday() as i64);
        let week: f64 = self.trades_between(week_start, n).iter().map(|t| t.f("pnl_eur")).sum();
        let month: f64 =
            self.trades_between(Local.with_ymd_and_hms(n.year(), n.month(), 1, 0, 0, 0).unwrap(), n).iter().map(|t| t.f("pnl_eur")).sum();
        let best = trades.iter().max_by(|a, b| a.f("pnl_eur").partial_cmp(&b.f("pnl_eur")).unwrap());
        let worst = trades.iter().min_by(|a, b| a.f("pnl_eur").partial_cmp(&b.f("pnl_eur")).unwrap());
        let bench = self.trader.benchmark_equity();
        let eq = self.trader.equity();
        let mut lines = vec![tr!("📊 Итог дня {d}: {pnl}", d = n.format("%d.%m.%Y"), pnl = eur(pnl))];
        lines.push(if cnt == 0 {
            tr!("Сделок не было.")
        } else {
            tr!("{n} сделок, прибыльных {w}%", n = cnt, w = (wins as f64 * 100.0 / cnt as f64).round() as i64)
        });
        if let (Some(b), Some(w)) = (best, worst) {
            if cnt > 1 {
                lines.push(tr!(
                    "Лучшая: {b} · худшая: {w}",
                    b = format!("{} {}", b.s("ticker"), eur(b.f("pnl_eur"))),
                    w = format!("{} {}", w.s("ticker"), eur(w.f("pnl_eur")))
                ));
            }
        }
        let target = cfg.f("monthly_target_eur");
        lines.push(tr!(
            "Неделя: {w} · Месяц: {m} ({p}% цели {t} €)",
            w = eur(week),
            m = eur(month),
            p = (month / target * 100.0).round() as i64,
            t = target as i64
        ));
        let cap = cfg.f("start_capital_eur");
        let mut acc = tr!("Счёт: {eq} € ({pct}%)", eq = fmt(eq, 0), pct = fmt_signed((eq / cap - 1.0) * 100.0, 2));
        if let Some(b) = bench {
            acc.push_str(&tr!(" · S&P 500 за то же время: {pct}%", pct = fmt_signed((b / cap - 1.0) * 100.0, 2)));
        }
        lines.push(acc);
        lines.push(tr!("Виртуальные деньги."));
        lines.join("\n")
    }

    fn period_text(&self, title: &str, from: chrono::DateTime<Local>, to: chrono::DateTime<Local>) -> String {
        let ts = self.trades_between(from, to);
        let pnl: f64 = ts.iter().map(|t| t.f("pnl_eur")).sum();
        let mut days: Vec<(String, f64)> = vec![];
        for t in &ts {
            let d = parse_time(&t.s("closed_at")).map(|x| x.with_timezone(&Local).format("%d.%m").to_string()).unwrap_or_default();
            match days.iter_mut().find(|(k, _)| *k == d) {
                Some(e) => e.1 += t.f("pnl_eur"),
                None => days.push((d, t.f("pnl_eur"))),
            }
        }
        let best = days.iter().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        let mut lines = vec![format!("📈 {title}: {}", eur(pnl))];
        lines.push(if ts.is_empty() {
            tr!("Сделок не было.")
        } else {
            tr!(
                "{n} сделок, прибыльных {w}%",
                n = ts.len(),
                w = (ts.iter().filter(|t| t.f("pnl_eur") > 0.0).count() as f64 * 100.0 / ts.len() as f64).round() as i64
            )
        });
        if let Some(b) = best {
            lines.push(tr!("Лучший день: {d} {pnl}", d = b.0, pnl = eur(b.1)));
        }
        lines.extend(reality_lines(&self.trader.shadow.reality_check(15)));
        lines.push(tr!("Подробности — вкладка «Статистика». Виртуальные деньги."));
        lines.join("\n")
    }
}

/// summary in the app's language; the original headline when there is no translation
pub fn story_summary(st: &Value) -> String {
    let k = if crate::i18n::language() == "en" { "summary_en" } else { "summary_ru" };
    for f in [k, "summary_orig", "headline"] {
        if st.has(f) && !st.s(f).is_empty() {
            return st.s(f);
        }
    }
    String::new()
}

fn digest_sections(pending: &[Value]) -> Vec<String> {
    let mut out = vec![];
    let mut news: Vec<&Value> = pending.iter().filter(|p| p.s("type") == "news").collect();
    news.sort_by_key(|p| -p.i("importance"));
    let trades: Vec<&Value> = pending.iter().filter(|p| p.s("type") == "trade").collect();
    if !news.is_empty() {
        out.push(format!("\n{}", tr!("📰 Новости ({n}):", n = news.len())));
        out.extend(news.iter().take(10).map(|p| p.s("line")));
        if news.len() > 10 {
            out.push(tr!("…и ещё {n}", n = news.len() - 10));
        }
    }
    if !trades.is_empty() {
        out.push(format!("\n{}", tr!("💼 Сделки ({n}):", n = trades.len())));
        out.extend(trades.iter().take(10).map(|p| p.s("line")));
        if trades.len() > 10 {
            out.push(tr!("…и ещё {n}", n = trades.len() - 10));
        }
    }
    out
}

pub fn eur(v: f64) -> String {
    let s = format!("{}{:.2} €", if v >= 0.0 { "+" } else { "−" }, v.abs());
    if crate::i18n::language() == "en" {
        s
    } else {
        s.replacen('.', ",", 1)
    }
}

// ---------------------------------------------------------------- channels
fn send_telegram(text: &str, cfg: &Value) -> String {
    let body = json!({ "chat_id": cfg.s("notify_telegram_chat"), "text": text, "disable_web_page_preview": true }).to_string();
    match http(
        "POST",
        &format!("https://api.telegram.org/bot{}/sendMessage", cfg.s("notify_telegram_token")),
        &[("Content-Type", "application/json".into())],
        Some(body),
        25,
    ) {
        Ok(r) if r.code == 200 => "ok".into(),
        Ok(r) => r.json().map(|j| j.s("description")).filter(|d| !d.is_empty()).unwrap_or(format!("HTTP {}", r.code)),
        Err(e) => e,
    }
}

fn send_whatsapp(text: &str, cfg: &Value) -> String {
    let q = format!("phone={}&text={}&apikey={}", enc(&cfg.s("notify_whatsapp_phone")), enc(text), enc(&cfg.s("notify_whatsapp_key")));
    match get(&format!("https://api.callmebot.com/whatsapp.php?{q}"), &[], 25) {
        Ok(r) => {
            let low = r.text.to_lowercase();
            if r.code == 200 && !(low.contains("error") || low.contains("invalid") || low.contains("not allowed")) {
                "ok".into()
            } else {
                // the reply could echo the request back: never let the key reach the log
                let key = cfg.s("notify_whatsapp_key");
                let text =
                    if key.is_empty() { clean(&r.text) } else { clean(&r.text).replace(&key, "••••").replace(&enc(&key), "••••") };
                format!("CallMeBot: {}", text.chars().take(120).collect::<String>())
            }
        }
        Err(e) => e,
    }
}

const IMESSAGE_SCRIPT: &str = "on run argv\n  tell application \"Messages\"\n    set svc to 1st account whose service type = iMessage\n    send (item 2 of argv) to participant (item 1 of argv) of svc\n  end tell\nend run";

fn send_imessage(text: &str, cfg: &Value) -> String {
    let child = std::process::Command::new("osascript")
        .args(["-e", IMESSAGE_SCRIPT, &cfg.s("notify_imessage_to"), text])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return format!("iMessage: {e}"),
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                if st.success() {
                    return "ok".into();
                }
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                let msg = err.trim().to_string();
                if msg.contains("-1743") || msg.to_lowercase().contains("not allowed") {
                    return format!(
                        "iMessage: {}",
                        tr!("macOS не разрешил управлять «Сообщениями»: Системные настройки → Конфиденциальность → Автоматизация")
                    );
                }
                return format!("iMessage: {}", msg.chars().take(160).collect::<String>());
            }
            Ok(None) if started.elapsed() > Duration::from_secs(30) => {
                let _ = child.kill();
                return tr!("iMessage: нет ответа от «Сообщений» (проверьте, что приложение настроено и разрешение выдано)");
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return format!("iMessage: {e}"),
        }
    }
}

/// The idea's main test in two lines: news versus a random entry, and how much moved before we got in.
fn reality_lines(r: &Value) -> Vec<String> {
    let pct = |v: f64| format!("{:+.2}%", v);
    let c = &r["control"];
    let mut out = vec![if c["diff"].i("n") < crate::shadow::MIN_SAMPLES {
        tr!("Проверка идеи: пока мало пар «новость / случайный вход» ({n}).", n = c["diff"].i("n"))
    } else {
        tr!(
            "Проверка идеи (15 мин, {n} новостей): новости {d} против случайного входа (интервал {lo} … {hi}).",
            n = c["diff"].i("n"),
            d = pct(c["diff"].f("mean")),
            lo = pct(c["diff"].f("lo")),
            hi = pct(c["diff"].f("hi"))
        )
    }];
    let t = &r["timing"];
    if t["before"].i("n") >= crate::shadow::MIN_SAMPLES {
        out.push(tr!(
            "До нашего входа цена уже прошла {b}, после входа — {a} (после комиссий).",
            b = pct(t["before"].f("mean")),
            a = pct(t["after"].f("mean"))
        ));
    }
    out
}

const HEALTH_PERSIST_MIN: f64 = 15.0;
const HEALTH_STALE_MIN: f64 = 30.0;

fn health_label(key: &str) -> String {
    match key {
        "news_stale" => tr!("новости"),
        "feeds" => tr!("ленты новостей"),
        "prices" => tr!("цены"),
        "analysis" => tr!("анализ новостей"),
        _ => key.to_string(),
    }
}

/// What the app can see is wrong with itself right now, as (key, message).
pub fn health_problems(s: &Value, cfg: &Value) -> Vec<(String, String)> {
    let mut out = vec![];
    let st = s.get("status").cloned().unwrap_or(Value::Null);
    let news_at = st["news"].s("at");
    if !news_at.is_empty() && minutes_since(&news_at) > HEALTH_STALE_MIN {
        out.push(("news_stale".to_string(), tr!("новости не обновлялись {m} мин", m = minutes_since(&news_at).round() as i64)));
    }
    if let Some(feeds) = st["news"]["feeds"].as_object() {
        let bad = feeds.values().filter(|v| v.as_str() != Some("ok")).count();
        if !feeds.is_empty() && bad * 2 > feeds.len() {
            out.push(("feeds".to_string(), tr!("больше половины лент новостей с ошибкой ({n} из {t})", n = bad, t = feeds.len())));
        }
    }
    if !cfg.s("finnhub_key").is_empty() && !cfg.b("demo_prices") && st["prices"].has("error") {
        out.push(("prices".to_string(), tr!("цены Finnhub не приходят: {e}", e = st["prices"].s("error"))));
    }
    let stuck = s.arr("news").iter().filter(|n| !n.has("analysis") && minutes_since(&n.s("fetched_at")) > HEALTH_STALE_MIN).count();
    if stuck >= 5 {
        out.push(("analysis".to_string(), tr!("анализ новостей стоит: {n} новостей ждут дольше 30 мин", n = stuck)));
    }
    out
}

#[cfg(test)]
mod health_tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn health_sees_stale_news_failing_feeds_prices_and_stuck_analysis() {
        let ago = |m: i64| iso_at(now() - chrono::Duration::minutes(m));
        let ok = json!({ "status": { "news": { "at": ago(2), "feeds": { "a": "ok", "b": "ok", "c": "ошибка: 500" } }, "prices": { "ok": true } },
                         "news": [{ "fetched_at": ago(60), "analysis": { "importance": 2 } }] });
        let cfg = json!({ "finnhub_key": "k" });
        assert!(health_problems(&ok, &cfg).is_empty(), "{:?}", health_problems(&ok, &cfg));
        let news: Vec<Value> = (0..5).map(|_| json!({ "fetched_at": ago(40), "analysis": null })).collect();
        let bad = json!({ "status": { "news": { "at": ago(50), "feeds": { "a": "ok", "b": "ошибка: x", "c": "ошибка: y" } }, "prices": { "error": "timeout" } },
                          "news": news });
        let keys: Vec<String> = health_problems(&bad, &cfg).into_iter().map(|p| p.0).collect();
        assert_eq!(keys, ["news_stale", "feeds", "prices", "analysis"]);
        assert!(health_problems(&bad, &json!({ "finnhub_key": "" })).iter().all(|p| p.0 != "prices"), "no key, no price alarm");
    }

    static SENT: Mutex<Vec<String>> = Mutex::new(Vec::new());
    fn fake(_ch: &str, text: &str) -> String {
        SENT.lock().unwrap().push(text.to_string());
        "ok".into()
    }

    #[test]
    fn health_alert_waits_out_quiet_hours_and_says_when_fixed() {
        let store = crate::store::temp_store("health");
        let h = Local::now().hour() as i64;
        let quiet = json!({ "notify_quiet_from": h, "notify_quiet_to": (h + 23) % 24 }); // quiet all day except the hour before now
        let loud = json!({ "notify_quiet_from": -1, "notify_quiet_to": -1 });
        store.update_config(
            json!({ "notify_imessage_to": "+380000000000", "notify_health": true, "finnhub_key": "k", "demo_prices": false }).as_object().unwrap(),
        );
        store.update_config(loud.as_object().unwrap());
        let market = Arc::new(crate::market::Market::new(store.clone()));
        let trader = Arc::new(Trader::new(store.clone(), market, Arc::new(crate::trader::Learner::new(store.clone()))));
        let n = Notifier::new(store.clone(), trader);
        *n.fake.lock().unwrap() = Some(fake);
        let sent = || SENT.lock().unwrap().clone();

        store.with(|s| {
            s["status"] = json!({ "prices": { "error": "timeout", "at": iso() } });
            s["unclean_start"] = json!(true);
        });
        n.health(&store.config());
        assert!(sent().iter().any(|t| t.contains("неожиданной остановки")), "restart reported at once: {:?}", sent());
        assert!(!sent().iter().any(|t| t.contains("Finnhub")), "a fresh problem waits 15 min first");
        store.with(|s| s["notify"]["health"]["prices"]["since"] = json!(iso_at(now() - chrono::Duration::minutes(20))));
        n.health(&store.config());
        n.health(&store.config());
        assert_eq!(sent().iter().filter(|t| t.contains("Finnhub")).count(), 1, "sent once");
        assert_eq!(sent().iter().filter(|t| t.contains("неожиданной остановки")).count(), 1, "restart reported once");

        store.update_config(quiet.as_object().unwrap());
        store.with(|s| s["status"]["prices"] = json!({ "ok": true, "at": iso() }));
        n.health(&store.config());
        assert!(!sent().iter().any(|t| t.contains("снова в порядке")), "nothing during quiet hours");
        store.update_config(loud.as_object().unwrap());
        n.health(&store.config());
        n.health(&store.config());
        assert_eq!(sent().iter().filter(|t| t.contains("снова в порядке")).count(), 1, "'fixed' sent once after quiet hours");
        assert!(store.read(|s| s["notify"]["health"].as_object().map(|o| o.is_empty()).unwrap_or(true)));
    }
}
