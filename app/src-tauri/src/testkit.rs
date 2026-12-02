//! Test helpers: one fake network for every test (the HTTP hook is global), base64 / cp1251 / stored-zip builders.
use serde_json::{json, Value};
use std::sync::{LazyLock, Mutex};

pub const DAY: i64 = 86_400;
pub static NOW: LazyLock<i64> = LazyLock::new(|| chrono::Utc::now().timestamp());
pub static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn install() {
    *crate::util::FAKE_HTTP.lock().unwrap() = Some(router);
}

pub fn fake_txs() -> Vec<Value> {
    let now = *NOW;
    let mut v = vec![
        json!({"id":"g1","time":now-2*DAY,"description":"Сільпо","mcc":5411,"amount":-84_550,"balance":1_000_000,"hold":false}),
        json!({"id":"j1","time":now-3*DAY,"description":"На банку «Відпустка»","mcc":4829,"amount":-500_000,"hold":false}),
        json!({"id":"s1","time":now-4*DAY,"description":"Зарплата ТОВ Ромашка","mcc":4829,"amount":4_500_000,"hold":false}),
        json!({"id":"r1","time":now-5*DAY,"description":"Rozetka","mcc":5732,"amount":129_900,"hold":false}),
        json!({"id":"d1","time":now-6*DAY,"description":"Повернись живим","mcc":4829,"amount":-100_000,"hold":false}),
        json!({"id":"h1","time":now-DAY,"description":"Bolt","mcc":4121,"amount":-15_000,"hold":true}),
    ];
    for i in 0..4 {
        v.push(json!({"id":format!("nf{i}"),"time":now-(5+30*i)*DAY,"description":"Netflix.com","mcc":4899,
                      "amount": if i == 0 { -49_900 } else { -39_900 },"hold":false}));
    }
    v
}

fn router(url: &str, headers: &[(&str, String)]) -> Option<(u16, String)> {
    if url.starts_with("https://api.monobank.ua") {
        CALLS.lock().unwrap().push(url.to_string());
        assert!(headers.iter().any(|(k, v)| *k == "X-Token" && v == "test-token"), "token not sent");
        if url.ends_with("/personal/client-info") {
            return Some((
                200,
                json!({"clientId":"x","name":"Тест Тестович","accounts":[
                {"id":"acc1","balance":1_234_567,"creditLimit":0,"type":"black","currencyCode":980,"maskedPan":["537541******1234"]}],
                "jars":[{"id":"jar1","title":"Відпустка","currencyCode":980,"balance":500_000,"goal":3_000_000}]})
                .to_string(),
            ));
        }
        let re = regex::Regex::new(r"/personal/statement/(\w+)/(\d+)/(\d+)").unwrap();
        if let Some(c) = re.captures(url) {
            let (from, to): (i64, i64) = (c[2].parse().unwrap(), c[3].parse().unwrap());
            let mut items: Vec<Value> = fake_txs()
                .into_iter()
                .filter(|t| {
                    let tm = t["time"].as_i64().unwrap();
                    tm >= from && tm <= to
                })
                .map(|mut t| {
                    t["currencyCode"] = json!(980);
                    t
                })
                .collect();
            items.sort_by_key(|t| -t["time"].as_i64().unwrap());
            return Some((200, Value::Array(items).to_string()));
        }
        return Some((404, "{}".into()));
    }
    if url.starts_with("https://api.telegram.org/") && url.ends_with("/getUpdates") {
        return Some((200, json!({"ok":true,"result":[{"message":{"chat":{"id":987_654,"first_name":"Тест"}}}]}).to_string()));
    }
    let today = chrono::Local::now().date_naive();
    if url.contains("ecb.europa.eu") {
        return Some((200, "KEY,FREQ,TIME_PERIOD,OBS_VALUE\nEST.B,B,2026-11-30,2.5\n".into()));
    }
    if url.contains("fiscaldata") {
        return Some((200, json!({"data":[{"record_date":"2026-10-31","avg_interest_rate_amt":"4.0"}]}).to_string()));
    }
    if url.contains("depo_securities") {
        let d = |n: i64| (today - chrono::Duration::days(n)).format("%Y-%m-%d").to_string();
        return Some((
            200,
            json!([
            {"cpcode":"UA1","val_code":"UAH","auk_proc":16.0,"razm_date":d(20),"pgs_date":"2028-01-01"},
            {"cpcode":"UA0","val_code":"UAH","auk_proc":12.0,"razm_date":d(200),"pgs_date":"2027-01-01"},
            {"cpcode":"UA2","val_code":"USD","auk_proc":4.0,"razm_date":d(100),"pgs_date":"2028-01-01"}])
            .to_string(),
        ));
    }
    None
}

pub fn b64(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for ch in data.chunks(3) {
        let b = [ch[0], *ch.get(1).unwrap_or(&0), *ch.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            out.push(if i <= ch.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Windows-1251 for the letters a Ukrainian bank statement uses
pub fn cp1251(s: &str) -> Vec<u8> {
    s.chars()
        .map(|c| match c {
            'А'..='я' => (c as u32 - 0x410 + 0xC0) as u8,
            'і' => 0xB3,
            'І' => 0xB2,
            'ї' => 0xBF,
            'Ї' => 0xAF,
            'є' => 0xBA,
            'Є' => 0xAA,
            'ґ' => 0xB4,
            'Ґ' => 0xA5,
            c if c.is_ascii() => c as u8,
            c => panic!("no cp1251 for {c}"),
        })
        .collect()
}

fn crc32(d: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in d {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// an uncompressed ("stored") zip, like the Ruby test builds
pub fn zip_stored(files: &[(&str, &str)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    let le16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let le32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    for (name, data) in files {
        let (data, off, crc) = (data.as_bytes(), out.len() as u32, crc32(data.as_bytes()));
        le32(&mut out, 0x04034b50);
        for x in [20u16, 0, 0, 0, 0] {
            le16(&mut out, x);
        }
        le32(&mut out, crc);
        le32(&mut out, data.len() as u32);
        le32(&mut out, data.len() as u32);
        le16(&mut out, name.len() as u16);
        le16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        le32(&mut central, 0x02014b50);
        for x in [20u16, 20, 0, 0, 0, 0] {
            le16(&mut central, x);
        }
        le32(&mut central, crc);
        le32(&mut central, data.len() as u32);
        le32(&mut central, data.len() as u32);
        for x in [name.len() as u16, 0, 0, 0, 0] {
            le16(&mut central, x);
        }
        le32(&mut central, 0);
        le32(&mut central, off);
        central.extend_from_slice(name.as_bytes());
    }
    let cd = out.len() as u32;
    let n = files.len() as u16;
    out.extend_from_slice(&central);
    le32(&mut out, 0x06054b50);
    for x in [0u16, 0, n, n] {
        le16(&mut out, x);
    }
    le32(&mut out, central.len() as u32);
    le32(&mut out, cd);
    le16(&mut out, 0);
    out
}
