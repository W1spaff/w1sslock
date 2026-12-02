//! Research reader: keeps reading free, reputable trading research; the local AI turns each
//! article into a one-sentence finding, the strength of evidence and which of the app's questions it is about.
//! Findings never become trading rules directly — questions are answered by the app's own shadow tests.
//! Copyrighted books are not downloaded; only freely published articles are read.
use crate::llm;
use crate::news::cap;
use crate::store::Store;
use crate::tr;
use crate::util::*;
use regex::Regex;
use serde_json::{json, Value};
use std::sync::{Arc, LazyLock, Mutex};

pub const SOURCES: &[(&str, &str)] = &[
    ("Alpha Architect", "https://alphaarchitect.com/feed/"),
    ("Quantpedia", "https://quantpedia.com/feed/"),
    ("CXO Advisory", "https://www.cxoadvisory.com/feed/"),
    ("Federal Reserve (FEDS Notes)", "https://www.federalreserve.gov/feeds/feds_notes.xml"),
    ("ECB working papers", "https://www.ecb.europa.eu/rss/wppub.html"),
    ("BIS working papers", "https://www.bis.org/doclist/wppubls.rss"),
    ("Klement on Investing", "https://klementoninvesting.substack.com/feed"),
    ("Robot Wealth", "https://robotwealth.com/feed/"),
    ("QuantInsti", "https://blog.quantinsti.com/rss/"),
    ("Jonathan Kinlay", "https://jonathankinlay.com/feed/"),
    ("arXiv: Trading & Market Microstructure", "https://rss.arxiv.org/rss/q-fin.TR"),
    ("arXiv: Statistical Finance", "https://rss.arxiv.org/rss/q-fin.ST"),
    ("arXiv: Portfolio Management", "https://rss.arxiv.org/rss/q-fin.PM"),
    ("arXiv: Computational Finance", "https://rss.arxiv.org/rss/q-fin.CP"),
    ("NBER working papers", "https://www.nber.org/rss/new.xml"),
    ("CEPR VoxEU", "https://cepr.org/rss/vox-content"),
    ("New York Fed (Liberty Street)", "https://libertystreeteconomics.newyorkfed.org/feed/"),
    ("Federal Reserve working papers", "https://www.federalreserve.gov/feeds/working_papers.xml"),
    ("Federal Reserve (international papers)", "https://www.federalreserve.gov/feeds/ifdp.xml"),
    ("Bank of England (Bank Underground)", "https://bankunderground.co.uk/feed/"),
    ("ECB blog", "https://www.ecb.europa.eu/rss/blog.html"),
    ("BIS Financial Stability Institute", "https://www.bis.org/doclist/bis_fsi_publs.rss"),
    ("Quantocracy (quant blogs)", "https://quantocracy.com/feed/"),
    ("Bespoke Investment Group", "https://www.bespokepremium.com/feed/"),
    ("Verdad", "https://www.verdadcap.com/archive?format=rss"),
    ("Allocate Smartly", "https://www.allocatesmartly.com/feed/"),
    ("Price Action Lab", "https://www.priceactionlab.com/Blog/feed/"),
    ("Systematic Individual Investor", "https://systematicindividualinvestor.com/feed/"),
    ("Hussman Funds", "https://www.hussmanfunds.com/feed/"),
    ("Abnormal Returns", "https://abnormalreturns.com/feed/"),
    ("Apricitas Economics", "https://www.apricitas.io/feed"),
    ("Net Interest", "https://www.netinterest.co/feed"),
    ("Market Sentiment", "https://marketsentiment.substack.com/feed"),
    ("Matt Levine (Bloomberg Opinion)", "https://www.bloomberg.com/opinion/authors/ARbTQlRLRjE/matthew-s-levine.rss"),
];

