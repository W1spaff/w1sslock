# Tests for the demo broker of the /trade terminal: margin, confirmations, duplicate protection,
# SL/TP, pending orders, margin call and stop-out, history statistics; and the price feed's honesty rules.
# Run: ruby test/broker_test.rb   (temporary data folder, prices are set by the test, no network)
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-broker-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/market'
require_relative '../lib/feed'
require_relative '../lib/broker'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end

def raises(&blk)
  blk.call
  nil
rescue StandardError => e
  e.message
end

class FakeFeed < Lab::Feed
  attr_accessor :prices
  def quotes(symbols, focus: nil)
    symbols.map do |s|
      bid, ask, open = @prices[s]
      [s, bid ? { 'bid' => bid, 'ask' => ask, 'last' => (bid + ask) / 2, 'tradable' => open != false, 'spread_real' => true, 'source' => 'test',
                  'note' => open == false ? 'closed' : nil } : { 'tradable' => false, 'note' => 'нет данных' }]
    end.to_h
  end
end

store = Lab::Store.new
Lab::Log.define_singleton_method(:info) { |*_| } # quiet
feed = FakeFeed.new(store, Lab::Market.new(store), ticks_path: File.join(ENV['NEWSLAB_DATA'], 'ticks.json'))
feed.prices = { 'XAUUSD' => [4000.0, 4000.3], 'BTCUSD' => [60_000.0, 60_000.5], 'AAPL' => [250.0, 250.05, false] }
broker = Lab::Broker.new(store, feed)

acc = broker.snapshot
check 'new demo account: 10 000 USD, no margin used', acc['balance'] == 10_000 && acc['equity'] == 10_000 && acc['margin'] == 0 && acc['margin_level'].nil?

# ---------------------------------------------------------------- preview never trades
pv = broker.preview('op' => 'open', 'symbol' => 'XAUUSD', 'side' => 'buy', 'volume' => '0.10', 'sl' => '3980', 'tp' => '4040')
check 'preview gives a ticket and does not open anything', pv['ticket'] && broker.snapshot['positions'].empty?
s = pv['summary']
check 'buy fills at the ask price', s['price'] == 4000.3
check 'margin = 0.1 lot x 100 oz x 4000.3 / leverage 20 = 2000.15', s['margin'] == 2000.15
check 'exposure (position value) = 40 003', s['notional'] == 40_003.0
check 'loss at stop loss shown: (4000.3 - 3980) x 10 oz = -203', s['loss_at_sl'] == -203.0
check 'profit at take profit shown: (4040 - 4000.3) x 10 oz = 397', s['profit_at_tp'] == 397.0
check 'warns that the position is bigger than the account', pv['warnings'].any? { |w| w.include?('раз больше') }

r = broker.execute(pv['ticket'])
check 'confirmed ticket opens the position', r['position'] && r['position']['open_price'] == 4000.3
dup = raises { broker.execute(pv['ticket']) }
check 'the same confirmation cannot open a second position', dup.to_s.include?('уже использовано') && broker.snapshot['positions'].size == 1

acc = broker.snapshot
check 'buy is valued at the bid: (4000 - 4000.3) x 10 = -3.00', acc['profit'] == -3.0
check 'equity, margin, free margin, margin level', acc['equity'] == 9997.0 && acc['margin'] == 2000.15 && acc['free_margin'] == 7996.85 && acc['margin_level'] == (9997.0 / 2000.15 * 100).round(2)

# ---------------------------------------------------------------- validation
e = broker.preview('op' => 'open', 'symbol' => 'XAUUSD', 'side' => 'buy', 'volume' => '0.10', 'sl' => '4010')
check 'stop loss above the price of a buy is rejected', e['ticket'].nil? && e['errors'].any? { |x| x.include?('Стоп-лосс') }
e = broker.preview('op' => 'open', 'symbol' => 'XAUUSD', 'side' => 'sell', 'volume' => '0.10', 'tp' => '4010')
check 'take profit above the price of a sell is rejected', e['errors'].any? { |x| x.include?('Тейк-профит') }
e = broker.preview('op' => 'open', 'symbol' => 'XAUUSD', 'side' => 'buy', 'volume' => '0.005')
check 'volume below 0.01 lot is rejected', e['errors'].any? { |x| x.include?('Объём') }
e = broker.preview('op' => 'open', 'symbol' => 'XAUUSD', 'side' => 'buy', 'volume' => '5')
check 'not enough free margin is rejected (5 lots need ~100 000)', e['ticket'].nil? && e['errors'].any? { |x| x.include?('маржи') }
e = broker.preview('op' => 'open', 'symbol' => 'AAPL', 'side' => 'buy', 'volume' => '1')
check 'market order while the exchange is closed is rejected', e['ticket'].nil?
e = broker.preview('op' => 'open', 'symbol' => 'EURUSD', 'side' => 'buy', 'volume' => '1')
check 'instrument without real prices cannot be traded', e['ticket'].nil? && e['errors'].any?

