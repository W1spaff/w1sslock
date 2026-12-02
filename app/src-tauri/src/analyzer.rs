//! News analysis: credibility + market-impact signals.
//! Stage 1 (instant): keyword rules for every new item. Stage 2 (AI): better summaries in both languages,
//! importance, credibility — one report per event, prioritised (what the reader looks at, official/important, newest).
use crate::llm;
use crate::store::Store;
use crate::tr;
use crate::trader::Learner;
use crate::util::*;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

pub static UNIVERSE: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(include_str!("../assets/universe.json")).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
});

pub const EVENT_TYPES: &[&str] = &[
    "armed_conflict",
    "peace_ceasefire",
    "natural_disaster",
    "energy_supply",
    "central_bank",
    "inflation_jobs_data",
    "trade_tariffs",
    "sanctions",
    "health_outbreak",
    "company_earnings",
    "company_news",
    "regulation_legal",
    "technology_ai",
    "crypto",
    "politics_elections",
    "other",
];
pub const CONTENT_TYPES: &[&str] = &[
    "official_statement",
    "confirmed_fact",
    "developing_report",
    "opinion",
    "analysis",
    "rumor_unconfirmed",
    "speculation",
    "old_news",
    "not_market_related",
];
pub const TOPICS: &[&str] =
    &["world", "politics", "ukraine", "economy", "markets", "business", "technology", "energy", "crypto", "science_health", "other"];
const BATCH: usize = 15;

fn re(s: &str) -> Regex {
    Regex::new(&format!("(?i){s}")).unwrap()
}

static SPECULATIVE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\b(could|may|might|reportedly|rumou?r|sources say|people familiar|considering|weighs|eyes|expected to|plans? to|set to)\b")
});
static OPINION: LazyLock<Regex> = LazyLock::new(|| re(r"\b(opinion|column|analysis|explainer|why |how |what .* means|lessons|the case for|review:)"));
static EXPLAINER: LazyLock<Regex> = LazyLock::new(|| re(r"\A\W*(how|why|what|when|where|who|is|are|can|could|should|will|would|does|do)\b"));
static POSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\b(beats|tops (estimates|expectations|forecasts)|record (profit|revenue|sales|quarter)|soars|surges|jumps|raises (guidance|forecast|outlook)|upgraded?|wins (contract|order|approval)|fda approv\w*|buyback)\b",
    )
});
static NEGATIVE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\b(misses|plunges|tumbles|slumps|sinks|warns (of )?(lower|weak|slow)\w*|profit warning|cuts (guidance|forecast|outlook)|downgraded?|recalls?|probe|investigation|lawsuit|sued|fined|grounded|halts production|delays)\b",
    )
});
static CJK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}]").unwrap());
static CYR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Cyrillic}").unwrap());
static OFFICIAL_NOTE: LazyLock<Regex> = LazyLock::new(|| re(r"официальн|official"));

