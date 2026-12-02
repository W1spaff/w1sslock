//! Personal accounting: categories, own-transfer detection, budgets,
//! subscriptions, NBU rates and the AI helper. Money in major units, base currency UAH.
use crate::llm;
use crate::store::Store;
use crate::tr;
use crate::util::*;
use chrono::{Local, TimeZone};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

pub fn currency(code: i64) -> Option<&'static str> {
    Some(match code {
        980 => "UAH",
        840 => "USD",
        978 => "EUR",
        985 => "PLN",
        826 => "GBP",
        756 => "CHF",
        _ => return None,
    })
}

pub const CATEGORIES: &[&str] = &[
    "Продукты",
    "Кафе и рестораны",
    "Транспорт",
    "Такси",
    "Авто и топливо",
    "Коммунальные услуги",
    "Связь и интернет",
    "Подписки и цифровое",
    "Здоровье и аптеки",
    "Одежда и обувь",
    "Электроника",
    "Дом и ремонт",
    "Покупки и маркетплейсы",
    "Доставка и почта",
    "Развлечения и спорт",
    "Путешествия",
    "Образование и книги",
    "Красота",
    "Наличные",
    "Переводы людям",
    "Донаты и благотворительность",
    "Налоги и госуслуги",
    "Инвестиции",
    "Комиссии банка",
    "Другое",
    "Доход",
    "Между своими счетами",
];
pub const NON_SPENDING: &[&str] = &["Доход", "Между своими счетами"];

static MCC: LazyLock<HashMap<i64, &'static str>> = LazyLock::new(|| {
    let table: &[(&str, &[i64])] = &[
        ("Продукты", &[5411, 5412, 5422, 5441, 5451, 5462, 5499, 5331]),
        ("Кафе и рестораны", &[5811, 5812, 5813, 5814]),
        ("Транспорт", &[4111, 4112, 4131, 4784, 4789]),
        ("Такси", &[4121]),
        ("Авто и топливо", &[5541, 5542, 5983, 5172, 7523, 7538, 7542, 5531, 5532, 5533, 7512, 7531, 7534, 7535]),
        ("Коммунальные услуги", &[4900]),
        ("Связь и интернет", &[4812, 4814, 4816]),
        ("Подписки и цифровое", &[4899, 5815, 5816, 5817, 5818, 5735, 7372, 5968]),
        ("Здоровье и аптеки", &[5912, 5122, 5047, 8011, 8021, 8031, 8041, 8042, 8043, 8049, 8050, 8062, 8071, 8099]),
        ("Одежда и обувь", &[5611, 5621, 5631, 5641, 5651, 5655, 5661, 5681, 5691, 5699, 5137, 5139, 5948]),
        ("Электроника", &[5732, 5734, 5045, 5946, 5065]),
        ("Дом и ремонт", &[5200, 5211, 5231, 5251, 5261, 5712, 5713, 5714, 5718, 5719, 5722, 5950, 7349]),
        ("Покупки и маркетплейсы", &[5300, 5309, 5310, 5311, 5399, 5999, 5964, 5965, 5969, 5947, 5992, 5995]),
        ("Доставка и почта", &[4215, 9402]),
        ("Развлечения и спорт", &[7832, 7841, 7922, 7929, 7932, 7933, 7941, 7991, 7992, 7993, 7994, 7995, 7996, 7997, 7998, 7999, 5945, 5940, 5941]),
        ("Путешествия", &[4411, 4511, 4722, 7011, 7012, 4582]),
        ("Образование и книги", &[8211, 8220, 8241, 8244, 8249, 8299, 5942, 5943, 5192]),
        ("Красота", &[7230, 7297, 7298, 5977]),
        ("Наличные", &[6010, 6011]),
        ("Переводы людям", &[4829, 6538]),
        ("Донаты и благотворительность", &[8398, 8661]),
        ("Налоги и госуслуги", &[9211, 9222, 9223, 9311, 9399]),
        ("Инвестиции", &[6211]),
    ];
    let mut m = HashMap::new();
    for (cat, codes) in table {
        for c in *codes {
            m.insert(*c, *cat);
        }
    }
    for c in (3000..=3350).chain(3501..=3999) {
        m.insert(c, "Путешествия");
    }
    m
});

