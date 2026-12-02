//! Shared helpers: log, HTTP client, text and time utilities, JSON access helpers.
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use serde_json::{Map, Value};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

pub const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36";

// ---------------------------------------------------------------- log
static LINES: LazyLock<Mutex<VecDeque<String>>> = LazyLock::new(|| Mutex::new(VecDeque::new()));
static LOG_FILE: OnceLock<PathBuf> = OnceLock::new();

pub fn set_log_file(p: PathBuf) {
    // an older log may have been created readable by everyone: tighten it to this user only
    #[cfg(unix)]
    if p.exists() {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    }
    let _ = LOG_FILE.set(p);
}

/// Make a folder reachable by this user only (0700). Every file inside is then private too, whatever its own mode.
pub fn make_private_dir(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
}

pub fn log(msg: impl AsRef<str>) {
    let line = format!("{}  {}", chrono::Local::now().format("%H:%M:%S"), msg.as_ref());
    {
        let mut l = LINES.lock().unwrap();
        l.push_back(line.clone());
        while l.len() > 300 {
            l.pop_front();
        }
    }
    println!("{line}");
    if let Some(p) = LOG_FILE.get() {
        if let Ok(mut f) = private_options().append(true).open(p) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn log_recent(n: usize) -> Vec<String> {
    let l = LINES.lock().unwrap();
    l.iter().skip(l.len().saturating_sub(n)).cloned().collect()
}

// ---------------------------------------------------------------- http
pub struct HttpResp {
    pub code: u16,
    pub text: String,
    pub headers: HashMap<String, Vec<String>>,
}

impl HttpResp {
    pub fn header(&self, k: &str) -> Option<&str> {
        self.headers.get(&k.to_lowercase()).and_then(|v| v.first()).map(|s| s.as_str())
    }
    pub fn json(&self) -> Option<Value> {
        serde_json::from_str(&self.text).ok()
    }
}

fn client(follow: bool, timeout: u64) -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(UA)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout))
        .redirect(if follow { reqwest::redirect::Policy::limited(5) } else { reqwest::redirect::Policy::none() })
        .gzip(true)
        .build()
        .expect("http client")
}

/// GET follows up to 5 redirects (a 304 is an answer, not a redirect); POST never follows.
/// Never fails for HTTP errors; Err only for network errors.
/// Tests answer HTTP calls with a fake: Some((status, body)) replaces the network call, None lets it through
#[cfg(test)]
pub type FakeHttp = fn(&str, &[(&str, String)]) -> Option<(u16, String)>;
#[cfg(test)]
pub static FAKE_HTTP: Mutex<Option<FakeHttp>> = Mutex::new(None);

pub fn http(method: &str, url: &str, headers: &[(&str, String)], body: Option<String>, timeout: u64) -> Result<HttpResp, String> {
    #[cfg(test)]
    if let Some(f) = *FAKE_HTTP.lock().unwrap() {
        if let Some((code, text)) = f(url, headers) {
            return Ok(HttpResp { code, text, headers: HashMap::new() });
        }
    }
    let post = method.eq_ignore_ascii_case("POST");
    let c = client(!post, timeout);
    let mut req = if post { c.post(url) } else { c.get(url) };
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    if let Some(b) = body {
        req = req.body(b);
    }
    // without_url: reqwest puts the URL into its error text, and some URLs hold tokens (Telegram, CallMeBot)
    let res = req.send().map_err(|e| short_err(&e.without_url().to_string()))?;
    let code = res.status().as_u16();
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for (k, v) in res.headers() {
        map.entry(k.as_str().to_lowercase()).or_default().push(v.to_str().unwrap_or("").to_string());
    }
    let bytes = res.bytes().map_err(|e| short_err(&e.without_url().to_string()))?;
    Ok(HttpResp { code, text: String::from_utf8_lossy(&bytes).into_owned(), headers: map })
}

pub fn get(url: &str, headers: &[(&str, String)], timeout: u64) -> Result<HttpResp, String> {
    http("GET", url, headers, None, timeout)
}

/// (code, parsed JSON or Null)
pub fn get_json(url: &str, headers: &[(&str, String)]) -> (u16, Value) {
    match get(url, headers, 25) {
        Ok(r) => (r.code, r.json().unwrap_or(Value::Null)),
        Err(_) => (0, Value::Null),
    }
}

fn short_err(e: &str) -> String {
    e.chars().take(200).collect()
}