pub fn foundations() -> Value {
    json!([
        { "ru": "Новости попадают в цену за минуты: после сюжета на CNBC основная реакция цены — в первые 1–5 минут.",
          "en": "News is priced in within minutes: after a CNBC report most of the price reaction happens in the first 1–5 minutes.",
          "source": "Busse & Green (2002), Journal of Financial Economics", "used": "Сигнал старше 45 мин не торгуется; вход отменяется, если цена уже сдвинулась на 1,5%" },
        { "ru": "Около 97% тех, кто торговал внутри дня 300+ дней, потеряли деньги.",
          "en": "About 97% of people who day-traded for 300+ days lost money.",
          "source": "Chague, De-Losso & Giovannetti (2019), «Day Trading for a Living?»", "used": "Дневной лимит убытка, лимит сделок, только виртуальные деньги" },
        { "ru": "Частая торговля снижает доходность частных инвесторов из-за издержек и самоуверенности.",
          "en": "Frequent trading lowers individual investors’ returns because of costs and overconfidence.",
          "source": "Barber & Odean (2000), Journal of Finance", "used": "Комиссия и спред учитываются в каждой сделке и тесте" },
        { "ru": "Негативный тон прессы ненадолго давит на цены, а затем движение частично разворачивается.",
          "en": "Negative press tone briefly pushes prices down, then the move partly reverses.",
          "source": "Tetlock (2007), Journal of Finance", "used": "Короткое удержание; теневые тесты сравнивают 5, 15, 30 и 60 минут" },
        { "ru": "После заметных новостей о компании цена дрейфует в ту же сторону, а после резких движений без новостей — разворачивается.",
          "en": "After notable company news prices drift the same way; after sharp moves without news they reverse.",
          "source": "Chan (2003), Journal of Financial Economics", "used": "Торгуются только новости с источником; тесты проверяют дрейф" },
        { "ru": "После неожиданных отчётов о прибыли цена неделями продолжает двигаться в сторону сюрприза.",
          "en": "After surprising earnings reports prices keep moving in the direction of the surprise for weeks.",
          "source": "Bernard & Thomas (1989), Journal of Accounting Research", "used": "В день отчёта компания не торгуется по другим новостям" }
    ])
}

static PRIORITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(news|trading|trader|momentum|reversal|drift|earnings|announcement|volatility|sentiment|intraday|stop.?loss|risk|returns?|backtest|factor|anomal\w*|liquidity|order flow|market impact|high.?frequency|event study|stock|equity|crypto|bitcoin|options?)\b").unwrap()
});
static CJK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Han}|\p{Hiragana}|\p{Katakana}").unwrap());

pub const QUESTIONS: &[(&str, &str)] = &[
    ("priced_in", "Новости учитываются в цене за минуты — поздний вход не работает"),
    ("verification", "Подтверждение вторым источником делает сигнал точнее"),
    ("drift", "После новости цена продолжает движение (дрейф)"),
    ("reversal", "Первая реакция на новость часто разворачивается"),
    ("risk", "Размер риска, стоп-лосс и просадки"),
    ("costs", "Издержки и частая торговля съедают доход"),
    ("volatility", "Поведение рынка в панике и при высокой волатильности"),
    ("other", "Другое о рынках и торговле"),
    ("not_relevant", "Не про торговлю"),
];

const FETCH_EVERY: f64 = 3600.0;
const KEEP: usize = 1500;

const PROMPT: &str = "You read one article about markets or trading research for a news-trading app. Reply with JSON only.
finding_ru: the article's main finding in ONE plain Russian sentence (no hype, keep numbers it gives).
finding_en: the same in English.
question: which question it is mainly about:
  priced_in (how fast news is priced in), verification (value of confirming news), drift (moves continue
  after news/earnings), reversal (first reaction reverses), risk (position size, stop loss, drawdowns),
  costs (fees, turnover, overtrading), volatility (markets in panic / high volatility), other (other market
  or trading topic), not_relevant (not about markets).
evidence: strong (large data study, many years/markets), medium (one study or backtest), weak (small sample,
  anecdote), opinion (no data).
Use only what the text says. If the text is too short to tell, say so in finding and use evidence \"opinion\".
";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "finding_ru": { "type": "string" }, "finding_en": { "type": "string" },
            "question": { "type": "string", "enum": QUESTIONS.iter().map(|q| q.0).collect::<Vec<_>>() },
            "evidence": { "type": "string", "enum": ["strong", "medium", "weak", "opinion"] }
        },
        "required": ["finding_ru", "finding_en", "question", "evidence"], "additionalProperties": false
    })
}

fn items(s: &Value) -> Vec<Value> {
    s.get("research").map(|r| r.arr("items")).unwrap_or_default()
}

fn strip_text(x: &Value) -> Value {
    let mut y = x.clone();
    if let Some(o) = y.as_object_mut() {
        o.remove("text");
    }
    y
}