pub fn mcc_category(mcc: i64) -> Option<&'static str> {
    MCC.get(&mcc).copied()
}

static OWN_TRANSFER: LazyLock<Regex> = LazyLock::new(|| {
    let words = [
        "на банку",
        "з банки",
        "поповнення банки",
        "на чорну картку",
        "з чорної картки",
        "на білу картку",
        "з білої картки",
        "між власними",
        "переказ між",
        "на свою картку",
        "зі своєї картки",
        "own account",
        "between own",
        "обмін валют",
        "купівля валют",
        "продаж валют",
        "конвертація",
    ];
    Regex::new(&format!(r"(?i)\A({})", words.join("|"))).unwrap()
});
static INCOME_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(зарплат|заробітн|salary|аванс|кешбек|cashback|відсотки|проценты|dividend|дивіденд|повернення коштів від)").unwrap()
});
static DONATION_WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(повернись живим|prytula|притул|come back alive|united24|savelife|збір|на дрон|зсу|донат)").unwrap());
static P2P_WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(переказ|перевод|transfer|від:|кому:)").unwrap());
static FEE_WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(комісі|commission|fee\b)").unwrap());
static NORM_A: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9*#№]+").unwrap());
static NORM_B: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\s]").unwrap());

fn mcc_of(tx: &Value) -> Option<i64> {
    match tx.get("mcc") {
        None | Some(Value::Null) => None,
        Some(v) => Some(num(v) as i64),
    }
}

/// (category, source)
pub fn categorize(tx: &Value, rules: &Map<String, Value>) -> (String, &'static str) {
    let key = norm_desc(&tx.s("description"));
    if let Some(r) = rules.get(&key).filter(|r| truthy(r)) {
        return (r.as_str().unwrap_or("Другое").to_string(), "rule");
    }
    let d = format!("{} {}", tx.s("description"), tx.s("comment"));
    if OWN_TRANSFER.is_match(&d) {
        return ("Между своими счетами".into(), "auto");
    }
    if DONATION_WORDS.is_match(&d) {
        return ("Донаты и благотворительность".into(), "auto");
    }
    let mcc = mcc_of(tx);
    if tx.f("amount") > 0.0 {
        if INCOME_WORDS.is_match(&d) || mcc.is_none() || [4829, 6538, 6012, 0].contains(&mcc.unwrap()) {
            return ("Доход".into(), "auto");
        }
        // a positive amount with a shop MCC is a refund: keep it in the shop's category so it reduces spending
        return (mcc_category(mcc.unwrap()).unwrap_or("Доход").into(), "mcc");
    }
    if let Some(c) = mcc.and_then(mcc_category) {
        return (c.into(), "mcc");
    }
    if P2P_WORDS.is_match(&d) {
        return ("Переводы людям".into(), "auto");
    }
    if FEE_WORDS.is_match(&d) {
        return ("Комиссии банка".into(), "auto");
    }
    ("Другое".into(), "none")
}

pub fn norm_desc(s: &str) -> String {
    let a = NORM_A.replace_all(&s.to_lowercase(), " ").to_string();
    let b = NORM_B.replace_all(&a, " ").to_string();
    b.split_whitespace().take(4).collect::<Vec<_>>().join(" ")
}

pub fn spending(tx: &Value) -> bool {
    !NON_SPENDING.contains(&tx.s("category").as_str())
}

pub fn local_fmt(epoch: i64, f: &str) -> String {
    Local.timestamp_opt(epoch, 0).single().map(|t| t.format(f).to_string()).unwrap_or_default()
}

pub fn month_of(tx: &Value) -> String {
    local_fmt(tx.i("time"), "%Y-%m")
}

