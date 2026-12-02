//! News collection from an allowlist of qualified sources.
//! Tier 1 = official sources, tier 2 = established newsrooms, tier 3 = aggregators/blogs (never confirm alone).
//! "owner" groups outlets of one company (WSJ + MarketWatch = one source).
use crate::store::Store;
use crate::util::*;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

pub static SOURCES: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(include_str!("../assets/sources.json")).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
});
static META: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("../assets/news_meta.json")).unwrap_or(Value::Null));

pub const FINNHUB_ALLOWED: &[(&str, &str, &str)] = &[
    ("reuters", "Reuters", "reuters"),
    ("bloomberg", "Bloomberg", "bloomberg"),
    ("cnbc", "CNBC", "cnbc"),
    ("marketwatch", "MarketWatch", "dowjones"),
    ("wsj", "Wall Street Journal", "dowjones"),
    ("financial times", "Financial Times", "ft"),
    ("associated press", "Associated Press", "ap"),
    ("ap news", "Associated Press", "ap"),
];

static TOPIC_WORDS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
        ("crypto", r"bitcoin|crypto|ethereum|stablecoin|blockchain|біткоїн|крипт"),
        ("ukraine", r"ukrain|kyiv|zelensk|україн|київ|зеленськ|одес|харків|запоріж|дніпр|львів|генштаб|зсу"),
        ("energy", r"\boil\b|opec|crude|natural gas|\blng\b|pipeline|electricity|power grid|нафт|газ\b|енерг|електро"),
        ("markets", r"stocks?\b|shares|nasdaq|s&p|dow jones|wall street|bond yields?|treasur|ipo\b|біржа|акці|облігац"),
        ("economy", r"inflation|interest rate|central bank|federal reserve|\bfed\b|\becb\b|gdp|recession|tariff|unemployment|інфляц|ставк|нбу|ввп|економік|бюджет"),
        ("technology", r"\bai\b|artificial intelligence|openai|anthropic|nvidia|apple|google|microsoft|chip|semiconductor|software|smartphone|штучн|технолог"),
        ("science_health", r"vaccine|virus|outbreak|disease|health|hospital|nasa|space|climate|scientist|вакцин|здоров|лікар|клімат"),
        ("politics", r"election|parliament|president|prime minister|minister|senate|congress|vote|вибор|парламент|верховна рада|президент|прем.?єр|міністр"),
    ]
    .iter()
    .map(|(t, r)| (*t, Regex::new(&format!("(?i){r}")).unwrap()))
    .collect()
});

pub fn guess_topic(title: &str, default: Option<&str>) -> String {
    for (topic, re) in TOPIC_WORDS.iter() {
        if re.is_match(title) {
            return topic.to_string();
        }
    }
    default.unwrap_or("world").to_string()
}

pub fn source_topic(name: &str) -> Option<String> {
    META.pointer(&format!("/SOURCE_TOPIC/{}", name.replace('~', "~0").replace('/', "~1"))).and_then(|v| v.as_str()).map(String::from)
}

fn feed_topic(id: &str) -> Option<String> {
    META.pointer(&format!("/FEED_TOPIC/{id}")).and_then(|v| v.as_str()).map(String::from)
}

static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<item[\s>].*?</item>").unwrap());
static ENTRY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<entry[\s>].*?</entry>").unwrap());

pub fn rss_blocks(xml: &str) -> Vec<String> {
    let b: Vec<String> = ITEM.find_iter(xml).map(|m| m.as_str().to_string()).collect();
    if !b.is_empty() {
        return b;
    }
    ENTRY.find_iter(xml).map(|m| m.as_str().to_string()).collect()
}

/// First capture group of a regex in s
pub fn cap(re: &str, s: &str) -> Option<String> {
    Regex::new(re).ok()?.captures(s).and_then(|c| c.get(1)).map(|m| m.as_str().to_string())
}

pub struct ParsedItem {
    pub title: String,
    pub link: String,
    pub date: Option<String>,
    pub desc: String,
}