pub struct Research {
    store: Arc<Store>,
}

impl Research {
    pub fn new(store: Arc<Store>) -> Self {
        Research { store }
    }

    /// download new articles (hourly), all sources in parallel
    pub fn fetch(&self, force: bool) -> usize {
        let last = self.store.read(|s| s.pointer("/research/fetched_at").and_then(|v| v.as_str()).map(String::from));
        if !force {
            if let Some(l) = &last {
                if minutes_since(l) * 60.0 < FETCH_EVERY {
                    return 0;
                }
            }
        }
        let found: Mutex<Vec<Value>> = Mutex::new(vec![]);
        std::thread::scope(|sc| {
            for (name, url) in SOURCES {
                let found = &found;
                sc.spawn(move || {
                    if let Ok(r) = get(url, &[], 20) {
                        if r.code == 200 {
                            let items = parse(&r.text, name);
                            found.lock().unwrap().extend(items);
                        }
                    }
                });
            }
        });
        let mut found = found.into_inner().unwrap();
        found.sort_by_key(|f| f.s("published_at"));
        let added = self.store.with(|s| {
            if !s.get("research").map(|r| r.is_object()).unwrap_or(false) {
                s["research"] = json!({ "items": [] });
            }
            let r = &mut s["research"];
            let list = arr_mut(r, "items");
            let mut have: std::collections::HashSet<String> = list.iter().map(|x| x.s("id")).collect();
            let mut added = 0;
            for f in found {
                if have.insert(f.s("id")) {
                    list.push(f);
                    added += 1;
                }
            }
            list.sort_by_key(|x| x.s("published_at"));
            if list.len() > KEEP {
                let x = list.len() - KEEP;
                list.drain(0..x);
            }
            r["fetched_at"] = json!(iso());
            added
        });
        if added > 0 {
            log(tr!("Исследования: +{n} новых статей", n = added));
        }
        added
    }