pub fn to_uah(amount: f64, currency: &str, rates: &HashMap<String, f64>) -> f64 {
    if currency.is_empty() || currency == "UAH" {
        return amount;
    }
    amount * rates.get(currency).copied().unwrap_or(1.0)
}

fn uah(t: &Value, rates: &HashMap<String, f64>) -> f64 {
    to_uah(t.f("amount"), &t.s("currency"), rates)
}

// ---------------------------------------------------------------- analytics
pub fn summary(fin: &Value, rates: &HashMap<String, f64>, month: &str) -> Value {
    let all = fin.arr("transactions");
    let txs: Vec<&Value> = all.iter().filter(|t| !t.b("hold") || t.f("amount") > 0.0).collect();
    let mut months: Vec<String> = txs.iter().map(|t| month_of(t)).collect();
    months.sort();
    months.dedup();
    let months: Vec<String> = months.iter().rev().take(12).rev().cloned().collect();
    let by_month: Vec<Value> = months
        .iter()
        .map(|m| {
            let ts: Vec<&&Value> = txs.iter().filter(|t| &month_of(t) == m).collect();
            let spend = -ts.iter().filter(|t| spending(t)).map(|t| uah(t, rates)).sum::<f64>();
            let income: f64 = ts.iter().filter(|t| t.s("category") == "Доход").map(|t| uah(t, rates)).sum();
            json!({ "month": m, "spending": round(spend, 2), "income": round(income, 2), "saved": round(income - spend, 2) })
        })
        .collect();
    let cur: Vec<&&Value> = txs.iter().filter(|t| month_of(t) == month).collect();
    let mut cats: Vec<(String, f64)> = vec![];
    let add = |v: &mut Vec<(String, f64)>, k: String, x: f64| match v.iter_mut().find(|(c, _)| *c == k) {
        Some((_, a)) => *a += x,
        None => v.push((k, x)),
    };
    for t in cur.iter().filter(|t| spending(t)) {
        add(&mut cats, t.s("category"), -uah(t, rates));
    }
    let prev_months: Vec<String> = {
        let p: Vec<String> = months.iter().filter(|m| m.as_str() < month).cloned().collect();
        p.iter().rev().take(3).rev().cloned().collect()
    };
    let mut avg: HashMap<String, f64> = HashMap::new();
    for t in txs.iter().filter(|t| prev_months.contains(&month_of(t)) && spending(t)) {
        *avg.entry(t.s("category")).or_insert(0.0) -= uah(t, rates);
    }
    let budgets_cfg = fin.get("budgets").and_then(|b| b.as_object()).cloned().unwrap_or_default();
    let mut by_cat: Vec<Value> = cats
        .iter()
        .map(|(c, v)| {
            let a = if prev_months.is_empty() { Value::Null } else { fnum(round(avg.get(c).copied().unwrap_or(0.0) / prev_months.len() as f64, 2)) };
            json!({ "category": c, "amount": round(*v, 2), "avg_3m": a, "budget": budgets_cfg.get(c) })
        })
        .collect();
    by_cat.sort_by(|a, b| b.f("amount").partial_cmp(&a.f("amount")).unwrap());
    let mut budgets: Vec<Value> = budgets_cfg
        .iter()
        .map(|(c, limit)| {
            let spent = cats.iter().find(|(k, _)| k == c).map(|(_, v)| *v).unwrap_or(0.0);
            let l = num(limit);
            json!({ "category": c, "limit": limit, "spent": round(spent, 2), "pct": if l > 0.0 { fnum(round(spent / l * 100.0, 1)) } else { Value::Null } })
        })
        .collect();
    budgets.sort_by(|a, b| b.f("pct").partial_cmp(&a.f("pct")).unwrap());
    let mut merchants: Vec<(String, f64, i64)> = vec![];
    for t in cur.iter().filter(|t| spending(t) && t.f("amount") < 0.0) {
        let name: String = t.s("description").trim().chars().take(60).collect();
        let x = -uah(t, rates);
        match merchants.iter_mut().find(|(n, _, _)| *n == name) {
            Some(m) => {
                m.1 += x;
                m.2 += 1
            }
            None => merchants.push((name, x, 1)),
        }
    }
    merchants.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    let top: Vec<Value> = merchants.iter().take(12).map(|(n, a, c)| json!({ "amount": round(*a, 2), "count": c, "name": n })).collect();
    let cur_row = by_month.iter().find(|x| x.s("month") == month).cloned().unwrap_or(json!({ "spending": 0, "income": 0, "saved": 0 }));
    json!({
        "month": month, "months": by_month, "spending": cur_row["spending"], "income": cur_row["income"], "saved": cur_row["saved"],
        "by_category": by_cat, "budgets": budgets, "top_merchants": top,
        "uncategorized": all.iter().filter(|t| t.s("category") == "Другое").count()
    })
}