pub fn parse_block(b: &str) -> ParsedItem {
    let title = clean(&cap(r"(?s)<title[^>]*>(.*?)</title>", b).unwrap_or_default());
    let link = cap(r"(?s)<link[^>]*>(.*?)</link>", b).or_else(|| cap(r#"<link[^>]+href="([^"]+)""#, b)).unwrap_or_default();
    let date = cap(r"(?s)<pubDate>(.*?)</pubDate>", b)
        .or_else(|| cap(r"(?s)<dc:date>(.*?)</dc:date>", b))
        .or_else(|| cap(r"(?s)<updated>(.*?)</updated>", b))
        .or_else(|| cap(r"(?s)<published>(.*?)</published>", b));
    let desc =
        clean(&cap(r"(?s)<description[^>]*>(.*?)</description>", b).or_else(|| cap(r"(?s)<summary[^>]*>(.*?)</summary>", b)).unwrap_or_default());
    ParsedItem { title, link: clean(&link), date, desc }
}

pub struct NewsCollector {
    store: Arc<Store>,
    cache_headers: Mutex<HashMap<String, (Option<String>, Option<String>)>>,
}

impl NewsCollector {
    pub fn new(store: Arc<Store>) -> Self {
        NewsCollector { store, cache_headers: Mutex::new(HashMap::new()) }
    }

    /// 24 parallel downloads; feeds that did not change answer "304 Not Modified" (no download).
    pub fn run_once(&self) -> usize {
        let items: Mutex<Vec<Value>> = Mutex::new(vec![]);
        let status: Mutex<serde_json::Map<String, Value>> = Mutex::new(serde_json::Map::new());
        let next = AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for _ in 0..24 {
                sc.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(src) = SOURCES.get(i) else { break };
                    match self.fetch_rss(src) {
                        Ok(v) => {
                            items.lock().unwrap().extend(v);
                            status.lock().unwrap().insert(src.s("id"), json!("ok"));
                        }
                        Err(e) => {
                            status.lock().unwrap().insert(src.s("id"), json!(format!("ошибка: {e}")));
                        }
                    }
                });
            }
        });
        let mut all = items.into_inner().unwrap();
        all.extend(self.fetch_finnhub());
        let added = self.merge(all);
        self.store.status("news", json!({ "added": added, "feeds": Value::Object(status.into_inner().unwrap()) }));
        if added > 0 {
            log(crate::tr!("Новости: +{n} новых", n = added));
        }
        added
    }

    fn fetch_rss(&self, src: &Value) -> Result<Vec<Value>, String> {
        let id = src.s("id");
        let mut headers: Vec<(&str, String)> = vec![("Accept", "application/rss+xml, application/xml, text/xml".into())];
        let prev = self.cache_headers.lock().unwrap().get(&id).cloned();
        if let Some((etag, modified)) = &prev {
            if let Some(e) = etag {
                headers.push(("If-None-Match", e.clone()));
            }
            if let Some(m) = modified {
                headers.push(("If-Modified-Since", m.clone()));
            }
        }
        let r = get(&src.s("url"), &headers, 20)?;
        if r.code == 304 {
            return Ok(vec![]);
        }
        if r.code != 200 {
            return Err(format!("HTTP {}", r.code));
        }
        self.cache_headers.lock().unwrap().insert(id.clone(), (r.header("etag").map(String::from), r.header("last-modified").map(String::from)));
        let topic = src.get("topic").and_then(|v| v.as_str()).map(String::from).or_else(|| feed_topic(&id)).unwrap_or_else(|| "world".into());
        Ok(rss_blocks(&r.text)
            .iter()
            .take(60)
            .filter_map(|b| {
                let p = parse_block(b);
                if p.title.is_empty() || p.link.is_empty() {
                    return None;
                }
                Some(build(
                    &src.s("name"),
                    &src.s("owner"),
                    src.i("tier"),
                    &p.title,
                    &p.desc,
                    &p.link,
                    p.date.as_deref().and_then(parse_time),
                    &topic,
                ))
            })
            .collect())
    }

    fn fetch_finnhub(&self) -> Vec<Value> {
        let key = self.store.config().s("finnhub_key");
        if key.is_empty() {
            return vec![];
        }
        let (code, data) = get_json("https://finnhub.io/api/v1/news?category=general", &[("X-Finnhub-Token", key)]);
        if code != 200 {
            return vec![];
        }
        data.as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|n| {
                let src = n.s("source").to_lowercase();
                let (_, name, owner) = FINNHUB_ALLOWED.iter().find(|(k, _, _)| src.contains(k))?;
                let published = if n.has("datetime") { chrono::DateTime::from_timestamp(n.i("datetime"), 0) } else { None };
                Some(build(name, owner, 2, &clean(&n.s("headline")), &clean(&n.s("summary")), &n.s("url"), published, "markets"))
            })
            .collect()
    }

    fn merge(&self, items: Vec<Value>) -> usize {
        let cutoff = now() - chrono::Duration::hours(KEEP_HOURS);
        self.store.with(|s| {
            let removed = prune_unimportant(s);
            // removed ids are saved with the state: kept only in memory, a restart re-downloaded up to 48 h of them
            let gone = obj_mut(s, "news_pruned");
            gone.retain(|_, t| parse_time(t.as_str().unwrap_or("")).map(|x| x >= cutoff).unwrap_or(false));
            for (id, t) in removed {
                gone.insert(id, json!(iso_at(t)));
            }
            let pruned: HashSet<String> = gone.keys().cloned().collect();
            let news = arr_mut(s, "news");
            let mut known: HashSet<String> = news.iter().map(|n| n.s("id")).collect();
            let mut titles: HashSet<(String, String)> = news.iter().map(|n| (n.s("owner"), n.s("title").to_lowercase())).collect();
            let mut added = 0;
            for it in items {
                let key = (it.s("owner"), it.s("title").to_lowercase());
                if known.contains(&it.s("id")) || titles.contains(&key) || pruned.contains(&it.s("id")) {
                    continue;
                }
                if parse_time(&it.s("published_at")).map(|t| t < cutoff).unwrap_or(true) {
                    continue;
                }
                known.insert(it.s("id"));
                titles.insert(key);
                news.push(it);
                added += 1;
            }
            news.retain(|n| parse_time(&n.s("published_at")).map(|t| t >= cutoff).unwrap_or(false));
            news.sort_by(|a, b| a.s("published_at").cmp(&b.s("published_at")));
            added
        })
    }
}

