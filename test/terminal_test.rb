# Tests for the trading terminal: world sessions, market mood, trading pauses around big releases and
# earnings, half size in panic, own price/keyword alerts and economic-release alerts.
# Run: ruby test/terminal_test.rb   (temporary data folder, no network)
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-terminal-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/news'
require_relative '../lib/analyzer'
require_relative '../lib/verifier'
require_relative '../lib/market'
require_relative '../lib/trader'
require_relative '../lib/notifier'
require_relative '../lib/terminal'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end

# Prices are set by the test; every quote is "fresh" (exchange open).
class FakeMarket
  attr_accessor :prices
  def initialize; @prices = {}; end
  def quote(t)
    p = @prices[t] || [100.0, 100.0]
    { 'price' => p[0], 'prev_close' => p[1], 'fresh' => true }
  end
  def available?; true; end
  def demo?; false; end
  def finnhub(*); nil; end
end

# Terminal with a hand-written calendar (no network)
class FakeTerminal < Lab::Terminal
  attr_accessor :events, :earn, :fake_regime
  def economic(force: false); @events || []; end
  def earnings; @earn || []; end
  def regime; @fake_regime || super; end
end

store = Lab::Store.new
store.update_config('ai_engine' => 'rules', 'position_size_eur' => 1000, 'max_premove_pct' => 50, 'min_confidence' => 0.1,
                    'notify_telegram' => false, 'notify_whatsapp' => false, 'notify_imessage' => false)
market = FakeMarket.new
term = FakeTerminal.new(store, market)
learner = Lab::Learner.new(store)
trader = Lab::Trader.new(store, market, learner)
trader.terminal = term

# ---------------------------------------------------------------- world sessions and mood
s = term.sessions
check 'five world exchanges listed', s.map { |x| x['name'] } == %w[Токио Шанхай Франкфурт Лондон Нью-Йорк]
check 'each session has an open flag and local time', s.all? { |x| [true, false].include?(x['open']) && x['local_time'] =~ /\A\d\d:\d\d\z/ }
# New York: 15:00 UTC on Wed 15 Jul 2026 (summer time) = 11:00 local -> open
ny = term.send(:utc_offset, 'us', Time.utc(2026, 7, 15, 15)) / 3600
check 'New York summer offset is UTC-4', ny == -4
check 'New York winter offset is UTC-5', term.send(:utc_offset, 'us', Time.utc(2026, 12, 1, 15)) / 3600 == -5
check 'Frankfurt summer offset is UTC+2', term.send(:utc_offset, 'eu', Time.utc(2026, 7, 15)) / 3600 == 2
check 'London winter offset is UTC+0', term.send(:utc_offset, 'uk', Time.utc(2026, 12, 1)).zero?

plain = Lab::Terminal.new(store, market)
market.prices = { 'VIXY' => [110.0, 100.0], 'SPY' => [99.0, 100.0] }
check 'fear gauge +10% -> stress', plain.regime == 'stress'
plain = Lab::Terminal.new(store, market)
market.prices = { 'VIXY' => [95.0, 100.0], 'SPY' => [101.0, 100.0] }
check 'fear gauge falling and market up -> calm', plain.regime == 'calm'
plain = Lab::Terminal.new(store, market)
market.prices = { 'VIXY' => [101.0, 100.0], 'SPY' => [97.5, 100.0] }
check 'S&P 500 -2.5% -> stress', plain.regime == 'stress'
market.prices = {}

# ---------------------------------------------------------------- trading pauses
story = { 'key' => 'k1', 'headline' => 'Apple wins big contract', 'event_type' => 'company_news', 'status_ru' => 'Официальный источник', 'sources' => ['Reuters'] }
signal = { 'ticker' => 'AAPL', 'direction' => 'long', 'confidence' => 0.9, 'reason_ru' => 'test' }
cfg = store.config

term.events = [{ 'time' => Lab.iso(Lab.now + 10 * 60), 'country' => 'USD', 'title' => 'CPI m/m', 'impact' => 'high', 'forecast' => '0.3%', 'previous' => '0.2%' }]
r = trader.send(:try_open, story, signal, cfg)
check 'no new trade 10 min before a big US release', r.include?('пауза') && store.read { |x| x['positions'].empty? }

macro = story.merge('event_type' => 'inflation_jobs_data')
r = trader.send(:try_open, macro, signal.merge('ticker' => 'SPY'), cfg)
check 'macro news itself is still traded during the release', r.include?('ОТКРЫТА')
store.with { |x| x['positions'].clear }

