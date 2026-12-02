//! Bank statement import (CSV or Excel .xlsx) for banks without a personal API.
//! The user maps columns once per bank; the mapping is remembered for the next import.
use crate::tr;
use crate::util::*;
use chrono::{Local, TimeZone};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::LazyLock;

pub fn b64decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = vec![];
    let (mut buf, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let Some(v) = val(c) else { continue };
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    out
}

/// rows of trimmed strings
pub fn parse(_filename: &str, base64: &str) -> Result<Vec<Vec<String>>, String> {
    let bin = b64decode(base64);
    if bin.is_empty() {
        return Err(tr!("Файл пустой"));
    }
    if bin.starts_with(b"PK\x03\x04") {
        xlsx_rows(bin)
    } else if bin.starts_with(b"%PDF") {
        Err(tr!("PDF-выписки не поддерживаются: в приложении банка выберите формат Excel (XLSX) или CSV"))
    } else if bin.starts_with(b"\xD0\xCF\x11\xE0") {
        Err(tr!("Старый формат Excel (.xls). Откройте файл и сохраните как .xlsx или .csv"))
    } else {
        Ok(csv_rows(&bin))
    }
}

fn cp1251(bin: &[u8]) -> String {
    const HI: &str = "ЂЃ‚ѓ„…†‡€‰Љ‹ЊЌЋЏђ‘’“”•–—\u{98}™љ›њќћџ\u{a0}ЎўЈ¤Ґ¦§Ё©Є«¬\u{ad}®Ї°±Ііґµ¶·ё№є»јЅѕїАБВГДЕЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯабвгдежзийклмнопрстуфхцчшщъыьэюя";
    let hi: Vec<char> = HI.chars().collect();
    bin.iter().map(|&b| if b < 0x80 { b as char } else { hi.get((b - 0x80) as usize).copied().unwrap_or('?') }).collect()
}

pub fn csv_rows(bin: &[u8]) -> Vec<Vec<String>> {
    let text = match std::str::from_utf8(bin) {
        Ok(t) => t.to_string(),
        Err(_) => cp1251(bin),
    };
    let text = text.trim_start_matches('\u{feff}');
    let first: String = text.lines().take(5).collect::<Vec<_>>().join("\n");
    let sep = [b';', b',', b'\t'].into_iter().max_by_key(|c| first.bytes().filter(|b| b == c).count()).unwrap();
    let mut rdr = csv::ReaderBuilder::new().delimiter(sep).has_headers(false).flexible(true).from_reader(text.as_bytes());
    rdr.records().filter_map(|r| r.ok()).map(|r| r.iter().map(|c| c.trim().to_string()).collect()).collect()
}

// ---------------------------------------------------------------- minimal XLSX reader (same rules as the Ruby app)
static SI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<si>(.*?)</si>").unwrap());
static T: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<t[^>]*>(.*?)</t>").unwrap());
static ROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<row[^>]*>(.*?)</row>").unwrap());
static CELL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<c ([^>]*?)(?:/>|>(.*?)</c>)").unwrap());
static REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"r="([A-Z]+)\d+""#).unwrap());
static TYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"t="(\w+)""#).unwrap());
static V: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<v>(.*?)</v>").unwrap());
static SHEET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^xl/worksheets/sheet(\d+)\.xml$").unwrap());