    /// analyse one article (only when no news is waiting) → 1 or 0
    pub fn analyse_one(&self) -> usize {
        if !llm::available(&self.store) {
            return 0;
        }
        let item = self.store.read(|s| {
            items(s)
                .into_iter()
                .filter(|x| !x.has("question") && !x.b("failed"))
                .max_by_key(|x| (PRIORITY.is_match(&x.s("title")) as u8, x.s("published_at")))
        });
        let Some(item) = item else { return 0 };
        let text: String = item.s("text").chars().take(2000).collect();
        let user = format!("Source: {}\nTitle: {}\n\n{text}", item.s("source"), item.s("title"));
        let res = llm::ask(&self.store, PROMPT, &user, Some(&schema()), "low", 1200)
            .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()));
        match res {
            Ok(mut a) => {
                if CJK.is_match(&a.s("finding_ru")) {
                    a["finding_ru"] = Value::Null; // small models sometimes drift into Chinese
                }
                let mut f = slice(&a, &["finding_ru", "finding_en", "question", "evidence"]);
                f["analysed_at"] = json!(iso());
                self.save(&item.s("id"), f);
            }
            Err(_) => self.save(&item.s("id"), json!({ "failed": true })),
        }
        1
    }

    pub fn list(&self, limit: usize) -> Vec<Value> {
        self.store
            .read(|s| items(s).iter().rev().filter(|x| x.has("question") && x.s("question") != "not_relevant").take(limit).map(strip_text).collect())
    }

    pub fn library(&self, f: &Value) -> Value {
        let q = f.s("q").to_lowercase().trim().to_string();
        let limit = if f.has("limit") { f.i("limit").max(0) as usize } else { 100 };
        self.store.read(|s| {
            let all = items(s);
            let list: Vec<&Value> = all
                .iter()
                .rev()
                .filter(|x| f.s("source").is_empty() || x.s("source") == f.s("source"))
                .filter(|x| f.s("question").is_empty() || x.s("question") == f.s("question"))
                .filter(|x| f.s("evidence").is_empty() || x.s("evidence") == f.s("evidence"))
                .filter(|x| f.s("read") != "relevant" || (x.has("question") && x.s("question") != "not_relevant"))
                .filter(|x| f.s("read") != "waiting" || (!x.has("question") && !x.b("failed")))
                .filter(|x| {
                    q.is_empty()
                        || format!("{} {} {} {}", x.s("title"), x.s("finding_ru"), x.s("finding_en"), x.s("source")).to_lowercase().contains(&q)
                })
                .collect();
            json!({ "total": list.len(), "items": list.iter().take(limit).map(|x| strip_text(x)).collect::<Vec<_>>() })
        })
    }

    pub fn by_source(&self) -> Vec<Value> {
        self.store.read(|s| {
            let mut groups: Vec<(String, Vec<Value>)> = vec![];
            for x in items(s) {
                match groups.iter_mut().find(|(k, _)| *k == x.s("source")) {
                    Some((_, v)) => v.push(x),
                    None => groups.push((x.s("source"), vec![x])),
                }
            }
            let mut out: Vec<Value> = groups
                .into_iter()
                .map(|(k, v)| {
                    json!({ "source": k, "articles": v.len(), "read": v.iter().filter(|x| x.has("question")).count(),
                            "relevant": v.iter().filter(|x| x.has("question") && x.s("question") != "not_relevant").count(),
                            "latest": v.iter().map(|x| x.s("published_at")).max() })
                })
                .collect();
            out.sort_by_key(|x| -x.i("articles"));
            out
        })
    }

    pub fn counts(&self) -> Value {
        self.store.read(|s| {
            let it = items(s);
            let mut by = serde_json::Map::new();
            for x in &it {
                let k = if x.has("question") { x.s("question") } else { "".into() };
                let key = if k.is_empty() { "null".to_string() } else { k };
                let n = by.get(&key).and_then(|v| v.as_i64()).unwrap_or(0);
                by.insert(key, json!(n + 1));
            }
            json!({ "total": it.len(), "analysed": it.iter().filter(|x| x.has("question")).count(), "by_question": by,
                    "sources": SOURCES.iter().map(|x| x.0).collect::<Vec<_>>(), "fetched_at": s.pointer("/research/fetched_at") })
        })
    }

    fn save(&self, id: &str, fields: Value) {
        self.store.with(|s| {
            if let Some(list) = s.pointer_mut("/research/items").and_then(|v| v.as_array_mut()) {
                if let Some(x) = list.iter_mut().find(|i| i.s("id") == id) {
                    if let (Some(o), Some(f)) = (x.as_object_mut(), fields.as_object()) {
                        for (k, v) in f {
                            o.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
        });
    }
}

static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<item[\s>].*?</item>").unwrap());
static ENTRY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<entry[\s>].*?</entry>").unwrap());

pub fn parse(xml: &str, source: &str) -> Vec<Value> {
    let mut blocks: Vec<&str> = ITEM.find_iter(xml).map(|m| m.as_str()).collect();
    if blocks.is_empty() {
        blocks = ENTRY.find_iter(xml).map(|m| m.as_str()).collect();
    }
    blocks
        .into_iter()
        .take(15)
        .filter_map(|b| {
            let title = clean(&cap(r"(?s)<title[^>]*>(.*?)</title>", b).unwrap_or_default());
            let link = clean(&cap(r"(?s)<link[^>]*>(.*?)</link>", b).or_else(|| cap(r#"<link[^>]+href="([^"]+)""#, b)).unwrap_or_default());
            if title.is_empty() || link.is_empty() {
                return None;
            }
            let body = cap(r"(?s)<content:encoded[^>]*>(.*?)</content:encoded>", b)
                .or_else(|| cap(r"(?s)<description[^>]*>(.*?)</description>", b))
                .or_else(|| cap(r"(?s)<summary[^>]*>(.*?)</summary>", b))
                .or_else(|| cap(r"(?s)<content[^>]*>(.*?)</content>", b))
                .unwrap_or_default();
            let date = cap(r"(?s)<pubDate>(.*?)</pubDate>", b)
                .or_else(|| cap(r"(?s)<dc:date>(.*?)</dc:date>", b))
                .or_else(|| cap(r"(?s)<updated>(.*?)</updated>", b))
                .or_else(|| cap(r"(?s)<published>(.*?)</published>", b))
                .unwrap_or_default();
            Some(json!({ "id": id_for(&link), "source": source, "title": title, "url": if is_web_url(&link) { link.as_str() } else { "" },
                         "published_at": iso_at(parse_time(&date).unwrap_or_else(now)), "text": clean(&body).chars().take(3500).collect::<String>() }))
        })
        .collect()
}