/// Recurring payments: same merchant in 3+ months (or 2 months ~30 days apart) with similar amounts.
pub fn subscriptions(fin: &Value, rates: &HashMap<String, f64>) -> Vec<Value> {
    let now = chrono::Utc::now().timestamp();
    let since = now - 200 * 86_400;
    let mut groups: Vec<(String, Vec<Value>)> = vec![];
    for t in fin.arr("transactions") {
        if !(t.f("amount") < 0.0 && t.i("time") >= since && spending(&t) && t.s("category") != "Переводы людям") {
            continue;
        }
        let k = norm_desc(&t.s("description"));
        match groups.iter_mut().find(|(g, _)| *g == k) {
            Some((_, v)) => v.push(t),
            None => groups.push((k, vec![t])),
        }
    }
    let mut out: Vec<Value> = vec![];
    for (key, mut ts) in groups {
        if key.is_empty() {
            continue;
        }
        ts.sort_by_key(|t| t.i("time"));
        let mut months: Vec<String> = ts.iter().map(month_of).collect();
        months.dedup();
        let mut mu = months.clone();
        mu.sort();
        mu.dedup();
        let months_n = mu.len();
        if months_n < 2 || ts.len() > months_n + 1 {
            continue;
        }
        let amounts: Vec<f64> = ts.iter().map(|t| -uah(t, rates)).collect();
        let mut sorted = amounts.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let med = sorted[sorted.len() / 2];
        let similar = amounts.iter().filter(|a| (*a - med).abs() <= med * 0.15 + 1.0).count();
        if similar < 2.max((amounts.len() as f64 * 0.7).ceil() as usize) {
            continue;
        }
        let gaps: Vec<f64> = ts.windows(2).map(|w| (w[1].i("time") - w[0].i("time")) as f64 / 86_400.0).collect();
        let monthly = gaps.iter().filter(|g| (25.0..=35.0).contains(*g)).count() >= 1.max(gaps.len() / 2);
        if !(monthly || months_n >= 3) {
            continue;
        }
        let last = &ts[ts.len() - 1];
        let prev = &ts[ts.len() - 2];
        let la = -uah(last, rates);
        let pa = -uah(prev, rates);
        if now - last.i("time") > 45 * 86_400 {
            continue; // stale
        }
        out.push(json!({
            "name": last.s("description"), "category": last.s("category"), "last_amount": round(la, 2), "previous_amount": round(pa, 2),
            "price_change_pct": if pa > 0.0 && (la - pa).abs() > 0.5 { fnum(round((la / pa - 1.0) * 100.0, 1)) } else { Value::Null },
            "last_date": local_fmt(last.i("time"), "%d.%m.%Y"), "next_expected": local_fmt(last.i("time") + 30 * 86_400, "%d.%m.%Y"),
            "months_seen": months_n, "yearly_cost": round(med * 12.0, 2), "stale": false
        }));
    }
    out.sort_by(|a, b| b.f("yearly_cost").partial_cmp(&a.f("yearly_cost")).unwrap());
    out
}