type Rule = (Regex, &'static str, Vec<(&'static str, &'static str)>);
static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let r = |p: &str, ev: &'static str, s: &[(&'static str, &'static str)]| (re(p), ev, s.to_vec());
    vec![
        r(
            r"\b(invasion|invades|missile strike|airstrikes?|declares war|military offensive|troops (enter|cross)|attack on)\b",
            "armed_conflict",
            &[("ITA", "long"), ("LMT", "long"), ("GLD", "long"), ("XLE", "long"), ("JETS", "short")],
        ),
        r(r"\b(ceasefire|peace (deal|agreement|talks succeed)|truce)\b", "peace_ceasefire", &[("JETS", "long"), ("ITA", "short"), ("GLD", "short")]),
        r(
            r"\b(earthquake|hurricane|typhoon|flooding|wildfires?|tsunami)\b",
            "natural_disaster",
            &[("VMC", "long"), ("MLM", "long"), ("CAT", "long")],
        ),
        r(
            r"\b(opec\+?|oil output|crude)\b.*\b(cuts?|curbs?|slashes|disruption|halts?)\b",
            "energy_supply",
            &[("USO", "long"), ("XLE", "long"), ("JETS", "short")],
        ),
        r(r"\b(opec\+?|oil output|crude)\b.*\b(raises?|boosts?|increases?|ramps up)\b", "energy_supply", &[("USO", "short"), ("XLE", "short")]),
        r(r"\b(cuts? (interest )?rates?|rate cut)\b", "central_bank", &[("QQQ", "long"), ("TLT", "long"), ("IWM", "long")]),
        r(r"\b(raises? (interest )?rates?|rate hike|hikes rates)\b", "central_bank", &[("QQQ", "short"), ("TLT", "short")]),
        r(
            r"\b(inflation|cpi)\b.*\b(hotter|jumps|accelerates|surges|higher than expected)\b",
            "inflation_jobs_data",
            &[("TLT", "short"), ("QQQ", "short")],
        ),
        r(r"\b(inflation|cpi)\b.*\b(cools|eases|slows|lower than expected)\b", "inflation_jobs_data", &[("TLT", "long"), ("QQQ", "long")]),
        r(r"\b(tariffs?)\b.*\b(china|chinese)\b|\b(china|chinese)\b.*\btariffs?\b", "trade_tariffs", &[("FXI", "short")]),
        r(r"\b(outbreak|pandemic|new variant)\b", "health_outbreak", &[("MRNA", "long"), ("CCL", "short"), ("JETS", "short")]),
        r(r"\bsanctions?\b.*\b(oil|crude|energy|gas)\b|\b(oil|crude|energy)\b.*\bsanctions?\b", "sanctions", &[("USO", "long"), ("XLE", "long")]),
        r(
            r"\b(payrolls?|jobs report|nonfarm|unemployment rate)\b.*\b(beats?|tops|surges?|stronger|jumps?|falls to|drops to)\b",
            "inflation_jobs_data",
            &[("TLT", "short"), ("XLF", "long")],
        ),
        r(
            r"\b(payrolls?|jobs report|nonfarm|unemployment rate)\b.*\b(miss(es)?|weaker|slows|rises to|jumps to|disappoint)",
            "inflation_jobs_data",
            &[("TLT", "long"), ("IWM", "short")],
        ),
        r(
            r"\b(china|beijing|pboc)\b.*\b(stimulus|cuts? rates?|rate cut|easing|support package)\b",
            "central_bank",
            &[("FXI", "long"), ("EEM", "long")],
        ),
        r(r"\bbanks?\b.*\b(collapse|run on|failure|fails|insolvent|bailout)\b", "other", &[("XLF", "short"), ("GLD", "long")]),
        r(
            r"\b(export (controls?|curbs?|ban|restrictions?))\b.*\b(chips?|semiconductors?|nvidia|ai)\b|\b(chips?|semiconductors?)\b.*\bexport (controls?|curbs?|ban)",
            "trade_tariffs",
            &[("NVDA", "short"), ("AMD", "short")],
        ),
        r(r"\b(wheat|grain|corn)\b.*\b(export ban|blockade|drought|crop failure)\b", "energy_supply", &[("WEAT", "long"), ("DBA", "long")]),
        r(r"\b(gas pipeline|lng|natural gas)\b.*\b(explosion|halt(ed|s)?|outage|shut(s| down)?|attack)\b", "energy_supply", &[("UNG", "long")]),
        r(
            r"\b(bitcoin|crypto|ether(eum)?)\b.*\b(etf (approval|approved|inflows)|record high|all-time high|legal tender|strategic reserve)\b",
            "crypto",
            &[("BINANCE:BTCUSDT", "long"), ("COIN", "long")],
        ),
        r(
            r"\b(bitcoin|crypto|exchange|ether(eum)?|defi)\b.*\b(hack(ed)?|exploit(ed)?|ban(s|ned)?|crackdown|collapse|insolven\w*)\b",
            "crypto",
            &[("BINANCE:BTCUSDT", "short"), ("BINANCE:ETHUSDT", "short")],
        ),
        r(
            r"\b(sec|regulators?)\b.*\b(sues|charges|lawsuit)\b.*\b(crypto|exchange|coinbase|binance)\b",
            "regulation_legal",
            &[("COIN", "short"), ("BINANCE:BTCUSDT", "short")],
        ),
    ]
});

