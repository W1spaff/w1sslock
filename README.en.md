# W1ssLock — a personal news-trading lab

[Русская версия](README.md)

A macOS app (Rust + Tauri 2). It runs only on your own computer and trades with **virtual money only**. It never
connects to a broker and never places real trades.

## Launching

Double-click **W1ssLock** in Applications (`/Applications/W1ssLock.app`) — no terminal or server needed.
Closing the window does not stop the app: it keeps collecting news and paper-trading, and its icon stays in the
menu bar (where you also find "Demo terminal" and "Quit W1ssLock"). While the app is open, the Mac does not go to
sleep from inactivity (closing a laptop lid still puts it to sleep). To start it at login: System Settings →
General → Login Items → add W1ssLock.

Data: `~/Library/Application Support/com.w1sslock.app` (the log, `w1sslock.log`, is there too). API keys and tokens
are kept in the macOS Keychain (service `com.w1sslock.app`), not in files. A copy of the data is saved once a day in `backups/` (the last 7 days, readable only by you; this includes imported bank transactions). If `state.json` is ever damaged, the app keeps the damaged file aside and starts from the newest backup.

Building from source:

```bash
cd app/src-tauri && cargo build --release --features custom-protocol
```

Then assemble `W1ssLock.app`: `Contents/MacOS/w1sslock` (from `target/release/`), `Contents/Info.plist`,
`Contents/Resources/icon.icns` — and install it:

Sign with a stable identity so macOS keeps the Keychain and Messages permissions across updates (a one-time self-signed "Code Signing" certificate named `W1ssLock Signing` in the login keychain, made with Keychain Access → Certificate Assistant). Without it use `-s -`: every build then asks for the Mac password again.

```bash
codesign --force --deep -s "W1ssLock Signing" W1ssLock.app
ditto W1ssLock.app /Applications/W1ssLock.app
```

## What to connect (Settings tab)

| What | Why | Where to get it |
|---|---|---|
| **Finnhub** key | Real-time US stock prices. Without it no trades are opened | Free: finnhub.io/register |
| **Claude API** key | Full analysis: credibility, type of article, market impact, merging reports of the same event | console.anthropic.com (paid, pay-as-you-go) |

Without a Claude key, a simplified keyword-based analysis is used. Keys are stored only in the macOS Keychain.

## How it works

1. **News** — every 3 minutes, from vetted sources only:
   - official: the Fed, ECB, SEC, Bank of England, EIA;
   - major newsrooms: WSJ, MarketWatch, Financial Times, BBC, CNBC, New York Times, NPR, The Economist;
   - with a Finnhub key, also Reuters, Bloomberg, AP — all other publishers are discarded.
2. **Analysis** — for every story: type of article (official statement / fact / opinion / rumour /
   speculation / old news), credibility 0–100% with an explanation, event type and trading signals.
3. **Fake-news protection** — an event is traded only if:
   - it was published by an official source, **or**
   - at least 2 **independent** outlets reported it (WSJ and MarketWatch have the same owner and count as one)
     within 2 hours;
   - opinions, analysis, rumours and speculation are never used.
4. **Virtual trade** — at the real price, with a 0.1% fee and spread on entry and exit; closed after
   15 minutes, at take-profit (+1.5%) or stop-loss (−1%). News older than 45 minutes is not traded —
   the market has already priced it in.
5. **Learning** — statistics for every rule (event + instrument + direction). Losing rules are scaled
   down and switched off, profitable ones get a larger size. The statistics are passed to Claude with
   every analysis.
6. **Benchmark** — results are always shown next to simply buying the S&P 500 with the same amount.
7. **My portfolio** — your real stocks (entered by hand): current price, daily change, profit/loss in
   dollars and euros. View only.

## Interface language

The **RU / EN** switch in the top-right corner. It changes the language of the whole app, phone notifications,
the log and the texts Claude writes (for new news analyses). Records already saved stay in the language they
were created in.

## Phone notifications (Settings → Phone notifications)

Channels (several at once are fine):
- **Telegram** — recommended. @BotFather → /newbot → paste the token into Settings → send /start to the bot →
  "Find my chat" → "Test".
- **iMessage / Messages** — the Messages app on this Mac sends to your number or Apple ID.
  On the first send macOS asks for permission (Privacy → Automation).
- **WhatsApp** — through the free third-party service CallMeBot (key at callmebot.com; it may be full).

Sent **immediately**, only what matters:
- confirmed news with importance 4–5 out of 5 (rated by Claude) — with sources, signal and link;
- trades with a profit or loss of €25 or more.

**Morning digest** (8:00): what piled up overnight + yesterday's result.
**Evening digest** (23:00, after the US market closes): the day's result, score against the S&P 500, other
trades and importance-3 news. Weekly summary on Saturday, monthly on the 1st.

