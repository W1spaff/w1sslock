# Faster learning: shadow tests of every signal, learning mode, new signal rules, research reader.
# Run: ruby test/learning_test.rb   (temporary data folder, prices and network are stubbed)
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-learning-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/news'
require_relative '../lib/analyzer'
require_relative '../lib/verifier'
require_relative '../lib/market'
require_relative '../lib/trader'
require_relative '../lib/research'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end
Lab::Log.define_singleton_method(:info) { |*_| }

class FakeMarket
  attr_accessor :prices, :open
  def initialize; @prices = Hash.new(100.0); @open = true; end
  def quote(t)
    { 'price' => @prices[t], 'prev_close' => @prices[t], 'fresh' => @open }
  end
  def available?; true; end
  def demo?; false; end
end

store = Lab::Store.new
store.update_config('ai_engine' => 'rules', 'learning_mode' => true, 'position_size_eur' => 1000, 'min_confidence' => 0.5, 'fee_pct_per_side' => 0.1)
market = FakeMarket.new
learner = Lab::Learner.new(store)
trader = Lab::Trader.new(store, market, learner)
shadow = trader.shadow
an = Lab::Analyzer.new(store, learner)

def story(key, status, minutes_ago, signals, event = 'armed_conflict')
  { 'key' => key, 'headline' => "Story #{key}", 'status' => status, 'event_type' => event, 'status_ru' => 'x',
    'first_seen' => Lab.iso(Lab.now - minutes_ago * 60), 'signals' => signals, 'sources' => ['Reuters'],
    'verified_at' => %w[verified_official corroborated].include?(status) ? Lab.iso : nil }
end
sig = ->(t, d) { { 'ticker' => t, 'direction' => d, 'confidence' => 0.6, 'reason_ru' => 'r' } }
age_pending = lambda do |minutes|
  store.with { |s| s['shadow']['pending'].each { |x| x['at'] = Lab.iso(Lab.now - minutes * 60) } }
end

# ---------------------------------------------------------------- shadow tests
store.with do |s|
  s['stories']['a'] = story('a', 'corroborated', 2, [sig.call('ITA', 'long')])
  s['stories']['b'] = story('b', 'single_source', 3, [sig.call('LMT', 'long')])
  s['stories']['c'] = story('c', 'corroborated', 120, [sig.call('GLD', 'long')])
  s['stories']['d'] = story('d', 'rejected', 2, [sig.call('XLE', 'long')])
  s['stories']['e'] = story('e', 'single_source', 2, [])
end
shadow.scan
p1 = store.read { |s| s['shadow']['pending'].map { |x| [x['ticker'], x['variant']] }.to_h }
check 'every signal is shadow-tested: verified, single source and late', p1 == { 'ITA' => 'verified', 'LMT' => 'single', 'GLD' => 'late' }
check 'rejected stories and stories without signals are not tested', !p1.key?('XLE')
shadow.scan
check 'a story is registered only once', store.read { |s| s['shadow']['pending'].size } == 3
market.prices.merge!('ITA' => 100.0, 'LMT' => 50.0, 'GLD' => 200.0)
shadow.fill
check 'entry price taken right away', store.read { |s| s['shadow']['pending'].all? { |x| x['entry'] } }
market.prices.merge!('ITA' => 101.0, 'LMT' => 49.0, 'GLD' => 200.0)
age_pending.call(61)
shadow.fill
ev = shadow.evidence
check 'results after 5/15/60 min are counted and finished tests leave the queue', ev['samples'] == 3 && ev['pending'].zero?
check 'result = move in signal direction minus costs (ITA +1% - 0.2% = +0.8%)', ev['by_variant']['verified']['15']['avg'] == 0.8
check 'losing single-source signal counted (LMT -2% - 0.1% large-stock costs)', ev['by_variant']['single']['60']['avg'] == -2.1
check 'late signal counted separately', ev['by_variant']['late']['5']['n'] == 1

# market closed: the test is dropped, not faked
store.with { |s| s['stories']['f'] = story('f', 'corroborated', 1, [sig.call('XLF', 'long')]) }
market.open = false
shadow.scan
age_pending.call(6)
shadow.fill
check 'no price (market closed) -> sample dropped, nothing invented', shadow.evidence['dropped'] == 1 && shadow.evidence['samples'] == 3
market.open = true

# ---------------------------------------------------------------- learning from shadow results
rule = Lab::Learner.key('natural_disaster', 'VMC', 'long')
store.with { |s| s['shadow']['stats'][rule] = { 'verified' => { '15' => { 'n' => 20, 'sum' => -6.0, 'wins' => 4 } } } }
w = nil
20.times { w = learner.weight(rule); break if w[0].zero? }
check 'rule losing in shadow tests is switched off before real trades', w[0].zero? && w[1].include?('теневые')
good = Lab::Learner.key('natural_disaster', 'CAT', 'long')
store.with { |s| s['shadow']['stats'][good] = { 'single' => { '15' => { 'n' => 15, 'sum' => 3.0, 'wins' => 10 } } } }
check 'rule winning in shadow tests gets a bigger size', learner.weight(good)[0] > 1
store.with do |s|
  s['shadow']['stats']['peace_ceasefire|JETS|long'] = {
    'verified' => { '5' => { 'n' => 30, 'sum' => 3.0, 'wins' => 18 }, '15' => { 'n' => 30, 'sum' => 9.0, 'wins' => 20 }, '60' => { 'n' => 30, 'sum' => -3.0, 'wins' => 10 } }
  }
