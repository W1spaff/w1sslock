# W1ssLock: Ruby → Rust + Tauri 2 port

Goal: native macOS app (W1ssLock.app), double-click to open, no terminal/server. Every feature of the Ruby app
(`../server.rb`, `../lib/*.rb`) keeps working; frontend `../public` is reused unchanged where possible.

## Architecture (decided)
- Frontend served through the app's own URI scheme `w1ss://localhost/…` (Tauri `register_asynchronous_uri_scheme_protocol`).
  Relative `fetch('/api/…')` in the existing JS therefore reaches Rust directly — no HTTP server, no open port.
  `api.rs` = port of the `/api` router in server.rb (same paths, same JSON).
- Static files embedded with `include_bytes!` from `../../public` (STATIC map in server.rb: `/` → index.html, `/trade` → mt.html, `/login` → login.html…).
- External links (`target=_blank`, TradingView, articles) open in the default browser: injected init script → `/api/open-external`.
- State format identical to Ruby (`serde_json::Value`, `preserve_order`) → data carries over 1:1.
- Data dir: `~/Library/Application Support/com.w1sslock.app/`. First launch copies `~/W1ssLock/data/{state,config,sessions,ticks}.json` + `tls/` (old folder untouched).
- Secrets (`SECRET_KEYS`) live in macOS Keychain (service `com.w1sslock.app`), blanked in config.json. Tests: `W1SS_NO_KEYCHAIN=1`.
- Background threads (std::thread + blocking reqwest), same as Ruby: main loop (news every 180 s, quick_pass, verifier,
  trader, learnlog, strategies, mono, notifier, save), AI worker, translator worker, demo-terminal worker (2 s).
- Window close → hide; app keeps running in the menu bar (tray). Dock click reopens. `caffeinate -i -w <pid>` keeps Mac awake.
- Ollama stays its own LaunchAgent (com.w1sslock.ollama). The Ruby LaunchAgent com.w1sslock.server is replaced at switch-over.
- Phone access (login + HTTPS on 4601) = tiny_http with rustls, started only when enabled, same guard rules.
- Store::with / Store::read take a std Mutex (NOT re-entrant): never call Store methods inside those closures.

## Conventions
- `util::J` trait for Value access (`v.s("k")`, `v.f("k")`, `v.i`, `v.b` = Ruby truthiness, `v.arr("k")`).
- `tr!("Русский текст {n}", n = x)` = `Lab.t`; English from `assets/en_text.json` (exported from lib/i18n.rb — re-export if Ruby texts change).
- Errors shown to the user: `Err(String)` → api returns `{error}` with 400 (like Ruby's rescue).
- Times: `iso()` = Ruby `Lab.iso` ("%Y-%m-%dT%H:%M:%SZ"), `parse_time`, `minutes_since`.

## Status (module → Rust file)
| Ruby | Rust | done |
|---|---|---|
| util.rb | util.rs | ✓ |
| i18n.rb | i18n.rs (+assets/en_text.json) | ✓ |
| store.rb | store.rs (+keychain.rs, migration) | ✓ |
| server.rb (router, payloads) | api.rs, app.rs | ✓ |
| news.rb | news.rs (assets/sources.json) | ✓ |
| analyzer.rb | analyzer.rs (assets/universe.json) | ✓ |
| verifier.rb | verifier.rs | ✓ |
| llm.rb, claude.rb | llm.rs | ✓ |
| translator.rb | translator.rs | ✓ |
| reader.rb | reader.rs | ✓ |
| market.rb | market.rs | ✓ |
| trader.rb (Learner, Trader) | trader.rs | ✓ |
| shadow.rb | shadow.rs | ✓ |
| terminal.rb | terminal.rs | ✓ |
| feed.rb | feed.rs | ✓ |
| broker.rb | broker.rs | ✓ |
| notifier.rb | notifier.rs | ✓ |
| finance.rb (Finance, Rates) | finance.rs | ✓ |
| monobank.rb | monobank.rs | ✓ |
| importer.rb | importer.rs | ✓ |
| fin_assistant.rb | fin_assistant.rs | ✓ |
| research.rb | research.rs | ✓ |
| ledger.rb | ledger.rs | ✓ |
| learnlog.rb | learnlog.rs | ✓ |
| strategies.rb (Strategies, ManualAssets) | strategies.rs | ✓ |
| auth.rb | auth.rs | ✓ |
| tls.rb | tls.rs | ✓ |
| LAN server (server.rb bottom) | lan.rs | ✓ |
| test/*.rb | tests in each module (`cargo test`) | ✓ |

## Tests ported
finance_test (monobank fake, subscriptions, budgets, CSV/XLSX import), strategies_test, notify_test (channels, chat id,
delivery log, retry), auth, broker, terminal, analyzer signal rules, news parsing, Ruby-compatible date parsing.
Not ported as separate tests yet: learning_test (shadow tests, research reader), pipeline/ai_pass/books/i18n/http.
The network is faked through `util::FAKE_HTTP` (see `src/testkit.rs`); notifications use `Notifier.fake`.

## Bundle and install
```bash
cargo build --release --features custom-protocol
# W1ssLock.app/Contents/{MacOS/w1sslock, Info.plist, Resources/icon.icns}; then: codesign --force --deep -s - W1ssLock.app
ditto target/release/bundle/W1ssLock.app /Applications/W1ssLock.app
```
Switch-over (done 2026-12-01): the Ruby LaunchAgent was stopped and moved to `data/old-launchagent/`; Ollama's agent stays.