fn xlsx_rows(bin: Vec<u8>) -> Result<Vec<Vec<String>>, String> {
    let bad = || tr!("Повреждённый файл Excel");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bin)).map_err(|_| bad())?;
    let all_names: Vec<String> = (0..zip.len()).filter_map(|i| zip.by_index(i).ok().and_then(|f| f.name().ok().map(|n| n.to_string()))).collect();
    let mut read = |name: &str| -> Option<String> {
        let mut f = zip.by_name(name).ok()?;
        let mut s = String::new();
        std::io::Read::read_to_string(&mut f, &mut s).ok()?;
        Some(s)
    };
    let shared_xml = read("xl/sharedStrings.xml").unwrap_or_default();
    let xml_text = |s: &str| unescape_html(s);
    let shared: Vec<String> = SI.captures_iter(&shared_xml).map(|c| T.captures_iter(&c[1]).map(|t| xml_text(&t[1])).collect::<String>()).collect();
    let sheet_name = {
        let mut best: Option<(u32, String)> = None;
        for n in &all_names {
            if let Some(c) = SHEET.captures(n) {
                let k: u32 = c[1].parse().unwrap_or(0);
                if best.as_ref().map(|b| k < b.0).unwrap_or(true) {
                    best = Some((k, n.to_string()));
                }
            }
        }
        best.map(|b| b.1).ok_or_else(|| tr!("В файле Excel нет листов"))?
    };
    let sheet = read(&sheet_name).ok_or_else(bad)?;
    Ok(ROW
        .captures_iter(&sheet)
        .map(|r| {
            let mut cells: Vec<String> = vec![];
            for c in CELL.captures_iter(&r[1]) {
                let attrs = &c[1];
                let inner = c.get(2).map(|m| m.as_str()).unwrap_or("");
                let col =
                    REF.captures(attrs).map(|m| m[1].bytes().fold(0usize, |a, ch| a * 26 + (ch - b'A' + 1) as usize) - 1).unwrap_or(cells.len());
                let v = V.captures(inner).map(|m| m[1].to_string());
                let val = match TYPE.captures(attrs).map(|m| m[1].to_string()).as_deref() {
                    Some("s") => shared.get(v.as_deref().unwrap_or("0").parse::<usize>().unwrap_or(0)).cloned().unwrap_or_default(),
                    Some("inlineStr") => xml_text(&T.captures_iter(inner).map(|t| t[1].to_string()).collect::<String>()),
                    _ => xml_text(&v.unwrap_or_default()),
                };
                if cells.len() <= col {
                    cells.resize(col + 1, String::new());
                }
                cells[col] = val.trim().to_string();
            }
            cells
        })
        .collect())
}

fn fstr(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

// ---------------------------------------------------------------- mapping helpers
static HEADER_WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)дата|date|сума|сумма|amount|опис|описание").unwrap());

pub fn guess_header(rows: &[Vec<String>]) -> usize {
    rows.iter().take(30).position(|r| r.iter().filter(|c| !c.is_empty()).count() >= 3 && r.iter().any(|c| HEADER_WORDS.is_match(c))).unwrap_or(0)
}

static AMT_KEEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\d,.\-−+]").unwrap());

pub fn parse_amount(s: Option<&str>) -> Option<f64> {
    let s = s?;
    let t: String = s.chars().filter(|c| !c.is_whitespace() && *c != '\u{a0}').collect();
    let mut t = AMT_KEEP.replace_all(&t, "").replace('−', "-");
    if t.is_empty() || !t.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    if t.contains(',') && t.contains('.') {
        t = if t.rfind(',') > t.rfind('.') { t.replace('.', "").replace(',', ".") } else { t.replace(',', "") };
    } else if t.contains(',') {
        t = t.replace(',', ".");
    }
    t.parse().ok()
}

static SERIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{5}(\.\d+)?$").unwrap());
static DMY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{1,2})[./-](\d{1,2})[./-](\d{2,4})(?:[ T,]+(\d{1,2}):(\d{2})(?::(\d{2}))?)?").unwrap());
static YMD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})(?:[ T](\d{2}):(\d{2})(?::(\d{2}))?)?").unwrap());

fn local_ts(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<i64> {
    Local.with_ymd_and_hms(y, mo, d, h, mi, s).earliest().map(|t| t.timestamp())
}

pub fn parse_date(s: Option<&str>) -> Option<i64> {
    let s = s?.trim();
    if s.is_empty() {
        return None;
    }
    if SERIAL.is_match(s) {
        let f: f64 = s.parse().ok()?;
        let base = chrono::Utc.with_ymd_and_hms(1899, 12, 30, 0, 0, 0).unwrap().timestamp();
        let off = Local::now().offset().local_minus_utc() as i64;
        return Some(base + (f * 86_400.0).round() as i64 - off);
    }
    let g = |c: &regex::Captures, i: usize| c.get(i).map(|m| m.as_str().parse::<u32>().unwrap_or(0)).unwrap_or(0);
    if let Some(c) = DMY.captures(s) {
        let mut y = g(&c, 3) as i32;
        if y < 100 {
            y += 2000;
        }
        return local_ts(y, g(&c, 2), g(&c, 1), g(&c, 4), g(&c, 5), g(&c, 6));
    }
    if let Some(c) = YMD.captures(s) {
        return local_ts(g(&c, 1) as i32, g(&c, 2), g(&c, 3), g(&c, 4), g(&c, 5), g(&c, 6));
    }
    None
}

static CUR3: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z]{3}$").unwrap());
static MCC4: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}$").unwrap());