end
check 'best holding time learned per event type (15 min wins here)', shadow.best_hold('peace_ceasefire') == 15
check 'no holding time without enough samples', shadow.best_hold('crypto').nil?

# ---------------------------------------------------------------- learning mode trading
store.with do |s|
  s['stories'].clear
  s['shadow']['pending'].clear
  s['stories']['s1'] = story('s1', 'single_source', 2, [sig.call('JETS', 'long')], 'peace_ceasefire')
end
trader.send(:open_new_positions)
check 'single-source news is NOT traded until tests prove it pays', store.read { |s| s['positions'].empty? }
# prove it: 30 single-source tests, positive after costs
store.with { |s| s['shadow']['stats']['other|SPY|long'] = { 'single' => { '15' => { 'n' => 30, 'sum' => 6.0, 'wins' => 20 } } } }
check 'proof is recognised', shadow.single_source_ok?
trader.send(:open_new_positions)
pos = store.read { |s| s['positions'].first&.dup }
check 'learning mode: single-source story trades at half size (1000 x 1.25 shadow weight x 0.5)', pos && pos['size_eur'] == 625.0 && pos['verification'].include?('учебный')
check 'holding time comes from shadow tests (15 min)', pos && pos['hold_minutes'] == 15
store.with { |s| s['positions'].clear; s['stories']['s2'] = story('s2', 'single_source', 2, [sig.call('ITA', 'long')]) }
store.update_config('learning_mode' => false)
trader.send(:open_new_positions)
check 'strict mode: single-source story is not traded', store.read { |s| s['positions'].empty? }
store.update_config('learning_mode' => true)
check 'learning mode allows 40 trades a day and 15 positions', trader.send(:max_trades, store.config) == 40 && trader.send(:max_open, store.config) == 15

# ---------------------------------------------------------------- signal rules
ra = ->(title) { an.send(:rule_analysis, { 'title' => title, 'summary' => '', 'tier' => 2 }) }
check 'explainer headline gives no signal', ra.call('How crypto scams exploit trust and where exchanges can step in')['signals'].empty?
check 'company beating estimates -> buy signal', ra.call('Nvidia tops estimates as data center sales soar')['signals'].map { |g| [g['ticker'], g['direction']] } == [%w[NVDA long]]
check 'CEO comments are not a company warning', ra.call('Nvidia CEO warns US must keep AI lead')['signals'].empty?
c = ra.call('Crypto exchange hacked, $300 million in ether stolen')
check 'crypto hack -> Bitcoin/Ether short (trades 24/7)', c['event_type'] == 'crypto' && c['signals'].any? { |g| g['ticker'] == 'BINANCE:BTCUSDT' && g['direction'] == 'short' }
check 'oil sanctions -> oil long', ra.call('EU agrees new sanctions on Russian oil exports')['signals'].map { |g| g['ticker'] }.include?('USO')
check 'weak jobs report -> bonds up', ra.call('US payrolls miss forecasts as hiring slows')['signals'].map { |g| [g['ticker'], g['direction']] }.include?(%w[TLT long])

# ---------------------------------------------------------------- research reader
rss = <<~X
  <rss><channel><title>Feed</title>
  <item><title>Do news shocks get priced in within minutes?</title><link>https://example.test/a</link><pubDate>Mon, 30 Nov 2026 10:00:00 GMT</pubDate>
  <description><![CDATA[<p>Using 20 years of intraday data we find that most of the price response to news happens within 5 minutes.</p>]]></description></item>
  <item><title>Weekend reading list</title><link>https://example.test/b</link><pubDate>Mon, 30 Nov 2026 09:00:00 GMT</pubDate><description>Links.</description></item>
  </channel></rss>
X
calls = 0
Lab::Http.define_singleton_method(:request) { |*_, **_| calls += 1; [200, rss, {}] }
research = Lab::Research.new(store)
added = research.fetch(force: true)
check 'articles from research feeds are collected once (no duplicates across sources)', added == 2 && research.counts['total'] == 2
check 'no new download within 6 hours', research.fetch.zero? && calls == Lab::Research::SOURCES.size
answers = [
  { 'finding_ru' => 'Большая часть реакции цены на новость происходит за 5 минут.', 'finding_en' => 'Most of the price response happens within 5 minutes.', 'question' => 'priced_in', 'evidence' => 'strong' },
  { 'finding_ru' => '这是中文', 'finding_en' => 'A list of links.', 'question' => 'not_relevant', 'evidence' => 'opinion' }
]
Lab::LLM.define_singleton_method(:available?) { |_| true }
Lab::LLM.define_singleton_method(:ask) { |*_, **_| JSON.generate(answers.shift) }
2.times { research.analyse_one }
list = research.list
check 'AI finding stored with question and evidence strength', list.size == 1 && list[0]['question'] == 'priced_in' && list[0]['evidence'] == 'strong'
check 'articles not about trading are hidden', list.none? { |x| x['title'].include?('Weekend') }
check 'article text is not sent to the page', !list[0].key?('text')
check 'counts per question for the Learning tab', research.counts['by_question']['priced_in'] == 1 && research.counts['analysed'] == 2

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