// ---------------------------------------------------------------- NBU rates (UAH per unit), refreshed every 6 h
pub struct Rates {
    inner: Mutex<(HashMap<String, f64>, i64, Option<String>)>,
}

impl Default for Rates {
    fn default() -> Self {
        Self::new()
    }
}

impl Rates {
    pub fn new() -> Self {
        Rates { inner: Mutex::new((HashMap::from([("UAH".to_string(), 1.0)]), 0, None)) }
    }

    pub fn with_fixed(r: HashMap<String, f64>) -> Self {
        Rates { inner: Mutex::new((r, i64::MAX / 2, None)) }
    }

    pub fn get(&self) -> HashMap<String, f64> {
        let now = chrono::Utc::now().timestamp();
        let stale = now - self.inner.lock().unwrap().1 > 6 * 3600;
        if stale {
            let (code, d) = get_json("https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json", &[]);
            let mut g = self.inner.lock().unwrap();
            match d.as_array().filter(|_| code == 200) {
                Some(arr) => {
                    for x in arr {
                        if x.has("cc") && x.has("rate") {
                            g.0.insert(x.s("cc"), x.f("rate"));
                        }
                    }
                    g.2 = arr.first().map(|x| x.s("exchangedate"));
                    g.1 = now;
                }
                None => g.1 = now - 6 * 3600 + 600, // retry in 10 min
            }
        }
        self.inner.lock().unwrap().0.clone()
    }

    #[cfg(test)]
    pub fn set(&self, r: HashMap<String, f64>) {
        self.inner.lock().unwrap().0 = r;
    }

    pub fn date(&self) -> Option<String> {
        self.inner.lock().unwrap().2.clone()
    }
}

// ---------------------------------------------------------------- AI helper
const BATCH: usize = 60;

pub struct FinanceAssistant {
    store: Arc<Store>,
    rates: Arc<Rates>,
}

impl FinanceAssistant {
    pub fn new(store: Arc<Store>, rates: Arc<Rates>) -> Self {
        FinanceAssistant { store, rates }
    }

