# Strategy lab (virtual portfolios on real prices and rates) and tracking of the user's own P2P / deposits / bonds.
# Run: ruby test/strategies_test.rb   (temporary data folder, prices, rates and network are stubbed)
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('w1sslock-strategies-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/news'
require_relative '../lib/analyzer'
require_relative '../lib/market'
require_relative '../lib/trader'
require_relative '../lib/finance'
require_relative '../lib/strategies'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end
def raises
  yield
  nil
rescue StandardError => e
  e.message
end
Lab::Log.define_singleton_method(:info) { |*_| }

class FakeMarket
  attr_accessor :prices
  def initialize; @prices = {}; end
  def quote(t); p = @prices[t]; p && { 'price' => p, 'prev_close' => p, 'fresh' => true }; end
  def demo?; false; end
  def available?; true; end
end
class FakeRates
  attr_accessor :r
  def initialize; @r = { 'UAH' => 1.0, 'USD' => 40.0, 'EUR' => 50.0 }; end
  def get; @r; end
  def date; '01.12.2026'; end
end
class FakeTrader; attr_accessor :eq; def initialize; @eq = 10_000.0; end; def equity; @eq; end; end

# rates sources: ECB €STR csv, US Treasury JSON, NBU bonds JSON
Lab::Http.define_singleton_method(:request) do |_m, url, **_|
  if url.include?('ecb.europa.eu')
    [200, "KEY,FREQ,TIME_PERIOD,OBS_VALUE\nEST.B,B,2026-11-30,2.5\n", {}]
  elsif url.include?('fiscaldata')
    [200, JSON.generate('data' => [{ 'record_date' => '2026-10-31', 'avg_interest_rate_amt' => '4.0' }]), {}]
  elsif url.include?('depo_securities')
    [200, JSON.generate([{ 'cpcode' => 'UA1', 'val_code' => 'UAH', 'auk_proc' => 16.0, 'razm_date' => (Date.today - 20).to_s, 'pgs_date' => '2028-01-01' },
                         { 'cpcode' => 'UA0', 'val_code' => 'UAH', 'auk_proc' => 12.0, 'razm_date' => (Date.today - 200).to_s, 'pgs_date' => '2027-01-01' },
                         { 'cpcode' => 'UA2', 'val_code' => 'USD', 'auk_proc' => 4.0, 'razm_date' => (Date.today - 100).to_s, 'pgs_date' => '2028-01-01' }]), {}]
  else
    [404, '', {}]
  end
end

store = Lab::Store.new
market = FakeMarket.new
rates = FakeRates.new
trader = FakeTrader.new
lab = Lab::Strategies.new(store, market, rates, trader)

# no stock prices yet: rate-based strategies start, the rest wait (nothing invented)
lab.tick
p0 = lab.payload
by = ->(pl, id) { pl['strategies'].find { |s| s['id'] == id } }
check 'real rates loaded: €STR, T-bills, newest UAH bond, USD bond', p0['rates']['cash_eur']['value'] == 2.5 && p0['rates']['tbill_usd']['value'] == 4.0 &&
                                                                       p0['rates']['ovdp_uah']['value'] == 16.0 && p0['rates']['ovdp_usd']['value'] == 4.0
check 'strategies without prices wait instead of inventing them', by.call(p0, 'sp500')['value'].nil? && by.call(p0, 'sp500')['waiting'].to_s.include?('SPY')
check 'cash strategy starts at 10 000 EUR', by.call(p0, 'cash_eur')['value'] == 10_000.0

market.prices = { 'SPY' => 600.0, 'EEM' => 50.0, 'EWG' => 40.0, 'EWJ' => 70.0, 'IEF' => 95.0, 'TLT' => 90.0, 'GLD' => 300.0,
                  'BINANCE:BTCUSDT' => 60_000.0, 'BINANCE:ETHUSDT' => 2000.0 }
store.with { |s| s['strategies']['last_tick'] = nil }
lab.tick
p1 = lab.payload
sp = by.call(p1, 'sp500')
check 'index strategy bought at the real price minus a 0.03% fee', sp['fees_eur'] == 3.0 && sp['value'] == 9997.0
check 'crypto pays the 0.10% exchange fee', by.call(p1, 'crypto')['fees_eur'] == 10.0
check 'the news trader is compared from the same start (10 000)', by.call(p1, 'news_trader')['value'] == 10_000.0
check 'all 10 strategies running', p1['strategies'].all? { |s| s['value'] }

# price moves and the dollar: SPY +10% in USD, dollar -5% vs euro
market.prices['SPY'] = 660.0
rates.r = rates.r.merge('USD' => 38.0)
store.with { |s| s['strategies']['last_tick'] = nil; s['strategies']['items']['sp500']['history'].each { |h| h[0] = Lab.iso(Time.now - 3600) } }
lab.tick
sp = by.call(lab.payload, 'sp500')
expected = (9997.0 * 1.10 * 38.0 / 40.0).round(2)
check 'value follows the price AND the dollar/euro rate', (sp['value'] - expected).abs < 0.05

# interest: one year of hryvnia bonds at 16%, while the hryvnia loses 20% vs the euro
store.with do |s|
  it = s['strategies']['items']['ovdp_uah']
  it['accrued_at'] = Lab.iso(Time.now - 365 * 86_400)
  it['history'].each { |h| h[0] = Lab.iso(Time.now - 3600) }
  s['strategies']['last_tick'] = nil
end
rates.r = rates.r.merge('EUR' => 62.5) # 50 -> 62.5 UAH per EUR = hryvnia -20%
lab.tick
ov = by.call(lab.payload, 'ovdp_uah')
check 'bond interest accrues at the real rate (+16% in UAH)', (ov['income_eur'] - 10_000 * 0.16 * 50 / 62.5).abs < 5
check 'in euros the falling hryvnia eats the high yield (16% - 20% < 0)', ov['value'] < 10_000 && (ov['value'] - 10_000 * 1.16 * 50 / 62.5).abs < 1

# monthly rebalancing of a mixed portfolio
store.with { |s| s['strategies']['items']['world_6040']['month'] = '2000-01'; s['strategies']['last_tick'] = nil }
fees_before = by.call(lab.payload, 'world_6040')['fees_eur']
lab.tick
w = store.read { |s| s['strategies']['items']['world_6040'].dup }
check 'mixed portfolio is rebalanced once a month (with costs)', w['month'] == Time.now.strftime('%Y-%m') && by.call(lab.payload, 'world_6040')['fees_eur'] > fees_before
units_eur = w['units'].map { |a, u| [a, u * market.prices[a] * 38.0 / 62.5] }.to_h
total = units_eur.values.sum
check 'after rebalancing SPY is back to ~40%', (units_eur['SPY'] / total - 0.40).abs < 0.005

# metrics
store.with do |s|
  h = s['strategies']['items']['gold']['history']
  h.replace([[Lab.iso(Time.now - 5 * 86_400), 10_000.0], [Lab.iso(Time.now - 4 * 86_400), 11_000.0], [Lab.iso(Time.now - 3 * 86_400), 9_900.0],
             [Lab.iso(Time.now - 2 * 86_400), 10_200.0], [Lab.iso(Time.now - 86_400), 10_100.0], [Lab.iso(Time.now - 3600), 10_300.0]])
end
g = by.call(lab.payload, 'gold')
check 'max drawdown from the peak (11 000 -> 9 900 = 10%)', g['max_drawdown_pct'] == 10.0
check 'yearly volatility after 5+ days', g['volatility_pct'].to_f > 0

# ---------------------------------------------------------------- the user's own P2P, deposits, bonds
ma = Lab::ManualAssets.new(store, rates)
check 'amount must be above 0', raises { ma.add('name' => 'X', 'amount' => '0', 'rate_pct' => '10') }.to_s.include?('сумм')
check 'rate must be 0-100%', raises { ma.add('name' => 'X', 'amount' => '100', 'rate_pct' => '150') }.to_s.include?('100')
check 'name is required', raises { ma.add('name' => ' ', 'amount' => '100', 'rate_pct' => '10') }.to_s.include?('назван')
ma.add('type' => 'p2p', 'name' => 'Mintos', 'currency' => 'EUR', 'amount' => '1000', 'rate_pct' => '12', 'start_date' => (Date.today - 365).to_s)
ma.add('type' => 'deposit', 'name' => 'monobank', 'currency' => 'UAH', 'amount' => '62500', 'rate_pct' => '12', 'start_date' => Date.today.to_s)
ma.add('type' => 'bond', 'name' => 'OVDP', 'currency' => 'UAH', 'amount' => '10000', 'rate_pct' => '15', 'start_date' => (Date.today - 400).to_s, 'end_date' => (Date.today - 30).to_s)
l = ma.list
p2p = l['items'].find { |x| x['name'] == 'Mintos' }
check 'P2P value estimated from the entered rate (12%/yr, monthly compounding)', (p2p['value'] - 1000 * (1.01**12)).abs < 2
check 'expected monthly income', p2p['monthly_income'] == 10.0
dep = l['items'].find { |x| x['name'] == 'monobank' }
check 'hryvnia amounts shown in euros at the NBU rate', dep['value_eur'] == 1000.0
bond = l['items'].find { |x| x['name'] == 'OVDP' }
check 'matured investments stop growing and give no monthly income', bond['matured'] && (bond['value'] - 10_000 * (1 + 0.15 / 12)**((370 / 30.4375))).abs < 2 &&
                                                                      l['monthly_income_eur'] == 20.0 # 10 EUR (P2P) + 625 UAH = 10 EUR (deposit)
ma.delete(p2p['id'])
check 'delete', ma.list['items'].size == 2
store.reset_account!
check 'resetting the virtual account never deletes your real investments or the strategy lab', ma.list['items'].size == 2 && store.read { |s| s['strategies'] && s['strategies']['items'].size == 10 }

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