pub const KEEP_HOURS: i64 = 48;
/// Routine news (importance <= 2, story not traded) is removed after this many hours; important news stays KEEP_HOURS.
pub const ROUTINE_KEEP_HOURS: i64 = 6;

/// Removes analysed routine news older than ROUTINE_KEEP_HOURS (keeps the state file and memory small).
/// Kept: not yet analysed, waiting for the AI, importance >= 3, or part of an important story or one with a real trade.
/// Stories left without news are dropped by the verifier. Returns the removed ids with their publish time.
pub fn prune_unimportant(s: &mut Value) -> Vec<(String, chrono::DateTime<chrono::Utc>)> {
    let cutoff = now() - chrono::Duration::hours(ROUTINE_KEEP_HOURS);
    // stories with a real position; the story flag "traded" only means the trader looked at it (nearly all of them)
    let mut keep_stories: HashSet<String> =
        ["trades", "positions"].iter().flat_map(|k| s.arr(k)).map(|t| t.s("story")).filter(|k| !k.is_empty()).collect();
    keep_stories.extend(
        s.get("stories")
            .and_then(|v| v.as_object())
            // a looked-at story with signals stays too: dropping it would let a follow-up headline look like fresh news
            .map(|o| {
                o.iter()
                    .filter(|(_, st)| st.i("importance") >= 3 || (st.b("traded") && !st.arr("signals").is_empty()))
                    .map(|(k, _)| k.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    let mut removed = vec![];
    arr_mut(s, "news").retain(|n| {
        let Some(a) = n.get("analysis").filter(|a| a.is_object()) else { return true };
        let Some(t) = parse_time(&n.s("published_at")) else { return true };
        let important = a.b("ai_pending") || a.i("importance") >= 3 || (n.has("story") && keep_stories.contains(&n.s("story")));
        if important || t >= cutoff {
            return true;
        }
        removed.push((n.s("id"), t));
        false
    });
    removed
}

pub fn build(
    name: &str,
    owner: &str,
    tier: i64,
    title: &str,
    desc: &str,
    url: &str,
    published: Option<chrono::DateTime<chrono::Utc>>,
    topic: &str,
) -> Value {
    let mut p = published.unwrap_or_else(now);
    // some sites date items by the event or have a wrong clock: news never comes "from the future"
    if p > now() {
        p = now();
    }
    json!({
        "id": id_for(url), "source": name, "owner": owner, "tier": tier, "title": title,
        "summary": desc.chars().take(600).collect::<String>(), "url": if is_web_url(url) { url } else { "" }, "topic": guess_topic(title, Some(topic)),
        "published_at": iso_at(p), "fetched_at": iso(), "analysis": null, "verification": null
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sources_and_topics() {
        assert!(SOURCES.len() >= 500);
        assert_eq!(guess_topic("Bitcoin rebounds", None), "crypto");
        assert_eq!(guess_topic("Fed raises interest rate", Some("world")), "economy");
        assert_eq!(guess_topic("Something else", Some("energy")), "energy");
    }
    #[test]
    fn future_dates_clamped() {
        let v = build("X", "x", 2, "T", "", "https://e/1", Some(now() + chrono::Duration::days(3)), "world");
        assert!(parse_time(&v.s("published_at")).unwrap() <= now());
    }
    #[test]
    fn prunes_only_old_routine_news() {
        let ago = |h: i64| iso_at(now() - chrono::Duration::hours(h));
        let mut s = json!({
            "stories": { "big": { "importance": 4 }, "done": { "traded": true, "importance": 2 }, "looked": { "traded": true, "importance": 2 },
                           "skipped": { "traded": true, "importance": 2, "signals": [{ "ticker": "SPY" }] } },
            "trades": [{ "story": "done" }],
            "news": [
                { "id": "old_routine", "published_at": ago(10), "analysis": { "importance": 2 } },
                { "id": "fresh_routine", "published_at": ago(2), "analysis": { "importance": 2 } },
                { "id": "old_important", "published_at": ago(10), "analysis": { "importance": 4 } },
                { "id": "old_in_big_story", "published_at": ago(10), "analysis": { "importance": 2 }, "story": "big" },
                { "id": "old_traded", "published_at": ago(10), "analysis": { "importance": 1 }, "story": "done" },
                { "id": "old_only_looked_at", "published_at": ago(10), "analysis": { "importance": 2 }, "story": "looked" },
                { "id": "old_signal_not_traded", "published_at": ago(10), "analysis": { "importance": 2 }, "story": "skipped" },
                { "id": "old_ai_pending", "published_at": ago(10), "analysis": { "importance": 2, "ai_pending": true } },
                { "id": "old_unanalysed", "published_at": ago(10), "analysis": null }
            ]
        });
        let removed = prune_unimportant(&mut s);
        assert_eq!(removed.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), vec!["old_routine", "old_only_looked_at"]);
        assert_eq!(s.arr("news").len(), 7);
    }
    #[test]
    fn pruned_news_is_not_downloaded_again_after_a_restart() {
        let store = crate::store::temp_store("news-prune");
        let old = json!({ "id": "old_routine", "owner": "x", "title": "Routine", "published_at": iso_at(now() - chrono::Duration::hours(10)) });
        let mut analysed = old.clone();
        analysed["analysis"] = json!({ "importance": 2 });
        store.with(|s| s["news"] = json!([analysed]));
        assert_eq!(NewsCollector::new(store.clone()).merge(vec![]), 0);
        assert!(store.read(|s| s.arr("news").is_empty()), "routine news pruned");
        let restarted = NewsCollector::new(store.clone());
        assert_eq!(restarted.merge(vec![old]), 0, "the feed still lists it, but it is not added again");
    }
    #[test]
    fn parse_rss() {
        let xml = r#"<rss><item><title><![CDATA[Hello &amp; world]]></title><link>https://a/b</link><pubDate>Mon, 30 Nov 2026 10:00:00 GMT</pubDate><description>&lt;p&gt;Text&lt;/p&gt;</description></item></rss>"#;
        let b = rss_blocks(xml);
        let p = parse_block(&b[0]);
        assert_eq!(p.title, "Hello & world");
        assert_eq!(p.link, "https://a/b");
        assert_eq!(p.desc, "Text");
        assert!(parse_time(p.date.as_deref().unwrap()).is_some());
    }
}