/// An http(s) link. Anything else (javascript:, file:, data:) is never stored or shown as a link.
pub fn is_web_url(s: &str) -> bool {
    url::Url::parse(s.trim()).map(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some()).unwrap_or(false)
}

// ---------------------------------------------------------------- private files
/// Open options that create a file readable by this user only (0600), so it is never briefly world-readable.
pub fn private_options() -> std::fs::OpenOptions {
    let mut o = std::fs::OpenOptions::new();
    o.create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o
}

/// Write a whole file readable by this user only. An existing file is tightened to 0600 as well.
pub fn write_private(path: &std::path::Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    let mut f = private_options().write(true).truncate(true).open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(data.as_ref())
}

// ---------------------------------------------------------------- text
static CDATA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<!\[CDATA\[(.*?)\]\]>").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static ENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&(#x[0-9a-fA-F]+|#[0-9]+|amp|lt|gt|quot|apos|nbsp);").unwrap());
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());

pub fn unescape_html(s: &str) -> String {
    ENT.replace_all(s, |c: &regex::Captures| {
        let e = &c[1];
        match e {
            "amp" => "&".to_string(),
            "lt" => "<".to_string(),
            "gt" => ">".to_string(),
            "quot" => "\"".to_string(),
            "apos" => "'".to_string(),
            "nbsp" => " ".to_string(),
            _ => {
                let n = if let Some(h) = e.strip_prefix("#x") { u32::from_str_radix(h, 16).ok() } else { e[1..].parse::<u32>().ok() };
                n.and_then(char::from_u32).map(|c| c.to_string()).unwrap_or_else(|| c[0].to_string())
            }
        }
    })
    .into_owned()
}

/// Strip CDATA and tags, decode entities twice (some feeds encode HTML twice), collapse spaces.
pub fn clean(s: &str) -> String {
    let s = CDATA.replace_all(s, "$1");
    let s = unescape_html(&TAG.replace_all(&s, " "));
    let s = unescape_html(&TAG.replace_all(&s, " "));
    WS.replace_all(&s, " ").trim().to_string()
}

const STOP: &[&str] = &[
    "the",
    "a",
    "an",
    "and",
    "or",
    "of",
    "to",
    "in",
    "on",
    "for",
    "with",
    "at",
    "by",
    "from",
    "as",
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "it",
    "its",
    "this",
    "that",
    "after",
    "over",
    "into",
    "amid",
    "says",
    "said",
    "will",
    "would",
    "could",
    "may",
    "might",
    "new",
    "more",
    "than",
    "up",
    "down",
    "how",
    "why",
    "what",
    "who",
    "about",
    "us",
    "uk",
    "eu",
    "his",
    "her",
    "their",
    "they",
    "he",
    "she",
    "not",
    "no",
    "yes",
    "что",
    "это",
    "как",
    "для",
    "при",
    "его",
    "она",
    "они",
    "был",
    "была",
    "были",
    "было",
    "будет",
    "после",
    "также",
    "из-за",
    "которые",
    "который",
    "около",
    "более",
    "года",
    "году",
    "чем",
    "или",
    "над",
    "под",
    "без",
    "про",
    "так",
    "уже",
    "ещё",
    "еще",
    "ее",
    "их",
    "всех",
];