static COMPANIES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"\bnvidia\b", "NVDA"),
        (r"\bapple\b", "AAPL"),
        (r"\bmicrosoft\b", "MSFT"),
        (r"\bamazon\b", "AMZN"),
        (r"\b(alphabet|google)\b", "GOOGL"),
        (r"\bmeta\b", "META"),
        (r"\btesla\b", "TSLA"),
        (r"\bboeing\b", "BA"),
        (r"\bintel\b", "INTC"),
        (r"\bamd\b", "AMD"),
        (r"\bexxon\b", "XOM"),
        (r"\bchevron\b", "CVX"),
        (r"\bjpmorgan\b", "JPM"),
        (r"\bgoldman\b", "GS"),
        (r"\bpfizer\b", "PFE"),
        (r"\bmoderna\b", "MRNA"),
        (r"\b(eli )?lilly\b", "LLY"),
        (r"\bwalmart\b", "WMT"),
        (r"\bcoinbase\b", "COIN"),
        (r"\bdelta air\b", "DAL"),
        (r"\blockheed\b", "LMT"),
        (r"\b(raytheon|rtx)\b", "RTX"),
        (r"\bnorthrop\b", "NOC"),
        (r"\bgeneral dynamics\b", "GD"),
        (r"\bcaterpillar\b", "CAT"),
        (r"\b(tsmc|taiwan semiconductor)\b", "TSM"),
        (r"\bcarnival\b", "CCL"),
        (r"\bvulcan materials\b", "VMC"),
        (r"\bmartin marietta\b", "MLM"),
    ]
    .iter()
    .map(|(p, t)| (re(p), *t))
    .collect()
});