# ---------------------------------------------------------------- price moved between preview and confirm
pv = broker.preview('op' => 'open', 'symbol' => 'BTCUSD', 'side' => 'buy', 'volume' => '0.01')
feed.prices['BTCUSD'] = [61_000.0, 61_000.5]
moved = raises { broker.execute(pv['ticket']) }
check 'price moved >0.3 % after preview -> asks to confirm again', moved.to_s.include?('Цена изменилась') && broker.snapshot['positions'].size == 1
feed.prices['BTCUSD'] = [60_000.0, 60_000.5]

# ---------------------------------------------------------------- modify SL/TP, take profit hit
pos = broker.snapshot['positions'][0]
broker.modify('id' => pos['id'], 'sl' => '3990', 'tp' => '4020')
pos = broker.snapshot['positions'][0]
check 'SL/TP modified', pos['sl'] == 3990.0 && pos['tp'] == 4020.0
check 'invalid modify is rejected', raises { broker.modify('id' => pos['id'], 'sl' => '4005') }.to_s.include?('Стоп-лосс')
feed.prices['XAUUSD'] = [4020.5, 4020.8]
broker.tick
acc = broker.snapshot
deal = store.read { |x| x['mt']['deals'].last }
check 'take profit closes the position at the bid', acc['positions'].empty? && deal['reason'] == 'tp' && deal['close_price'] == 4020.5
check 'profit moves to the balance: (4020.5 - 4000.3) x 10 = +202', deal['profit'] == 202.0 && acc['balance'] == 10_202.0

# ---------------------------------------------------------------- sell + stop loss
pv = broker.preview('op' => 'open', 'symbol' => 'XAUUSD', 'side' => 'sell', 'volume' => '0.05', 'sl' => '4030')
broker.execute(pv['ticket'])
check 'sell fills at the bid', broker.snapshot['positions'][0]['open_price'] == 4020.5
feed.prices['XAUUSD'] = [4030.2, 4030.5]
broker.tick
deal = store.read { |x| x['mt']['deals'].last }
check 'stop loss of a sell triggers on the ask', deal['reason'] == 'sl' && deal['close_price'] == 4030.5 && deal['profit'] == -50.0

# ---------------------------------------------------------------- manual close needs a confirmation too
pv = broker.preview('op' => 'open', 'symbol' => 'BTCUSD', 'side' => 'buy', 'volume' => '0.02')
id = broker.execute(pv['ticket'])['position']['id']
cl = broker.preview('op' => 'close', 'position_id' => id)
check 'close preview shows the result before closing', cl['summary']['profit'] == -0.01 && broker.snapshot['positions'].size == 1
broker.execute(cl['ticket'])
check 'confirmed close closes it', broker.snapshot['positions'].empty?
check 'closing twice is impossible', raises { broker.execute(cl['ticket']) }.to_s.include?('уже использовано')

# ---------------------------------------------------------------- pending orders
e = broker.preview('op' => 'open', 'symbol' => 'BTCUSD', 'side' => 'buy', 'type' => 'limit', 'volume' => '0.01', 'price' => '61000')
check 'Buy Limit above the price is rejected', e['errors'].any? { |x| x.include?('Buy Limit') }
pv = broker.preview('op' => 'open', 'symbol' => 'BTCUSD', 'side' => 'buy', 'type' => 'limit', 'volume' => '0.01', 'price' => '59500', 'tp' => '60500')
oid = broker.execute(pv['ticket'])['order']['id']
check 'pending order placed, no position yet', broker.snapshot['orders'].size == 1 && broker.snapshot['positions'].empty?
broker.tick
check 'not triggered while the price is above', broker.snapshot['orders'].size == 1
feed.prices['BTCUSD'] = [59_499.0, 59_499.5]
broker.tick
acc = broker.snapshot
check 'Buy Limit triggers when the ask reaches the price', acc['orders'].empty? && acc['positions'].size == 1 && acc['positions'][0]['id'] == oid
feed.prices['BTCUSD'] = [60_600.0, 60_600.5]
broker.tick
check 'its take profit then works', broker.snapshot['positions'].empty?
pv = broker.preview('op' => 'open', 'symbol' => 'BTCUSD', 'side' => 'sell', 'type' => 'stop', 'volume' => '0.01', 'price' => '59000')
oid = broker.execute(pv['ticket'])['order']['id']
broker.cancel('id' => oid)
check 'pending order can be cancelled', broker.snapshot['orders'].empty?