term.events = [{ 'time' => Lab.iso(Lab.now + 10 * 60), 'country' => 'JPY', 'title' => 'BoJ', 'impact' => 'high', 'forecast' => '', 'previous' => '' }]
term.earn = [{ 'ticker' => 'AAPL', 'date' => Time.now.strftime('%Y-%m-%d') }]
r = trader.send(:try_open, story, signal, cfg)
check 'Japanese release does not pause US trades', !r.include?('пауза')
check 'earnings day: no trade on other company news', r.include?('отчёт компании')
r = trader.send(:try_open, story.merge('event_type' => 'company_earnings'), signal, cfg)
check 'earnings news itself is traded on earnings day', r.include?('ОТКРЫТА')
store.with { |x| x['positions'].clear }

term.earn = []
term.fake_regime = 'stress'
trader.send(:try_open, story, signal, cfg)
pos = store.read { |x| x['positions'].first&.dup }
check 'panic on the market -> half position size (new rule test size 1000 x 0.25 = 250, halved)', pos && pos['size_eur'] == 125.0 && pos['regime'] == 'stress'
store.with { |x| x['positions'].clear }
term.fake_regime = 'normal'
trader.send(:try_open, story, signal, cfg)
check 'normal market -> full (test) size', store.read { |x| x['positions'].first['size_eur'] } == 250.0
store.with { |x| x['positions'].clear }

# ---------------------------------------------------------------- own alerts
sent = []
notifier = Lab::Notifier.new(store, trader)
notifier.market = market
notifier.terminal = term
notifier.define_singleton_method(:deliver) { |text, kind, **_| sent << [kind, text] }
notifier.define_singleton_method(:allowed_now?) { |_| true }

store.with do |x|
  x['alerts'] = [
    { 'id' => 'a1', 'type' => 'price', 'ticker' => 'NVDA', 'op' => 'above', 'value' => 150.0, 'active' => true, 'note' => 'take profit?' },
    { 'id' => 'a2', 'type' => 'price', 'ticker' => 'TSLA', 'op' => 'below', 'value' => 200.0, 'active' => true },
    { 'id' => 'a3', 'type' => 'keyword', 'words' => 'nvidia export', 'active' => true }
  ]
  x['stories']['s1'] = { 'key' => 's1', 'headline' => 'US tightens Nvidia chip export rules to China', 'first_seen' => Lab.iso,
                         'sources' => ['Reuters'], 'status_ru' => 'Официальный источник', 'importance' => 4, 'url' => 'https://example.test/1' }
  x['stories']['s2'] = { 'key' => 's2', 'headline' => 'Nvidia shares rise', 'first_seen' => Lab.iso, 'sources' => ['CNBC'], 'importance' => 2 }
end
market.prices = { 'NVDA' => [151.0, 140.0], 'TSLA' => [250.0, 240.0] }
notifier.user_alerts
check 'price alert fires when price goes above', sent.any? { |k, t| k == 'alert' && t.include?('NVDA') && t.include?('take profit?') }
check 'price alert does not fire before the level', sent.none? { |_, t| t.include?('TSLA') }
check 'keyword alert needs all words', sent.count { |_, t| t.include?('🔎') } == 1 && sent.any? { |_, t| t.include?('export rules') }
n = sent.size
notifier.user_alerts
check 'each alert fires only once', sent.size == n
check 'fired price alert is switched off', store.read { |x| x['alerts'].find { |a| a['id'] == 'a1' }['active'] } == false

# ---------------------------------------------------------------- economic-release alerts
sent.clear
term.events = [{ 'time' => Lab.iso(Lab.now + 12 * 60), 'country' => 'USD', 'title' => 'Non-Farm Employment Change', 'impact' => 'high', 'forecast' => '180K', 'previous' => '150K' },
               { 'time' => Lab.iso(Lab.now + 12 * 60), 'country' => 'USD', 'title' => 'Crude Oil Inventories', 'impact' => 'medium', 'forecast' => '', 'previous' => '' },
               { 'time' => Lab.iso(Lab.now + 120 * 60), 'country' => 'EUR', 'title' => 'ECB Press Conference', 'impact' => 'high', 'forecast' => '', 'previous' => '' }]
notifier.send(:econ_alerts, store.config)
check 'alert 15 min before a high-impact US release', sent.size == 1 && sent[0][1].include?('Non-Farm') && sent[0][1].include?('180K')
notifier.send(:econ_alerts, store.config)
check 'release alert is sent only once', sent.size == 1

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