If something important arrives during "do not disturb", or the hourly notification limit is reached, it goes into
the next digest. All thresholds and times can be changed in Settings. The log of sent messages is there too.

## News feed (News & verification → Feed)

- 30 feeds: official sources, world and Ukrainian newsrooms, economy, technology (+ Reuters, Bloomberg,
  AP via Finnhub).
- Each event is short, grouped by category (world, politics, Ukraine, economy, markets, companies, technology,
  energy, crypto, science) and by importance (important / medium / normal). Reports of the same event from
  different outlets are merged into one card.
- Click a card and the article opens right inside the app (for paywalled sites — a link to the original).
- "Translation / Original": the translation shows the news in the language of the RU / EN switch (the AI writes
  the summary in both languages at once); the original shows it as published. Until a translation exists, the
  card is marked "original".
- Telegram channels are not connected: t.me is blocked on this Mac by a network filter (Cisco Umbrella / OpenDNS).

## Free AI on this Mac (Ollama)

News and transactions are analysed by the open model **Qwen 2.5 7B** through Ollama (`~/Applications/ollama`,
autostart `~/Library/LaunchAgents/com.w1sslock.ollama.plist`, model ~4.7 GB in `~/.ollama`). Free, and analysis
needs no internet. The model writes the summary, category and importance and checks credibility; trading signals
come from transparent rules, because a small model handles them poorly. About 6 stories per ~3 minutes. In
Settings you can switch to the Claude API (paid) or simple rules.

It also works on battery. To save it, below 30% charge (when not plugged in) the model pauses and news is
handled by simple rules; the threshold can be changed in Settings. With the lid closed the Mac sleeps.

## Statistics tab — profit like steps in a fitness app

- **Day / Week / Month / Year** switch and ‹ › arrows for past periods.
- Profit bars (green) and loss bars (red); the dashed line is the average per trading day (per month in "Year" mode).
- Click a bar to see the amount, number of trades, % winners, best and worst trade.
- Cards: today, week, month (with goal), year, all time, average per trading day.
- Records: best and worst day, best week and month, winning-day streaks, % of winning days.
- Monthly results, marked with whether the goal was reached.

Everything is calculated from virtual trades in local time.

## Terminal tab — everything a professional watches

- **Market mood**: calm / normal / panic (from the VIX fear index and the S&P 500). In a panic the app opens trades at half size.
- **World exchanges**: Tokyo, Shanghai, Frankfurt, London, New York — whether each is open now and when it opens or closes (daylight saving time included).
- **Market overview**: indices, 11 sectors, commodities, bonds, countries, crypto — tiles coloured by daily change; top gainers and losers.
- **Economic calendar** (ForexFactory): rates, inflation, employment. From 15 minutes before to 15 minutes after an important US/European release no new trades are opened, and a warning is sent to your phone.
- **Company earnings** (Finnhub, 7 days): on its earnings day a company is not traded on other news.
- **My alerts**: "price above/below" and "word in the news" — delivered via Telegram / iMessage / WhatsApp.
- **Position size calculator**: how much to buy so that hitting the stop loses no more than a given % of capital; reward/risk ratio.
- On "Overview" — the **risk panel** (money in positions, amount at risk down to the stops, daily loss limit, trades today, pause before releases).
- In "Statistics" — **professional metrics**: Sharpe, Sortino, expectancy per trade, max drawdown, results by hour, weekday, instrument and news source; **export of trades and news to CSV** (opens in Excel/Numbers).

## Strategies tab — not just trading

10 strategies each got the same virtual €10,000 on the same day and run on real prices and rates: the news trader (this app), the S&P 500 index, classic 60/40, the permanent portfolio (stocks / long bonds / gold / cash at 25% each), gold, euro cash at the ECB rate (€STR), US Treasury bills (US Treasury average rate), Ukrainian government bonds (OVDP) in hryvnia and in dollars (yield of the latest auction per the National Bank of Ukraine), crypto 50/50. Everything is in euros at the NBU rate — so currency risk is visible (a high hryvnia rate versus a falling hryvnia). Purchase costs and monthly rebalancing are included; dividends and taxes are not. Shown: value, result, max drawdown, annual volatility, interest income, costs and a chart.

**P2P lending, deposits, bonds** — there is no free data on P2P yields, so the app does not model them; instead it tracks your real holdings: "My portfolio" → "Other investments" (platform/bank, currency, amount, rate, dates). Value is estimated from your rate with monthly compounding, in euros at the NBU rate; expected income per month. Resetting the virtual account does not touch this data.

## Accounting tab — bookkeeping for the virtual accounts