# ---------------------------------------------------------------- margin call and stop-out
store.with { |x| x['mt']['account']['balance'] = 1000.0 }
feed.prices['XAUUSD'] = [4000.0, 4000.0]
3.times do
  pv = broker.preview('op' => 'open', 'symbol' => 'XAUUSD', 'side' => 'buy', 'volume' => '0.01')
  broker.execute(pv['ticket'])
end
acc = broker.snapshot
check '3 x 0.01 lot gold (1 oz each): margin 3 x 200 = 600, level 167 %', acc['margin'] == 600.0 && acc['margin_level'] == 166.67
feed.prices['XAUUSD'] = [3900.0, 3900.0] # -100 x 3 = -300 -> equity 700 -> 117 %
broker.tick
check 'no margin call above 100 %', store.read { |x| x['mt']['messages'].none? { |m| m['kind'] == 'margin' } }
feed.prices['XAUUSD'] = [3850.0, 3850.0] # -450 -> equity 550 -> 92 %
broker.tick
check 'margin call message below 100 %', store.read { |x| x['mt']['messages'].any? { |m| m['kind'] == 'margin' } } && broker.snapshot['positions'].size == 3
feed.prices['XAUUSD'] = [3750.0, 3750.0] # -750 -> equity 250 -> 42 % -> stop-out
broker.tick
acc = broker.snapshot
check 'stop-out closes one position: 2 left, level back to 62.5 %', acc['positions'].size == 2 && acc['margin_level'] == 62.5 &&
                                                                      store.read { |x| x['mt']['deals'].count { |d| d['reason'] == 'so' } } == 1
check 'stop-out loss is taken from the balance (1000 - 250)', acc['balance'] == 750.0

# ---------------------------------------------------------------- history statistics and filters
h = broker.history({})
sm = h['summary']
check 'history: totals, win rate, averages', sm['count'] == h['deals'].size && sm['net'] == (sm['profit'] + sm['loss']).round(2) && sm['win_rate'] && sm['avg_win'] && sm['avg_loss']
check 'history filter by instrument and side', broker.history('symbol' => 'BTCUSD')['deals'].all? { |d| d['symbol'] == 'BTCUSD' } &&
                                                broker.history('side' => 'sell')['deals'].all? { |d| d['side'] == 'sell' }
check 'messages are kept for the Messages screen', broker.messages.any? { |m| m['kind'] == 'tp' } && broker.messages.any? { |m| m['kind'] == 'so' }

broker.reset!
acc = broker.snapshot
check 'reset gives a fresh 10 000 USD account', acc['balance'] == 10_000 && acc['positions'].empty? && broker.history({})['deals'].empty?

# ---------------------------------------------------------------- feed honesty
real = Lab::Feed.new(store, Lab::Market.new(store), ticks_path: File.join(ENV['NEWSLAB_DATA'], 't2.json'))
store.update_config('demo_prices' => true)
q = real.quote('AAPL')
check 'random demo prices are never shown as market prices', q['tradable'] == false && q['bid'].nil?
store.update_config('demo_prices' => false, 'twelvedata_key' => '')
q = real.quote('XAUUSD')
check 'gold without a Twelve Data key: no data, not tradable', q['tradable'] == false && q['note'].include?('Twelve Data')
t0 = Time.now.to_i / 60 * 60
[[0, 10.0], [20, 12.0], [40, 9.0], [59, 11.0], [61, 11.5]].each { |dt, p| real.add_tick('AAPL', t0 + dt, p) }
bars = real.candles('AAPL', 'M1')['bars']
check 'stock candles are built from own price samples (open/high/low/close)', bars.size == 2 && bars[0] == [t0, 10.0, 12.0, 9.0, 11.0] && bars[1][1] == 11.5

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
