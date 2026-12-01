//! Reader view (port of lib/reader.rb): downloads a news article and keeps only its text.
//! Only URLs already in the news feed are opened (never arbitrary addresses).
use crate::store::Store;
use crate::tr;
use crate::util::*;
use regex::Regex;
use serde_json::{json, Value};
use std::sync::{Arc, LazyLock, Mutex};

const CACHE_SIZE: usize = 150;

pub struct Reader {
    store: Arc<Store>,
    cache: Mutex<Vec<(String, Value)>>,
}

static STRIP: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    ["script", "style", "noscript", "nav", "header", "footer", "aside", "form", "svg", "figure", "iframe", "button"]
        .iter()
        .map(|t| Regex::new(&format!(r"(?is)<{t}\b.*?</{t}>")).unwrap())
        .collect()
});
static ARTICLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<article\b[^>]*>(.*?)</article>").unwrap());
static P_OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<p\b").unwrap());
static P: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<p\b[^>]*>(.*?)</p>").unwrap());
static JUNK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)cookie|subscribe|sign up|newsletter|all rights reserved|©").unwrap());
static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap());

impl Reader {
    pub fn new(store: Arc<Store>) -> Self {
        Reader { store, cache: Mutex::new(vec![]) }
    }

    pub fn article(&self, news_id: &str) -> Result<Value, String> {
        let item = self.store.read(|s| s.get("news").and_then(|n| n.as_array()).and_then(|a| a.iter().find(|n| n.s("id") == news_id).cloned()));
        let Some(item) = item else { return Err(tr!("Новость не найдена")) };
        if let Some((_, v)) = self.cache.lock().unwrap().iter().find(|(k, _)| k == news_id) {
            return Ok(v.clone());
        }
        let mut result = json!({ "id": item["id"], "url": item["url"], "source": item["source"], "title": item["title"],
                                 "published_at": item["published_at"], "analysis": item["analysis"], "paragraphs": [], "image": null });
        match get(&item.s("url"), &[("Accept", "text/html".into())], 20) {
            Ok(r) if r.code == 200 => {
                let x = extract(&r.text);
                for (k, v) in x.as_object().unwrap() {
                    result[k] = v.clone();
                }
                if result.s("title").is_empty() {
                    result["title"] = item["title"].clone();
                }
            }
            Ok(r) => result["error"] = json!(format!("HTTP {}", r.code)),
            Err(e) => result["error"] = json!(e),
        }
        // paywalls and script-only pages give little text: the app then shows the summary and the original link
        let total: usize = result.arr("paragraphs").iter().map(|p| p.as_str().unwrap_or("").chars().count()).sum();
        result["limited"] = json!(total < 400);
        let mut c = self.cache.lock().unwrap();
        c.push((news_id.to_string(), result.clone()));
        while c.len() > CACHE_SIZE {
            c.remove(0);
        }
        Ok(result)
    }
}

fn meta(html: &str, prop: &str) -> Option<String> {
    Regex::new(&format!(r#"(?i)<meta[^>]+(?:property|name)=["']{}["'][^>]+content=["']([^"']+)"#, regex::escape(prop)))
        .ok()?
        .captures(html)
        .map(|c| c[1].to_string())
}

pub fn extract(html: &str) -> Value {
    let image = meta(html, "og:image");
    let title = clean(&meta(html, "og:title").or_else(|| TITLE.captures(html).map(|c| c[1].to_string())).unwrap_or_default());
    let mut body = html.to_string();
    for re in STRIP.iter() {
        body = re.replace_all(&body, " ").to_string();
    }
    let best = ARTICLE.captures_iter(&body).map(|c| c[1].to_string()).max_by_key(|a| a.len());
    let scope = match best {
        Some(a) if P_OPEN.find_iter(&a).count() >= 2 => a,
        _ => body.clone(),
    };
    let mut paras: Vec<String> = vec![];
    for c in P.captures_iter(&scope) {
        let p = clean(&c[1]);
        if p.chars().count() >= 40 && !JUNK.is_match(&p) && !paras.contains(&p) {
            paras.push(p);
        }
    }
    paras.truncate(60);
    json!({ "title": title, "image": image.filter(|i| i.starts_with("https://")).map(|i| unescape_html(&i)), "paragraphs": paras })
}