/// Words of any alphabet; long words cut to 5 letters so word forms match.
pub fn tokens(s: &str) -> Vec<String> {
    let low = s.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for m in WORD.find_iter(&low) {
        let w = m.as_str();
        let n = w.chars().count();
        if n < 3 || STOP.contains(&w) {
            continue;
        }
        let t: String = if n > 5 { w.chars().take(5).collect() } else { w.to_string() };
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

pub fn jaccard(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.iter().filter(|x| b.contains(x)).count();
    let union = a.len() + b.len() - inter;
    inter as f64 / union as f64
}

// ---------------------------------------------------------------- time
pub fn now() -> DateTime<Utc> {
    Utc::now()
}

pub fn iso_at(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn iso() -> String {
    iso_at(now())
}

static OFFSET_NO_COLON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([+-]\d{2})(\d{2})$").unwrap());

/// Lenient time parser (RFC 3339, RFC 2822, "YYYY-MM-DD HH:MM:SS [UTC]", dates) like Ruby's Time.parse.
pub fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    // feeds often wrap the date in CDATA (Federal Reserve) — Ruby's Time.parse simply looked past it
    let s = s.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(s).trim();
    if s.is_empty() {
        return None;
    }
    // named US/European zones that RFC 2822 parsing in chrono does not accept
    let named = [
        (" EST", " -0500"),
        (" EDT", " -0400"),
        (" CST", " -0600"),
        (" CDT", " -0500"),
        (" MST", " -0700"),
        (" MDT", " -0600"),
        (" PST", " -0800"),
        (" PDT", " -0700"),
        (" CET", " +0100"),
        (" CEST", " +0200"),
        (" BST", " +0100"),
        (" EET", " +0200"),
        (" EEST", " +0300"),
    ];
    if let Some((z, off)) = named.iter().find(|(z, _)| s.ends_with(z)) {
        let fixed = format!("{}{}", &s[..s.len() - z.len()], off);
        if let Some(t) = parse_time(&fixed) {
            return Some(t);
        }
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    if let Ok(t) = DateTime::parse_from_rfc2822(s) {
        return Some(t.with_timezone(&Utc));
    }
    let fixed = OFFSET_NO_COLON.replace(s, "$1:$2");
    if let Ok(t) = DateTime::parse_from_rfc3339(&fixed) {
        return Some(t.with_timezone(&Utc));
    }
    // RFC 2822 variants chrono rejects (single-digit day without weekday), "December 1, 2026 18:53:36 +0000"
    for f in ["%a, %d %b %Y %H:%M:%S %z", "%d %b %Y %H:%M:%S %z", "%a, %d %b %Y %H:%M %z", "%B %d, %Y %H:%M:%S %z", "%b %d, %Y %H:%M:%S %z"] {
        if let Ok(t) = DateTime::parse_from_str(s, f) {
            return Some(t.with_timezone(&Utc));
        }
    }
    // no zone given: UTC only when the text says so, otherwise local time (as Ruby's Time.parse does)
    let utc = s.ends_with(" UTC") || s.ends_with(" GMT") || s.ends_with('Z');
    let t2 = s.trim_end_matches(" UTC").trim_end_matches(" GMT").trim_end_matches('Z');
    let from_naive = |n: NaiveDateTime| -> Option<DateTime<Utc>> {
        if utc {
            Some(Utc.from_utc_datetime(&n))
        } else {
            chrono::Local.from_local_datetime(&n).earliest().map(|t| t.with_timezone(&Utc))
        }
    };
    for f in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
        "%a, %d %b %Y %H:%M:%S",
        "%d %b %Y %H:%M:%S",
    ] {
        if let Ok(n) = NaiveDateTime::parse_from_str(t2, f) {
            return from_naive(n);
        }
    }
    for f in ["%Y-%m-%d", "%d.%m.%Y", "%Y/%m/%d"] {
        if let Ok(d) = NaiveDate::parse_from_str(t2, f) {
            return from_naive(d.and_hms_opt(0, 0, 0)?);
        }
    }
    // a bare time ("T03:30:00") means today
    if let Some(rest) = t2.strip_prefix('T') {
        if let Ok(tm) = chrono::NaiveTime::parse_from_str(rest, "%H:%M:%S") {
            return from_naive(chrono::Local::now().date_naive().and_time(tm));
        }
    }
    None
}

pub fn minutes_since(iso_time: &str) -> f64 {
    match parse_time(iso_time) {
        Some(t) => (now() - t).num_milliseconds() as f64 / 60_000.0,
        None => f64::INFINITY,
    }
}

pub fn id_for(s: &str) -> String {
    let mut h = Sha1::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())[..12].to_string()
}

pub fn round(v: f64, d: i32) -> f64 {
    let p = 10f64.powi(d);
    (v * p).round() / p
}

// ---------------------------------------------------------------- JSON access (state keeps the Ruby app's format)
pub trait J {
    fn s(&self, k: &str) -> String;
    fn f(&self, k: &str) -> f64;
    fn i(&self, k: &str) -> i64;
    fn b(&self, k: &str) -> bool;
    fn arr(&self, k: &str) -> Vec<Value>;
    fn has(&self, k: &str) -> bool;
}

impl J for Value {
    fn s(&self, k: &str) -> String {
        match self.get(k) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        }
    }
    fn f(&self, k: &str) -> f64 {
        num(self.get(k).unwrap_or(&Value::Null))
    }
    fn i(&self, k: &str) -> i64 {
        self.f(k) as i64
    }
    fn b(&self, k: &str) -> bool {
        truthy(self.get(k).unwrap_or(&Value::Null))
    }
    fn arr(&self, k: &str) -> Vec<Value> {
        self.get(k).and_then(|v| v.as_array()).cloned().unwrap_or_default()
    }
    fn has(&self, k: &str) -> bool {
        self.get(k).map(|v| !v.is_null()).unwrap_or(false)
    }
}

