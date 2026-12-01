# Accounting (ledger), experiments (exit strategies with confidence intervals), learning journal, research library.
# Run: ruby test/books_test.rb   (temporary data folder, no network)
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-books-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/news'
require_relative '../lib/analyzer'
require_relative '../lib/market'
require_relative '../lib/trader'
require_relative '../lib/research'
require_relative '../lib/ledger'
require_relative '../lib/learnlog'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end
Lab::Log.define_singleton_method(:info) { |*_| }

store = Lab::Store.new
store.update_config('start_capital_eur' => 10_000, 'fee_pct_per_side' => 0.1)

# ---------------------------------------------------------------- ledger: auto-trader account
store.with do |s|
  s['account_started'] = '2026-11-01T08:00:00Z'
  s['trades'] = [
    { 'id' => 't1', 'ticker' => 'ITA', 'direction' => 'long', 'size_eur' => 1000.0, 'entry_price' => 100, 'exit_price' => 101,
      'gross_return_pct' => 1.0, 'net_return_pct' => 0.8, 'pnl_eur' => 8.0, 'exit_reason' => 'тейк-профит', 'closed_at' => '2026-11-03T15:00:00Z' },
    { 'id' => 't2', 'ticker' => 'GLD', 'direction' => 'short', 'size_eur' => 500.0, 'entry_price' => 200, 'exit_price' => 202,
      'gross_return_pct' => -1.0, 'net_return_pct' => -1.2, 'pnl_eur' => -6.0, 'exit_reason' => 'стоп-лосс', 'closed_at' => '2026-12-01T15:00:00Z' }
  ]
  s['positions'] = [{ 'ticker' => 'XLE', 'size_eur' => 1000.0, 'unrealized_eur' => -3.5 }]
end
ledger = Lab::Ledger.new(store)
j = ledger.journal('auto')
check 'journal: deposit, then result and fees for every trade', j.map { |e| e['type'] } == %w[deposit trade_result fees trade_result fees]
check 'trade result before costs and fees are separate lines (1000 x 1% = +10, fees -2)', j[1]['amount'] == 10.0 && j[2]['amount'] == -2.0
check 'running balance ends at capital + all net results (10000 + 8 - 6)', j.last['balance'] == 10_002.0
b = ledger.balance_sheet('auto')
check 'balance sheet: realised, gross profit/loss, fees, cash', b['realized'] == 2.0 && b['gross_profit'] == 10.0 && b['gross_loss'] == -5.0 && b['fees'] == -3.0 && b['cash'] == 10_002.0
check 'balance sheet: money in positions and floating result', b['in_positions'] == 1000.0 && b['unrealized'] == -3.5 && b['equity'] == 9998.5
st = ledger.statement('auto', 'month')
check 'P&L statement per month (newest first)', st.map { |r| r['period'] } == %w[2026-12 2026-11] && st[1]['net'] == 8.0 && st[0]['fees'] == -1.0
check 'statement per day and year', ledger.statement('auto', 'day').size == 2 && ledger.statement('auto', 'year').size == 1
check 'results per instrument', ledger.by_instrument('auto').map { |r| [r['instrument'], r['net']] } == [['GLD', -6.0], ['ITA', 8.0]]
csv = ledger.csv('auto')
check 'CSV opens in Excel (BOM) and has every journal line', csv.start_with?("﻿") && csv.lines.size == 6 && csv.include?('amount_EUR')

# ---------------------------------------------------------------- ledger: demo terminal account
store.with do |s|
  s['mt'] = { 'account' => { 'balance' => 10_050.0, 'deposit' => 10_000.0, 'created_at' => '2026-12-01T10:00:00Z' }, 'positions' => [],
              'deals' => [{ 'id' => 1_000_002, 'symbol' => 'BTCUSD', 'side' => 'buy', 'volume' => 0.01, 'open_price' => 60_000, 'close_price' => 65_000,
                            'profit' => 50.0, 'reason' => 'tp', 'close_time' => '2026-12-01T12:00:00Z' }] }