    /// background: categorize up to BATCH "Другое" merchants per run
    pub fn categorize_pending(&self) -> usize {
        if !llm::available(&self.store) {
            return 0;
        }
        let pending: Vec<Value> = self.store.read(|s| {
            s["finance"].arr("transactions").into_iter().filter(|t| t.s("category") == "Другое" && t.s("category_source") != "claude-tried").collect()
        });
        if pending.is_empty() {
            return 0;
        }
        let mut groups: Vec<(String, Value)> = vec![];
        for t in pending {
            let k = norm_desc(&t.s("description"));
            if !groups.iter().any(|(g, _)| *g == k) {
                groups.push((k, t));
            }
        }
        groups.truncate(if llm::is_local(&self.store) { 25 } else { BATCH });
        let items: Vec<Value> = groups
            .iter()
            .map(|(k, t)| {
                json!({ "key": k, "description": t.s("description"), "comment": t.s("comment").chars().take(80).collect::<String>(),
                                   "amount": t["amount"], "currency": t["currency"], "mcc": t["mcc"] })
            })
            .collect();
        let schema = json!({
            "type": "object",
            "properties": { "items": { "type": "array", "items": {
                "type": "object", "properties": { "key": { "type": "string" }, "category": { "type": "string", "enum": CATEGORIES } },
                "required": ["key", "category"], "additionalProperties": false } } },
            "required": ["items"], "additionalProperties": false
        });
        let system =
            "You categorize Ukrainian personal bank transactions (monobank, Sense Bank). Descriptions are usually Ukrainian merchant names. \
                      Pick the single best category from the allowed list. Use 'Між своими'-style own transfers -> 'Между своими счетами', \
                      salary/incoming payments -> 'Доход', person-to-person transfers -> 'Переводы людям', and 'Другое' only if truly unclear.";
        let res = llm::ask(&self.store, system, &Value::Array(items).to_string(), Some(&schema), "low", 4000)
            .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()));
        let result: HashMap<String, String> = match res {
            Ok(v) => v.arr("items").iter().map(|i| (i.s("key"), i.s("category"))).collect(),
            Err(e) => {
                self.store.status("claude", json!({ "error": e }));
                return 0;
            }
        };
        let keys: Vec<String> = groups.into_iter().map(|(k, _)| k).collect();
        let changed = self.store.with(|s| {
            let mut changed = 0;
            for t in arr_mut(&mut s["finance"], "transactions").iter_mut() {
                if t.s("category") != "Другое" || t.s("category_source") == "claude-tried" {
                    continue;
                }
                let key = norm_desc(&t.s("description"));
                if !keys.contains(&key) {
                    continue;
                }
                match result.get(&key) {
                    Some(c) if c != "Другое" && CATEGORIES.contains(&c.as_str()) => {
                        t["category"] = json!(c);
                        t["category_source"] = json!("claude");
                        changed += 1;
                    }
                    _ => t["category_source"] = json!("claude-tried"),
                }
            }
            changed
        });
        if changed > 0 {
            log(tr!("Claude разнёс по категориям {n} операций", n = changed));
        }
        changed
    }

    pub fn answer(&self, question: &str) -> Result<String, String> {
        let rates = self.rates.get();
        let local = llm::is_local(&self.store);
        let context = self.store.read(|s| {
            let fin = &s["finance"];
            let month = Local::now().format("%Y-%m").to_string();
            let sm = summary(fin, &rates, &month);
            let mut by_cat_month: std::collections::BTreeMap<String, Map<String, Value>> = Default::default();
            for t in fin.arr("transactions") {
                if !spending(&t) {
                    continue;
                }
                let e = by_cat_month.entry(month_of(&t)).or_default();
                let cur = e.get(&t.s("category")).map(num).unwrap_or(0.0);
                e.insert(t.s("category"), json!(cur - uah(&t, &rates)));
            }
            let n = by_cat_month.len();
            let spend: Map<String, Value> = by_cat_month
                .into_iter()
                .skip(n.saturating_sub(12))
                .map(|(m, c)| (m, Value::Object(c.into_iter().map(|(k, v)| (k, json!(num(&v).round()))).collect())))
                .collect();
            let nbu: Map<String, Value> = ["USD", "EUR", "PLN"].iter().filter_map(|c| rates.get(*c).map(|r| (c.to_string(), json!(r)))).collect();
            json!({
                "today": Local::now().format("%Y-%m-%d").to_string(), "base_currency": "UAH", "nbu_rates": nbu,
                "accounts": fin.arr("accounts").iter().map(|a| slice(a, &["name", "kind", "currency", "balance", "goal"])).collect::<Vec<_>>(),
                "monthly_totals": sm["months"], "spending_by_month_and_category": spend, "budgets_this_month": sm["budgets"],
                "subscriptions": subscriptions(fin, &rates).into_iter().take(30).collect::<Vec<_>>(),
                "recent_transactions": fin.arr("transactions").iter().take(if local { 120 } else { 400 }).map(|t| json!([
                    local_fmt(t.i("time"), "%Y-%m-%d"), t["amount"], t["currency"], t.s("description").chars().take(50).collect::<String>(), t["category"]
                ])).collect::<Vec<_>>(),
                "investments": s.arr("holdings").iter().map(|h| slice(h, &["ticker", "qty", "buy_price"])).collect::<Vec<_>>()
            })
        });
        let system = "You are a careful personal accounting assistant. Answer in the language of the question (usually Russian or Ukrainian), concisely, \
                      with concrete numbers from the data. Amounts are in UAH unless stated. Negative transaction amounts are expenses. \"Между своими счетами\" \
                      are transfers between own accounts and are not spending. If the data cannot answer the question, say what is missing. Do not give \
                      investment advice; you may explain spending patterns and point out where money goes.";
        llm::ask(&self.store, system, &format!("Data:\n{context}\n\nQuestion: {question}"), None, "medium", 8000)
    }
}