/// Ruby-like number coercion: numbers, numeric strings, booleans false
pub fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().replace(',', ".").parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Ruby truthiness: only nil and false are false
pub fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

pub fn obj() -> Map<String, Value> {
    Map::new()
}

/// Ensure v[k] is an object and return it mutably
pub fn obj_mut<'a>(v: &'a mut Value, k: &str) -> &'a mut Map<String, Value> {
    if !v.get(k).map(|x| x.is_object()).unwrap_or(false) {
        v[k] = Value::Object(Map::new());
    }
    v[k].as_object_mut().unwrap()
}

/// Ensure v[k] is an array and return it mutably
pub fn arr_mut<'a>(v: &'a mut Value, k: &str) -> &'a mut Vec<Value> {
    if !v.get(k).map(|x| x.is_array()).unwrap_or(false) {
        v[k] = Value::Array(vec![]);
    }
    v[k].as_array_mut().unwrap()
}

pub fn fnum(v: f64) -> Value {
    serde_json::Number::from_f64(v).map(Value::Number).unwrap_or(Value::Null)
}

pub fn opt_f(v: Option<f64>) -> Value {
    v.map(fnum).unwrap_or(Value::Null)
}

/// Keep only these keys (Ruby Hash#slice)
pub fn slice(v: &Value, keys: &[&str]) -> Value {
    let mut m = Map::new();
    if let Some(o) = v.as_object() {
        for k in keys {
            if let Some(x) = o.get(*k) {
                m.insert(k.to_string(), x.clone());
            }
        }
    }
    Value::Object(m)
}

pub fn downsample<T: Clone>(arr: &[T], n: usize) -> Vec<T> {
    if arr.len() <= n {
        return arr.to_vec();
    }
    let step = arr.len() as f64 / n as f64;
    let mut out: Vec<T> = (0..n).map(|i| arr[(i as f64 * step).floor() as usize].clone()).collect();
    out.push(arr[arr.len() - 1].clone());
    out
}

pub fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

/// Format like Ruby's format('%.Nf')
pub fn fmt(v: f64, d: usize) -> String {
    format!("{:.*}", d, v)
}

pub fn fmt_signed(v: f64, d: usize) -> String {
    if v >= 0.0 {
        format!("+{:.*}", d, v)
    } else {
        format!("{:.*}", d, v)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn web_urls_only() {
        assert!(is_web_url("https://www.wsj.com/a?b=1") && is_web_url("HTTP://example.com"));
        for bad in ["javascript:alert(1)", " javascript:alert(1)", "data:text/html,x", "file:///etc/passwd", "/local", "", "https://"] {
            assert!(!is_web_url(bad), "{bad}");
        }
    }

    #[test]
    fn private_files() {
        let p = std::env::temp_dir().join(format!("w1ss-private-{}", std::process::id()));
        std::fs::write(&p, "old").unwrap(); // an existing world-readable file is tightened too
        write_private(&p, "secret").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_file(&p);
    }

    use super::*;
    #[test]
    fn lenient_dates_like_ruby() {
        let want = Utc.with_ymd_and_hms(2026, 11, 25, 12, 25, 0).unwrap();
        assert_eq!(parse_time("<![CDATA[Wed, 25 Nov 2026 12:25:00 GMT]]>"), Some(want));
        assert_eq!(parse_time("Wed, 25 Nov 2026 07:25:00 EST"), Some(want));
        assert_eq!(parse_time("2026-11-25T12:25:00Z"), Some(want));
        assert_eq!(parse_time("2026-11-25T14:25:00+0200"), Some(want));
        assert_eq!(parse_time("November 25, 2026 12:25:00 +0000"), Some(want));
        assert_eq!(parse_time("2026-11-25 12:25:00 UTC"), Some(want));
        assert!(parse_time("garbage").is_none());
    }

    /// W1SS_DATES=<file> W1SS_DATES_OUT=<file> cargo test dates_from_file -- --ignored : "<input>\t<parsed|nil>" per line
    #[test]
    #[ignore]
    fn dates_from_file() {
        let mut out = String::new();
        for l in std::fs::read_to_string(std::env::var("W1SS_DATES").unwrap()).unwrap().lines() {
            out += &format!("{l}\t{}\n", parse_time(l).map(iso_at).unwrap_or("nil".into()));
        }
        std::fs::write(std::env::var("W1SS_DATES_OUT").unwrap(), out).unwrap();
    }
}