For the auto-trader (EUR) and the demo terminal (USD): balance sheet (capital, realised result, gross profit and loss, fees, money in positions, floating result), profit and loss by day / week / month / year, a transaction journal with running balance (deposit → each trade's result before fees → fees and spread), totals by instrument, journal export to CSV. The books are built from the trade records — so they always match the history.

## Learning tab: results, experiments, library, journal

- **Experiments.** Every shadow test records the price path every 3 minutes for an hour, plus the conditions: whether the news was verified, its age, time of day, weekday, market mood, signal confidence, number of outlets. From this data 48 exit strategies (hold 5/15/30/60 min × take-profit none/0.5/1/1.5% × stop-loss none/0.5/1%) are compared, counting one result per news story (one headline on several tickers is one test; another headline on the same ticker and side within an hour rides the same price move and is not counted again — the same rule decides trade size and whether single-source news may be traded). A strategy counts as **proven** only when, on the older two thirds of stories, it has ≥ 30 stories and its whole confidence interval is above zero (the interval is widened because 48 strategies are tried at once), **and** it is still positive on the newest third, which it was not chosen on — then the trader uses it for that event type on its own (it never trades without a stop-loss: emergency stop 3%). What drives the result is shown separately.
- **Reality check** (top of Experiments, and in the weekly and monthly digest). Every news signal also gets a control: the same ticker and direction entered at a random time 1¼–4 hours later (after the news reaction window). "News minus random entry" is what the news itself adds, beyond ordinary drift. Next to it: how far the price had already moved between the story's publication and our entry, versus what was left after entry. The publication price comes from prices the app itself recorded (it quotes the ~20 most-traded tickers every 5 minutes); when there is none, the test is left out of this number.
- **Library.** 34 free research sources (arXiv q-fin, NBER, CEPR, the Fed, NY Fed, Bank of England, ECB, BIS, Alpha Architect, Quantpedia, CXO Advisory, Quantocracy and more) are checked every hour; papers on AI trading are processed first. Search and filters by source, topic and strength of evidence; "Foundations built into the rules" — the research the trading is based on.
- **Learning journal.** Every 10 minutes the app records what changed: which rule was switched off or on, which strategy was adopted or dropped, milestones (100, 500, 1000 tests…).

## How the app learns faster

- **Shadow tests.** Every signal from the news (even when no trade was opened) is checked on real prices: the price at the time of the news and after 5, 15 and 60 minutes, minus fees. Without a price (market closed) the test does not count — nothing is made up. A rule that loses in shadow tests is switched off before any trades; for each event type the holding time that worked best is chosen.
- **Training mode** (Settings → "Virtual trading", on by default): learning runs on all signals via shadow tests (no money). Virtual trades follow the evidence: a new rule trades at a trial size (×0.25), a rule that is negative after fees in tests is switched off, a positive one trades at normal or increased size. Single-source news is traded (at half size) only once shadow tests prove it is positive after fees (≥ 30 tests). Up to 40 trades a day and 15 positions; the daily loss limit still applies.
- **Liquidity-based costs:** large ETFs (SPY, QQQ, GLD, TLT, sector XL…) — 0.03% per side, large stocks — 0.05%, other funds and stocks — from Settings (0.10%), crypto — 0.10% (exchange fee). The same in trades, shadow tests and the books.
- **More signals:** oil sanctions, jobs reports, Chinese stimulus, banking crises, chip export bans, grain, gas, crypto (BTC and ETH trade around the clock), more companies. Questions and explainer articles ("How…", "Why…") produce no signals.
- **Research:** every hour the app checks 34 free research sources, and the local AI summarises each paper's conclusion in its spare time. Paper conclusions do not become rules: the Learning tab shows side by side what the research says and what the app measured itself, and trading changes only based on measurements. Paid books are not downloaded.

More trades ≠ more profit: it is a way to find out faster which rules work. Losing rules switch themselves off.

## Demo terminal /trade — manual trading, like a mobile trading terminal

Open it on this Mac: W1ssLock icon in the menu bar → "Demo terminal" (or "Trading ↗" in the window). From a phone — see "Phone access" below.

- **Virtual money only.** A separate 10,000 USD demo account, not connected to the auto-trader or to real brokers — no real orders are sent.
- **5 sections at the bottom:** Quotes (Bid/Ask, spread, daily change), Charts, Trade (balance, equity, margin, free margin, margin level, positions), History (filters by period, symbol and direction; profit, losses, % winners, average trades), Messages (fills, SL/TP, margin call, stop-out). The left menu has the journal, news, calendar, settings, guide and account reset.
- **Orders:** market, Buy/Sell Limit, Buy/Sell Stop; volume from 0.01 lot; stop-loss and take-profit, and changing them; closing.
- **Safety:** before every order and close — a confirmation screen with margin, position size and the loss at the stop-loss; the server executes only a one-time confirmation (90 s), a second click does nothing; with insufficient margin the order is rejected; if the price has moved more than 0.3% you must confirm again. Margin call at 100%, stop-out at 50%.
- **Leverage like European brokers:** crypto 1:2, stocks 1:5, silver 1:10, gold 1:20, currencies 1:20–1:30. Lot: gold 100 ounces, currencies 100,000, stocks 100 shares, crypto 1 coin.
- **Real prices only:**
  - Binance (no key): BTC, ETH, SOL, BNB, XRP, ADA, DOGE, LTC and PAXG (gold token) — real Bid/Ask and M1…W1 candles.
  - Finnhub (key already set): US stocks and ETFs — the real last price; the spread is estimated (marked "≈"); the app builds candles itself from once-a-minute samples, so history starts from when it was launched.
  - Twelve Data (free key, optional): gold XAUUSD, silver XAGUSD, EURUSD, GBPUSD, AUDUSD. The free tier is 800 requests a day, so only instruments on the chart and in trades are updated often. Without a key these instruments show "no data" and cannot be traded.
- Swaps and commissions are not charged in the demo.

## Phone access (home Wi-Fi)

Off until you turn it on yourself. It can only be set up on the Mac itself: Settings → "Phone access".

1. Set a password (at least 8 characters). Only its hash is stored (PBKDF2-SHA256, 200,000 rounds, its own salt); the password itself is stored nowhere.
2. Click "Enable access from the home network". An address like `https://192.168.x.x:4601/trade` appears — open it on your phone on the same Wi-Fi and log in.
3. The connection is encrypted (HTTPS) with a certificate this Mac created. On first login the phone warns about an unverified certificate — compare the fingerprint in Settings. To make the warning go away for good, install the root certificate on the phone from `https://…:4601/w1sslock-ca.crt` and enable trust for it (iPhone: General → About → Certificate Trust Settings).

Protection: a login lasts 30 days (HttpOnly, Secure, SameSite=Strict cookie; only a hash on disk); 5 wrong passwords block the address for 15 minutes; a new password or the "Log out on all devices" button ends all sessions; the password, network and device list can only be changed from the Mac. The app window on the Mac itself does not ask for a password. Work and guest networks often isolate devices — then it only works at home.

## Market tab — check everything yourself

- List: open positions, instruments with signals in the last 24 hours, your portfolio and favourites.
- For each instrument: a live TradingView chart right in the app, the price, analyst opinions,
  company news from vetted outlets, plus everything the app has seen and done with it
  (news with signals, virtual trades, rule statistics).
- Buttons to external sites: TradingView, Yahoo Finance, Finviz, Investing.com, the company's SEC filings.
- In Settings you can enter a link to your broker with `{ticker}` — an "Open at broker" button appears.
  The app only opens the page; you place trades at the broker yourself.
- Any ticker in the app (in trades, signals, portfolio) is a link that opens that instrument.

The TradingView chart loads from TradingView's site, so TradingView can see which instruments you look at.

## Personal finance (Finance tab)

**monobank** — the official personal API, read-only:
1. Open api.monobank.ua and log in through the monobank app (QR code).
2. Copy the token into Settings → "monobank token".
3. The app loads balances, jars and transaction history (12 months by default). monobank allows
   1 request per minute, so the first load takes about 12 minutes per card.
   After that, new transactions are pulled in every ~5 minutes.

**Sense Bank** — the bank has no personal API. In the bank's app or web banking, generate a statement as
Excel (XLSX) or CSV and upload it under Finance → "Import statement". Once, say which column is the date,
description and amount; the app remembers. Importing again does not create duplicates. PDF is not supported.

What it does:
- categories by merchant code (MCC); transfers between your own cards and banks don't count as spending;
- Claude categorises whatever couldn't be detected automatically (needs a Claude API key);
- any category can be changed — for one transaction or for all with the same description;
- budgets by category, comparison with usual spending, income/spending/savings by month;
- finds subscriptions and recurring payments, warns about price increases;
- total net worth: cards + banks + investments, at the NBU rate;
- "Ask the assistant" — questions about your money in plain language.

All data is stored only in `~/Library/Application Support/com.w1sslock.app` on your computer. Claude receives only
descriptions, amounts, dates and categories — no card numbers, IBANs or tokens.

## Tests

```bash
cd app/src-tauri && cargo test
```

Tests run in a temporary folder on synthetic data; the network (monobank, rates, Telegram) is faked, nothing is sent.

## Important

A target of €200–400 a month on €10,000 is 2–4% a month (27–60% a year), far above the average market
return. The app shows honest statistics; any decision about real investments is yours alone.