end
jd = ledger.journal('demo')
check 'demo account journal in USD', ledger.currency('demo') == 'USD' && jd.last['balance'] == 10_050.0 && jd.last['ref'] == '#1000002'

# ---------------------------------------------------------------- experiments
class NoMarket; def quote(_); nil; end; def demo?; false; end; def available?; true; end; end
learner = Lab::Learner.new(store)
trader = Lab::Trader.new(store, NoMarket.new, learner)
sh = trader.shadow
sample = lambda do |event, path, variant = 'verified', extra = {}|
  out = { '5' => nil, '15' => nil, '30' => nil, '60' => nil }
  out.keys.each { |h| out[h] = ((path.select { |m, _| m <= h.to_i + 0.5 }.last || [0, 0])[1] - 0.2).round(3) }
  { 'event' => event, 'ticker' => 'ITA', 'dir' => 'long', 'variant' => variant, 'hour' => 16, 'wday' => 2, 'regime' => 'calm',
    'confidence' => 0.6, 'sources_n' => 2, 'out' => out, 'path' => path }.merge(extra)
end
up = [[3, 0.2], [6, 0.6], [9, 1.1], [15, 1.3], [30, 0.4], [60, -0.5]]     # spikes, then fades
down = [[3, -0.3], [6, -0.7], [9, -1.2], [15, -0.4], [30, 0.1], [60, 0.2]]
cost = 0.2
check 'take profit 1% hit at minute 9 -> +1% - costs', sh.simulate(sample.call('x', up), 60, 1.0, nil, cost) == 0.8
check 'stop loss 1% hit at minute 9 -> -1% - costs', sh.simulate(sample.call('x', down), 60, nil, 1.0, cost) == -1.2
check 'no levels -> result at the holding time (15 min: +1.3 - 0.2)', sh.simulate(sample.call('x', up), 15, nil, nil, cost) == 1.1
check 'levels after the holding time are ignored', sh.simulate(sample.call('x', up), 5, 1.0, nil, cost) == sh.simulate(sample.call('x', up), 5, nil, nil, cost)

store.with do |s|
  s['shadow'] = { 'pending' => [], 'stats' => {}, 'done' => 0, 'dropped' => 0,
                  'samples' => Array.new(40) { |i| sample.call('peace_ceasefire', [[3, 0.3], [6, 0.8 + (i % 5) * 0.1], [15, 0.6], [30, 0.2], [60, 0.0]]) } +
                               Array.new(20) { |i| sample.call('natural_disaster', i.even? ? up : down, 'single', 'regime' => 'stress') } +
                               Array.new(5) { sample.call('crypto', up, 'late') } }
end
strats = sh.strategies
check '48 exit strategies are compared', strats.size == 48
check 'each result has a 95% interval and win rate', strats.all? { |x| x.key?('lo') && x.key?('hi') && x['lo'] <= x['mean'] && x['mean'] <= x['hi'] }
best = sh.best_strategy('peace_ceasefire')
check 'a strategy with 40 consistent wins is proven (interval above zero)', best && best['lo'] > 0 && best['n'] == 40
check 'a coin-flip event type has no proven strategy', sh.best_strategy('natural_disaster').nil?
check 'too few samples -> nothing proven', sh.best_strategy('crypto').nil?
check 'late news is kept out of strategy tests by default', sh.strategies('event' => 'crypto').all? { |x| x['n'].zero? }
sl = sh.slices(15)
check 'results sliced by verification, event, market mood, time, confidence, sources, direction, asset',
      %w[variant event regime hour wday confidence sources direction asset].all? { |k| sl.key?(k) } &&
      sl['regime'].map { |g| g['name'] }.sort == %w[calm stress] && sl['variant'].sum { |g| g['n'] } == 65