/// Without AI: the title, plus the first sentence of the description when it adds something.
pub fn short_summary(n: &Value) -> String {
    let summary = n.s("summary");
    let mut first = String::new();
    let chars: Vec<char> = summary.chars().collect();
    let mut end = chars.len();
    for i in 0..chars.len().saturating_sub(1) {
        if matches!(chars[i], '.' | '!' | '?') && chars[i + 1].is_whitespace() {
            end = i + 1;
            break;
        }
    }
    if !chars.is_empty() {
        first = chars[..end].iter().collect::<String>().trim().to_string();
    }
    let title = n.s("title");
    if first.chars().count() < 25 || jaccard(&tokens(&first), &tokens(&title)) > 0.6 {
        first.clear();
    }
    let t = match title.chars().last() {
        Some(c) if matches!(c, '.' | '!' | '?') => format!("{}.", &title[..title.len() - c.len_utf8()]),
        _ => format!("{title}."),
    };
    let first: String = first.chars().take(220).collect();
    [t, first].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn rule_analysis(n: &Value) -> Value {
    let title = n.s("title");
    let text = format!("{}. {}", title, n.s("summary"));
    let content_type = if n.i("tier") == 1 {
        "official_statement"
    } else if OPINION.is_match(&title) {
        "analysis"
    } else if SPECULATIVE.is_match(&text) {
        "rumor_unconfirmed"
    } else {
        "developing_report"
    };
    let mut event = "other";
    let mut signals: Vec<Value> = vec![];
    // questions and explainers describe, they are not events
    let explainer = EXPLAINER.is_match(&title) || content_type == "analysis";
    if !explainer {
        for (r, ev, sigs) in RULES.iter() {
            if r.is_match(&text) {
                event = ev;
                signals = sigs
                    .iter()
                    .map(|(t, d)| json!({ "ticker": t, "direction": d, "confidence": 0.6, "reason_ru": tr!("Правило: {ev}", ev = ev) }))
                    .collect();
                break;
            }
        }
        if signals.is_empty() {
            for (r, t) in COMPANIES.iter() {
                if !r.is_match(&title) {
                    continue;
                }
                if POSITIVE.is_match(&title) {
                    event = "company_earnings";
                    signals = vec![
                        json!({ "ticker": t, "direction": "long", "confidence": 0.6, "reason_ru": tr!("Правило: сильные результаты компании") }),
                    ];
                } else if NEGATIVE.is_match(&title) {
                    event = "company_news";
                    signals = vec![
                        json!({ "ticker": t, "direction": "short", "confidence": 0.6, "reason_ru": tr!("Правило: негативная новость компании") }),
                    ];
                }
                if !signals.is_empty() {
                    break;
                }
            }
        }
    }
    let cred = match content_type {
        "official_statement" => 0.9,
        "developing_report" => 0.65,
        "analysis" => 0.5,
        _ => 0.35,
    };
    let importance = if signals.is_empty() {
        2
    } else if ["armed_conflict", "central_bank", "energy_supply"].contains(&event) {
        4
    } else {
        3
    };
    json!({
        "summary_ru": null, "summary_en": null, "summary_orig": short_summary(n),
        "topic": if n.s("topic").is_empty() { "other".to_string() } else { n.s("topic") },
        "event_type": event, "content_type": content_type, "credibility": cred,
        "credibility_notes_ru": if content_type == "rumor_unconfirmed" { tr!("Неподтверждённые/предположительные формулировки") } else { String::new() },
        "importance": importance, "story_key": null, "story_description": title, "signals": signals, "engine": "rules"
    })
}

const SYSTEM_PROMPT: &str = "You are the news desk of a private research tool that paper-trades (virtual money only) on news.
For every news item you receive, decide two things.

1. CREDIBILITY. Be skeptical. Classify content_type:
   official_statement (press release from the institution itself), confirmed_fact (reported as fact
   with named sources), developing_report (early/partial report), opinion, analysis (explainer,
   column, outlook piece), rumor_unconfirmed (\"people familiar\", \"reportedly\", unnamed sources),
   speculation (\"could\", \"may\", forecasts), old_news (re-hash of already known events),
   not_market_related. Give credibility 0..1 and short notes in Russian explaining any red flags
   (anonymous sourcing, sensational wording, contradicts earlier reports, single unnamed source...).
   Never invent facts that are not in the item.

2. MARKET IMPACT for the next 15-60 minutes. Only propose signals when the item reports a NEW,
   SURPRISING, material event. Routine news, opinions, explainers and things markets already know
   get no signals. Remember that markets price obvious news in seconds, so prefer instruments with
   a direct, first-order link to the event. Use only tickers from the provided universe. Confidence
   0..1 must reflect real uncertainty; most items deserve none or low confidence.

3. IMPORTANCE 1..5 for a private investor who gets a phone alert only for importance >= 4:
   1 = noise, 2 = routine, 3 = notable, 4 = important market-moving event (surprise central bank
   decision, major company shock, escalation of a war, big sanctions), 5 = exceptional (war
   outbreak, market crash, emergency rate move). Be strict: most items are 1-3. Daily routine reports
   of an ongoing war (casualty counts, single strikes, damaged buildings) are 2-3, not 4.

4. FEED: topic (one of the allowed values); summary_ru = two short sentences in Russian that say what
   happened and why it matters, for a news feed; summary_en = the same two sentences in English.

Also group items about the same real-world event: reuse an existing story_key from the list of
recent stories when it is the same event, otherwise create a new short lowercase key (e.g.
\"fed-holds-rates-dec-2026\") and a one-line English story_description.

You also receive the historical results of past virtual trades by rule (event_type + ticker +
direction). Learn from them: avoid rules with poor results unless the new event is clearly
different, and say so in reason_ru.
";

const LOCAL_PROMPT: &str = "You are a careful news editor. For every news item return:
- summary_ru: two short sentences IN RUSSIAN that say what happened and why it matters (no facts that are not in the item);
- summary_en: the same two sentences IN ENGLISH;
- topic: the best topic from the allowed list;
- content_type: official_statement only for a press release by the institution itself; confirmed_fact for
  news reported as fact; developing_report for early or partial reports; opinion; analysis (explainers,
  columns); rumor_unconfirmed (\"reportedly\", unnamed sources); speculation (forecasts, \"could\", \"may\");
  old_news; not_market_related;
- credibility 0..1: lower it for anonymous sources, sensational wording or speculation. A newsroom report
  is not an official statement;
- importance 1..5: 1 noise, 2 routine, 3 notable, 4 important for markets or the world (surprise central bank
  decision, big sanctions, major escalation, major company shock), 5 exceptional (war outbreak, market crash).
  Most items are 2-3. Daily routine reports of an ongoing war (losses, single strikes, damage) are 2-3.
";

fn schema(local: bool) -> Value {
    let signal = json!({
        "type": "object",
        "properties": { "ticker": { "type": "string", "enum": UNIVERSE.keys().collect::<Vec<_>>() }, "direction": { "type": "string", "enum": ["long", "short"] },
                        "confidence": { "type": "number" }, "reason_ru": { "type": "string" } },
        "required": ["ticker", "direction", "confidence", "reason_ru"], "additionalProperties": false
    });
    let mut item = json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" }, "summary_ru": { "type": "string" }, "summary_en": { "type": "string" },
            "event_type": { "type": "string", "enum": EVENT_TYPES }, "content_type": { "type": "string", "enum": CONTENT_TYPES },
            "credibility": { "type": "number" }, "credibility_notes_ru": { "type": "string" }, "importance": { "type": "integer", "enum": [1, 2, 3, 4, 5] },
            "topic": { "type": "string", "enum": TOPICS }, "story_key": { "type": "string" }, "story_description": { "type": "string" },
            "signals": { "type": "array", "items": signal }
        },
        "required": ["id", "summary_ru", "summary_en", "event_type", "content_type", "credibility", "credibility_notes_ru", "importance", "topic",
                     "story_key", "story_description", "signals"],
        "additionalProperties": false
    });
    if local {
        let slim = ["signals", "story_key", "story_description", "credibility_notes_ru", "event_type"];
        for f in slim {
            item["properties"].as_object_mut().unwrap().remove(f);
        }
        let req: Vec<Value> = item["required"].as_array().unwrap().iter().filter(|r| !slim.contains(&r.as_str().unwrap_or(""))).cloned().collect();
        item["required"] = Value::Array(req);
    }
    json!({ "type": "object", "properties": { "items": { "type": "array", "items": item } }, "required": ["items"], "additionalProperties": false })
}

pub struct Analyzer {
    store: Arc<Store>,
    learner: Arc<Learner>,
    /// batch size limit after a cut-off answer; grows back by one per answer that fits
    cap: AtomicUsize,
}

impl Analyzer {
    pub fn new(store: Arc<Store>, learner: Arc<Learner>) -> Self {
        Analyzer { store, learner, cap: AtomicUsize::new(BATCH) }
    }

    /// Stage 1: every new item gets the keyword analysis at once; fresh ones queue for the AI.
    pub fn quick_pass(&self) -> usize {
        let ai = llm::engine(&self.store) != "rules";
        self.store.with(|s| {
            let mut done = 0;
            for n in arr_mut(s, "news").iter_mut() {
                if n.has("analysis") {
                    continue;
                }
                let age = minutes_since(&n.s("published_at"));
                let mut a = rule_analysis(n);
                if age > 360.0 {
                    a["content_type"] = json!("old_news");
                }
                a["ai_pending"] = json!(ai && age <= 360.0);
                n["analysis"] = a;
                done += 1;
            }
            done
        })
    }

    /// Stage 2: one AI batch. Returns how many items got an AI analysis.
    pub fn ai_pass(&self) -> usize {
        if llm::engine(&self.store) == "rules" || !llm::available(&self.store) {
            return 0;
        }
        let size = (if llm::is_local(&self.store) { 8 } else { BATCH }).min(self.cap.load(Ordering::Relaxed)).max(1);
        let batch: Vec<Value> = self.store.with(|s| {
            let news = arr_mut(s, "news");
            let with_ai: HashSet<String> =
                news.iter().filter(|n| n.has("story") && n.has("analysis") && n["analysis"].s("engine") != "rules").map(|n| n.s("story")).collect();
            for n in news.iter_mut() {
                let Some(a) = n.get("analysis") else { continue };
                if !a.b("ai_pending") {
                    continue;
                }
                let max_age = if a.has("ai_priority") { 48.0 * 60.0 } else { 360.0 };
                let too_old = minutes_since(&n.s("published_at")) > max_age || a.i("ai_tries") >= 2;
                let same = n.has("story") && with_ai.contains(&n.s("story"));
                if too_old {
                    n["analysis"]["ai_pending"] = json!(false);
                } else if same {
                    n["analysis"]["ai_pending"] = json!(false);
                    n["analysis"]["ai_skip"] = json!("same_story");
                }
            }
            let mut pending: Vec<&Value> = news.iter().filter(|n| n.get("analysis").map(|a| a.b("ai_pending")).unwrap_or(false)).collect();
            pending.sort_by_key(|n| {
                let a = &n["analysis"];
                let when = if a.has("ai_priority") { a.s("ai_priority") } else { n.s("published_at") };
                (
                    if a.has("ai_priority") { 0 } else { 1 },
                    if n.i("tier") == 1 || a.i("importance") >= 4 { 0 } else { 1 },
                    -(parse_time(&when).map(|t| t.timestamp()).unwrap_or(0)),
                )
            });
            let mut seen = HashSet::new();
            pending
                .into_iter()
                .filter(|n| {
                    let k = if n.has("story") { n.s("story") } else { n.s("id") };
                    seen.insert(k)
                })
                .take(size)
                .cloned()
                .collect()
        });
        if batch.is_empty() {
            return 0;
        }
        let results = match self.ai_analysis(&batch) {
            Ok(r) => {
                // grow only when a batch at the limit fitted: a smaller batch says nothing about a larger one
                if batch.len() >= self.cap.load(Ordering::Relaxed) {
                    self.cap.store((batch.len() + 1).min(BATCH), Ordering::Relaxed);
                }
                r
            }
            Err(e) => {
                log(tr!("Ошибка анализа ИИ — {e}. Использую правила.", e = e));
                self.store.status("claude", json!({ "error": e }));
                // an answer cut off mid-JSON means the batch was too long for one reply: try each half once
                let mut r = HashMap::new();
                if batch.len() > 1 && e.contains("EOF while parsing") {
                    self.cap.store(batch.len().div_ceil(2), Ordering::Relaxed); // later batches start at the size that fits
                    for half in batch.chunks(batch.len().div_ceil(2)) {
                        match self.ai_analysis(half) {
                            Ok(x) => r.extend(x),
                            Err(e) => log(tr!("Ошибка анализа ИИ — {e}. Использую правила.", e = e)),
                        }
                    }
                }
                r
            }
        };
        let ids: HashSet<String> = batch.iter().map(|n| n.s("id")).collect();
        let count = results.len();
        self.store.with(|s| {
            for n in arr_mut(s, "news").iter_mut() {
                if !ids.contains(&n.s("id")) || !n.has("analysis") {
                    continue;
                }
                if let Some(r) = results.get(&n.s("id")) {
                    let mut a = r.clone();
                    a["ai_pending"] = json!(false);
                    a["ai_at"] = json!(iso());
                    n["analysis"] = a;
                } else {
                    let tries = n["analysis"].i("ai_tries") + 1;
                    n["analysis"]["ai_tries"] = json!(tries);
                }
            }
        });
        count
    }

    /// The feed asks for these (visible, untranslated) items to be done first.
    pub fn prioritize(&self, ids: &[String]) -> usize {
        let ids: Vec<&String> = ids.iter().take(60).collect();
        if ids.is_empty() || llm::engine(&self.store) == "rules" {
            return 0;
        }
        self.store.with(|s| {
            let mut n_done = 0;
            for n in arr_mut(s, "news").iter_mut() {
                let id = n.s("id");
                let Some(a) = n.get_mut("analysis").and_then(|a| a.as_object_mut()) else { continue };
                if !ids.iter().any(|x| **x == id)
                    || a.get("engine").and_then(|v| v.as_str()) != Some("rules")
                    || a.get("ai_priority").map(truthy).unwrap_or(false)
                {
                    continue;
                }
                a.insert("ai_pending".into(), json!(true));
                a.insert("ai_priority".into(), json!(iso()));
                a.insert("ai_tries".into(), json!(0));
                a.remove("ai_skip");
                n_done += 1;
            }
            n_done
        })
    }

    pub fn run_once(&self) -> usize {
        self.quick_pass() + self.ai_pass()
    }

    fn ai_analysis(&self, items: &[Value]) -> Result<HashMap<String, Value>, String> {
        let stories: Vec<String> = self.store.read(|s| {
            let list: Vec<String> = s
                .get("stories")
                .and_then(|v| v.as_object())
                .map(|o| {
                    o.values()
                        .filter(|st| minutes_since(&st.s("first_seen")) < 240.0)
                        .map(|st| format!("{}: {}", st.s("key"), st.s("description")))
                        .collect()
                })
                .unwrap_or_default();
            list.iter().skip(list.len().saturating_sub(60)).cloned().collect()
        });
        let local = llm::is_local(&self.store);
        let universe = UNIVERSE.iter().map(|(t, d)| format!("{t} ({})", d.as_str().unwrap_or(""))).collect::<Vec<_>>().join(", ");
        let payload: Vec<Value> = items
            .iter()
            .map(|n| {
                json!({ "id": n.s("id"), "source": n.s("source"), "source_type": if n.i("tier") == 1 { "official" } else { "newsroom" },
                        "published_at": n.s("published_at"), "title": n.s("title"), "summary": n.s("summary").chars().take(400).collect::<String>() })
            })
            .collect();
        let lang = if crate::i18n::language() == "en" { "English" } else { "Russian" };
        let user = if local {
            format!(
                "Allowed topics: {}\n\nWrite summary_ru in Russian and summary_en in English (never in Chinese).\n\nNews items:\n{}",
                TOPICS.join(", "),
                Value::Array(payload)
            )
        } else {
            format!(
                "Instrument universe: {universe}\n\nRecent stories (reuse key if same event):\n{}\n\nResults of past virtual trades by rule:\n{}\n\nCurrent time (UTC): {}\n\nWrite summary_ru in Russian, summary_en in English, credibility_notes_ru and reason_ru in {lang}.\n\nNews items:\n{}",
                if stories.is_empty() { "(none)".to_string() } else { stories.join("\n") },
                self.learner.summary_for_prompt(),
                iso(),
                serde_json::to_string_pretty(&payload).unwrap_or_default()
            )
        };
        let sch = schema(local);
        let text = llm::ask(&self.store, if local { LOCAL_PROMPT } else { SYSTEM_PROMPT }, &user, Some(&sch), "medium", 16000)?;
        let parsed: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let by_id: HashMap<String, &Value> = items.iter().map(|n| (n.s("id"), n)).collect();
        let engine = llm::engine(&self.store);
        let mut out = HashMap::new();
        for a0 in parsed.arr("items") {
            let Some(n) = by_id.get(&a0.s("id")) else { continue };
            let mut a = a0.clone();
            a["credibility"] = fnum(a.f("credibility").clamp(0.0, 1.0));
            if !TOPICS.contains(&a.s("topic").as_str()) {
                a["topic"] = json!(if n.s("topic").is_empty() { "other".to_string() } else { n.s("topic") });
            }
            if local {
                // guard rails for a small model
                if a.s("content_type") == "official_statement" && n.i("tier") != 1 {
                    a["content_type"] = json!("confirmed_fact");
                }
                let cap = if n.i("tier") == 1 { 0.95 } else { 0.85 };
                a["credibility"] = fnum(a.f("credibility").min(cap));
                for f in ["summary_ru", "summary_en"] {
                    let v = a.s(f);
                    if CJK.is_match(&v) || v.trim().is_empty() {
                        a[f] = Value::Null;
                    }
                }
                if a.has("summary_ru") && !CYR.is_match(&a.s("summary_ru")) {
                    a["summary_ru"] = Value::Null;
                }
                if a.has("summary_en") && CYR.is_match(&a.s("summary_en")) {
                    a["summary_en"] = Value::Null;
                }
                a["summary_orig"] = json!(short_summary(n));
                a["story_key"] = Value::Null;
                let rules = rule_analysis(n);
                a["signals"] = rules["signals"].clone();
                a["event_type"] = rules["event_type"].clone();
                a["credibility_notes_ru"] = json!("");
                let imp = a.i("importance");
                if rules.arr("signals").is_empty() && imp >= 4 && a.s("content_type") != "official_statement" && imp < 5 {
                    a["importance"] = json!(imp.min(3));
                }
            } else {
                let sigs: Vec<Value> = a
                    .arr("signals")
                    .into_iter()
                    .map(|mut sg| {
                        sg["confidence"] = fnum(sg.f("confidence").clamp(0.0, 1.0));
                        sg
                    })
                    .collect();
                a["signals"] = Value::Array(sigs);
            }
            if !a.has("summary_orig") {
                a["summary_orig"] = json!(short_summary(n));
            }
            a["engine"] = json!(engine);
            out.insert(a.s("id"), a);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_off_answer_is_retried_in_halves() {
        // the fake model runs out of room when asked about more than 2 items at once
        fn fake(_: &str, user: &str) -> Result<String, String> {
            let ids: Vec<&str> = user.split("\"id\": \"").skip(1).map(|r| r.split('"').next().unwrap_or("")).collect();
            if ids.len() > 2 {
                return Ok("{\"items\": [{\"id\": \"n0\", \"summary_en\": \"cut".into());
            }
            Ok(json!({ "items": ids.iter().map(|i| json!({ "id": i, "importance": 3, "signals": [] })).collect::<Vec<_>>() }).to_string())
        }
        let store = crate::store::temp_store("ai-halves");
        let mut cfg = Map::new();
        cfg.insert("ai_engine".into(), json!("claude"));
        store.update_config(&cfg);
        store.with(|s| {
            s["news"] = json!((0..4)
                .map(|i| json!({ "id": format!("n{i}"), "title": format!("Item {i}"), "published_at": iso(),
                                 "analysis": { "engine": "rules", "ai_pending": true } }))
                .collect::<Vec<_>>())
        });
        crate::llm::set_fake(Some(fake));
        let analyzer = Analyzer::new(store.clone(), Arc::new(crate::trader::Learner::new(store.clone())));
        let done = analyzer.ai_pass();
        crate::llm::set_fake(None);
        assert_eq!(done, 4, "both halves of 2 fit");
        assert_eq!(analyzer.cap.load(Ordering::Relaxed), 2, "the next batch starts at the size that fit");
        assert!(store.read(|s| s.arr("news").iter().all(|n| n["analysis"].s("engine") == "claude")));
    }
    fn ra(t: &str) -> Value {
        rule_analysis(&json!({ "title": t, "summary": "", "tier": 2 }))
    }
    fn sig(v: &Value) -> Vec<(String, String)> {
        v.arr("signals").iter().map(|g| (g.s("ticker"), g.s("direction"))).collect()
    }
    #[test]
    fn rules_like_ruby() {
        assert!(ra("How crypto scams exploit trust and where exchanges can step in").arr("signals").is_empty());
        assert_eq!(sig(&ra("Nvidia tops estimates as data center sales soar")), vec![("NVDA".into(), "long".into())]);
        assert!(ra("Nvidia CEO warns US must keep AI lead").arr("signals").is_empty());
        let c = ra("Crypto exchange hacked, $300 million in ether stolen");
        assert_eq!(c.s("event_type"), "crypto");
        assert!(sig(&c).contains(&("BINANCE:BTCUSDT".into(), "short".into())));
        assert!(sig(&ra("EU agrees new sanctions on Russian oil exports")).iter().any(|(t, _)| t == "USO"));
        assert!(sig(&ra("US payrolls miss forecasts as hiring slows")).contains(&("TLT".into(), "long".into())));
        assert_eq!(ra("Troops cross border in military offensive").i("importance"), 4);
        assert_eq!(ra("Fed may cut rates, people familiar say").s("content_type"), "rumor_unconfirmed");
    }
    #[test]
    fn summary() {
        let s = short_summary(&json!({ "title": "Oil jumps", "summary": "Prices rose sharply after the OPEC meeting ended. More text here." }));
        assert_eq!(s, "Oil jumps. Prices rose sharply after the OPEC meeting ended.");
        assert_eq!(short_summary(&json!({ "title": "Done!", "summary": "" })), "Done.");
    }
}