/// mapping: { header_row, date, description, amount | (debit, credit), currency?, mcc?, bank, account, account_currency, expenses_positive }
pub fn build_transactions(rows: &[Vec<String>], mapping: &Value) -> (Vec<Value>, usize) {
    let h = num(mapping.get("header_row").unwrap_or(&Value::Null)) as usize;
    let col = |r: &Vec<String>, k: &str| -> Option<String> {
        let m = mapping
            .get(k)
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                x => x.to_string(),
            })
            .unwrap_or_default();
        if m.is_empty() {
            return None;
        }
        r.get(m.parse::<usize>().unwrap_or(0)).cloned()
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut skipped = 0;
    let mut txs = vec![];
    for r in rows.iter().skip(h + 1) {
        if r.iter().all(|c| c.is_empty()) {
            continue;
        }
        let time = parse_date(col(r, "date").as_deref());
        let mut amount = if mapping.s("amount").is_empty() && !mapping.get("amount").map(|v| v.is_number()).unwrap_or(false) {
            Some(parse_amount(col(r, "credit").as_deref()).unwrap_or(0.0).abs() - parse_amount(col(r, "debit").as_deref()).unwrap_or(0.0).abs())
        } else {
            parse_amount(col(r, "amount").as_deref())
        };
        if mapping.b("expenses_positive") {
            amount = amount.map(|a| -a);
        }
        let (Some(time), Some(amount)) = (time, amount.filter(|a| *a != 0.0)) else {
            skipped += 1;
            continue;
        };
        let desc = col(r, "description").unwrap_or_default();
        let base = format!("{}|{time}|{}|{desc}", mapping.s("account"), ruby_float(amount));
        let n = seen.entry(base.clone()).or_insert(0);
        *n += 1;
        let cur = col(r, "currency").filter(|c| CUR3.is_match(c)).unwrap_or_else(|| mapping.s("account_currency"));
        let mcc = col(r, "mcc").filter(|c| MCC4.is_match(c)).map(|c| json!(c.parse::<i64>().unwrap())).unwrap_or(Value::Null);
        txs.push(json!({
            "id": format!("imp:{}", id_for(&format!("{base}{n}"))), "account": format!("imp:{}", id_for(&mapping.s("account"))),
            "bank": mapping.get("bank"), "time": time, "amount": round(amount, 2), "currency": cur, "description": desc, "mcc": mcc, "hold": false
        }));
    }
    (txs, skipped)
}

/// Float#to_s as Ruby prints it, so import ids stay identical to the ones the Ruby version produced
fn ruby_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e16 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amounts_dates_csv() {
        assert_eq!(parse_amount(Some("1 234,56")), Some(1234.56));
        assert_eq!(parse_amount(Some("-1.234,50 грн")), Some(-1234.5));
        assert_eq!(parse_amount(Some("−45.00")), Some(-45.0));
        assert_eq!(parse_amount(Some("abc")), None);
        let t = parse_date(Some("05.03.2026 14:30")).unwrap();
        assert_eq!(crate::finance::local_fmt(t, "%Y-%m-%d %H:%M"), "2026-03-05 14:30");
        assert!(parse_date(Some("2026-03-05")).is_some());
        let rows = csv_rows("Дата;Опис;Сума\n01.02.2026;Сільпо;-120,50\n02.02.2026;Зарплата;15000\n".as_bytes());
        assert_eq!(guess_header(&rows), 0);
        let (tx, skipped) = build_transactions(
            &rows,
            &json!({"header_row": 0, "date": "0", "description": "1", "amount": "2", "account": "Sense", "account_currency": "UAH", "bank": "sense"}),
        );
        assert_eq!((tx.len(), skipped), (2, 0));
        assert_eq!(tx[0].f("amount"), -120.5);
        let cp = csv_rows(&[0xC4, 0xE0, 0xF2, 0xE0, b';', b'1']);
        assert_eq!(cp[0][0], "Дата");
        assert_eq!(b64decode("0J/RgNC40LLQtdGC"), "Привет".as_bytes());
    }
}