# the trader uses the proven strategy
store.update_config('learning_mode' => true, 'min_confidence' => 0.5, 'position_size_eur' => 1000)
class OpenMarket; def quote(_); { 'price' => 100.0, 'prev_close' => 100.0, 'fresh' => true }; end; def demo?; false; end; def available?; true; end; end
trader.instance_variable_set(:@market, OpenMarket.new)
store.with do |s|
  s['stories']['p1'] = { 'key' => 'p1', 'headline' => 'Ceasefire agreed', 'status' => 'corroborated', 'verified_at' => Lab.iso, 'event_type' => 'peace_ceasefire',
                         'first_seen' => Lab.iso, 'status_ru' => 'x', 'sources' => %w[a b], 'signals' => [{ 'ticker' => 'JETS', 'direction' => 'long', 'confidence' => 0.6 }] }
end
trader.send(:open_new_positions)
pos = store.read { |s| s['positions'].find { |p| p['ticker'] == 'JETS' } }
check 'new trade follows the proven strategy (hold, take profit, stop)', pos && pos['strategy'] == best.slice('hold', 'tp', 'sl') && pos['hold_minutes'] == best['hold']
check 'strategy without a stop loss still gets the 3% emergency stop', pos && pos['stop_loss'] == (best['sl'] ? (100 * (1 - best['sl'] / 100.0)).round(4) : 97.0)

# ---------------------------------------------------------------- learning journal
research = Lab::Research.new(store)
log = Lab::LearnLog.new(store, learner, sh, research)
log.review(force: true)
entries = log.list
check 'journal notes the adopted strategy with its numbers', entries.any? { |e| e['kind'] == 'strategy' && e['text'].include?('Перемирие') && e['text'].include?('95%') }
store.with { |s| s['shadow']['stats']['natural_disaster|VMC|long'] = { 'verified' => { '15' => { 'n' => 20, 'sum' => -8.0, 'wins' => 3 } } } }
log.review(force: true)
check 'journal notes a rule switched off by shadow tests', log.list.any? { |e| e['kind'] == 'rule' && e['text'].include?('VMC') && e['text'].include?('отключено') }
n = log.list.size
log.review(force: true)
check 'nothing new -> nothing written twice', log.list.size == n
store.with { |s| s['shadow']['done'] = 120 }
log.review(force: true)
check 'milestones are noted (100 shadow tests)', log.list.any? { |e| e['kind'] == 'milestone' && e['text'].include?('100') }

# ---------------------------------------------------------------- research library
store.with do |s|
  s['research'] = { 'items' => [
    { 'id' => 'a', 'source' => 'Quantpedia', 'title' => 'News momentum', 'url' => 'u', 'published_at' => '2026-11-30T10:00:00Z', 'question' => 'drift', 'evidence' => 'strong', 'finding_ru' => 'Дрейф после новостей', 'text' => 'long text' },
    { 'id' => 'b', 'source' => 'NBER working papers', 'title' => 'GDP and housing', 'url' => 'u', 'published_at' => '2026-11-30T11:00:00Z', 'question' => 'not_relevant', 'evidence' => 'medium' },
    { 'id' => 'c', 'source' => 'arXiv: Statistical Finance', 'title' => 'Volatility clustering', 'url' => 'u', 'published_at' => '2026-11-30T12:00:00Z' }
  ] }
end
check 'library: relevant articles only', research.library('read' => 'relevant')['items'].map { |x| x['id'] } == ['a']
check 'library: waiting for analysis', research.library('read' => 'waiting')['items'].map { |x| x['id'] } == ['c']
check 'library: search and filters', research.library('q' => 'дрейф')['total'] == 1 && research.library('source' => 'NBER working papers')['total'] == 1 &&
                                      research.library('evidence' => 'strong')['total'] == 1
check 'library never sends the article text', research.library({})['items'].none? { |x| x.key?('text') }
check 'per-source counts', research.by_source.find { |x| x['source'] == 'Quantpedia' }['relevant'] == 1
check 'foundations of the rules are listed with their studies', Lab::Research::FOUNDATIONS.size >= 6 && Lab::Research::FOUNDATIONS.all? { |f| f['source'] =~ /\(\d{4}\)/ }
check '34 free research sources', Lab::Research::SOURCES.size >= 34

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
