# End-to-end test of verification -> trading -> learning with synthetic news and demo prices.
# Run: ruby test/pipeline_test.rb   (uses a temporary data folder, never touches data/)
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/news'
require_relative '../lib/analyzer'
require_relative '../lib/verifier'
require_relative '../lib/market'
require_relative '../lib/trader'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end

store = Lab::Store.new
store.update_config('demo_prices' => true, 'hold_minutes' => 15, 'ai_engine' => 'rules', 'learning_mode' => false) # strict mode here; learning mode is tested in learning_test.rb
market = Lab::Market.new(store)
learner = Lab::Learner.new(store)
analyzer = Lab::Analyzer.new(store, learner)
verifier = Lab::Verifier.new(store)
trader = Lab::Trader.new(store, market, learner)

def item(source, owner, tier, title, minutes_ago = 3)
  { 'id' => Lab.id_for(source + title), 'source' => source, 'owner' => owner, 'tier' => tier, 'title' => title,
    'summary' => '', 'url' => "https://example.test/#{Lab.id_for(title)}",
    'published_at' => Lab.iso(Lab.now - minutes_ago * 60), 'fetched_at' => Lab.iso, 'analysis' => nil, 'verification' => nil }
end

news = [
  # Same event from two independent owners -> corroborated
  item('Wall Street Journal', 'dowjones', 2, 'Troops cross border in military offensive against neighbour'),
  item('BBC', 'bbc', 2, 'Military offensive begins as troops cross border'),
  # Same owner twice (WSJ + MarketWatch) -> still one independent source
  item('Wall Street Journal', 'dowjones', 2, 'OPEC+ cuts oil output sharply in surprise move'),
  item('MarketWatch', 'dowjones', 2, 'OPEC+ cuts oil output sharply, crude jumps'),
  # Rumour wording -> rejected even if repeated
  item('CNBC', 'cnbc', 2, 'Fed reportedly could cut rates next week, sources say'),
  item('Financial Times', 'ft', 2, 'Fed may cut rates next week, people familiar say'),
  # Official source -> verified immediately
  item('Federal Reserve', 'fed', 1, 'Federal Reserve raises interest rates by 0.25 percentage point'),
  # Too old -> verified but not traded
  item('Federal Reserve', 'fed', 1, 'Hurricane damage assessment: flooding across Gulf coast', 300)
]
store.with { |s| s['news'].concat(news) }

analyzer.run_once
verifier.run_once
stories = store.read { |s| s['stories'].values.map(&:dup) }
by = ->(word) { stories.find { |st| st['headline'].to_s.downcase.include?(word) } }

check 'conflict story corroborated by 2 independent owners', by.call('troops')&.dig('status') == 'corroborated'
check 'two Dow Jones outlets count as ONE source', by.call('opec')&.dig('status') == 'single_source'
check 'rumour/speculation rejected', by.call('reportedly')&.dig('status') == 'rejected' || by.call('fed may')&.dig('status') == 'rejected'
check 'official Fed statement verified', by.call('raises interest')&.dig('status') == 'verified_official'

trader.run_once
pos = store.read { |s| s['positions'].map(&:dup) }
tickers = pos.map { |p| p['ticker'] }
check 'trades opened for corroborated conflict (ITA long)', pos.any? { |p| p['ticker'] == 'ITA' && p['direction'] == 'long' }
check 'trades opened for official rate hike (TLT short)', pos.any? { |p| p['ticker'] == 'TLT' && p['direction'] == 'short' }
check 'no trade on single-source OPEC story', !tickers.include?('USO')
hurricane = store.read { |s| s['stories'].values.find { |st| st['headline'].to_s.include?('Hurricane') } }
check 'old official story not traded (already priced in)', hurricane && hurricane['decisions'].to_a.join =~ /Пропущено/

check 'positions stay open before hold time ends', store.read { |s| s['positions'].size } == pos.size
# Simulate 15 minutes passing
store.with { |s| s['positions'].each { |p| p['exit_due'] = Lab.iso(Lab.now - 1) } }
trader.run_once
trades = store.read { |s| s['trades'].map(&:dup) }
check 'all positions closed after hold time', store.read { |s| s['positions'].empty? } && trades.size == pos.size
check 'costs deducted from every trade (by instrument liquidity)', trades.all? { |t| (t['gross_return_pct'] - t['net_return_pct'] - 2 * Lab.cost_pct(t['ticker'], store.config)).abs < 0.001 }
check 'big ETFs cost less than small funds', Lab.cost_pct('SPY', store.config) < Lab.cost_pct('JETS', store.config)
check 'new rules trade at a small test size', trades.all? { |t| t['size_eur'] <= 250.0 }
check 'learning stats recorded per rule', learner.table.size == trades.size && learner.table.all? { |r| r['trades'] == 1 }

# Learning: a rule with 15 losing trades gets switched off
store.with { |s| s['rules']['armed_conflict|LMT|long'] = { 'n' => 15, 'wins' => 3, 'sum_ret' => -6.0, 'sum_pnl' => -60.0 } }
weights = Array.new(200) { learner.weight('armed_conflict|LMT|long').first }
check 'losing rule disabled (mostly weight 0, rare 0.25 test trades)', weights.count(0.0) > 150 && weights.uniq.sort == [0.0, 0.25]
store.with { |s| s['rules']['central_bank|QQQ|long'] = { 'n' => 10, 'wins' => 7, 'sum_ret' => 5.0, 'sum_pnl' => 50.0 } }
check 'winning rule gets larger size', learner.weight('central_bank|QQQ|long').first > 1.0
check 'summary for Claude includes rule stats', learner.summary_for_prompt.include?('armed_conflict|LMT|long: 15 trades')

# ---------------------------------------------------------------- risk limits (evidence-based)
story = { 'event_type' => 'central_bank', 'headline' => 'Test', 'key' => 'k1' }
sig = { 'ticker' => 'XLF', 'direction' => 'long', 'confidence' => 0.9 }
today_loss = trader.send(:today_trades).sum { |x| x['pnl_eur'].to_f }
store.update_config('daily_loss_limit_eur' => [today_loss.abs.floor, 1].max) # just below what today's test trades lost
check 'daily loss limit stops new trades', trader.send(:try_open, story, sig, store.config).include?('дневной лимит')
store.update_config('daily_loss_limit_eur' => 1000, 'max_trades_per_day' => 7)
check 'max trades per day respected', trader.send(:try_open, story, sig, store.config).include?('7 сделок в день')
store.update_config('max_trades_per_day' => 100, 'max_premove_pct' => -100)
check 'no entry when the price already moved (news priced in)', trader.send(:try_open, story, sig, store.config).include?('уже сдвинулась')
store.update_config('max_premove_pct' => 100)
check 'trade opens when all limits are fine', trader.send(:try_open, story, sig, store.config).include?('ОТКРЫТА')

puts "\nTrades: " + trades.map { |t| "#{t['ticker']} #{t['direction']} #{format('%+.2f', t['pnl_eur'])}€" }.join(', ')
puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
