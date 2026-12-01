# Tests for phone alerts. Nothing is really sent: Telegram, CallMeBot and the Messages app are stubbed.
# Run: ruby test/notify_test.rb
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-notify-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/news'
require_relative '../lib/analyzer'
require_relative '../lib/verifier'
require_relative '../lib/market'
require_relative '../lib/trader'
require_relative '../lib/notifier'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end

$sent = []
module Lab
  module Http
    def self.request(method, url, headers: {}, body: nil, timeout: 25, redirects: 5)
      if url.include?('/getUpdates')
        return [200, JSON.generate('ok' => true, 'result' => [{ 'message' => { 'chat' => { 'id' => 987_654, 'first_name' => 'Тест' } } }])]
      end
      if url.include?('api.telegram.org') && url.end_with?('/sendMessage')
        raise SocketError, 'getaddrinfo: nodename nor servname provided, or not known' if $tg_down
        $sent << ['telegram', JSON.parse(body)]
        return [200, '{"ok":true}']
      end
      if url.include?('api.callmebot.com')
        $sent << ['whatsapp', URI.decode_www_form(URI(url).query).to_h]
        return [200, 'Message queued. You will receive it in a few seconds.']
      end
      raise "unexpected request #{url}"
    end
  end
end
require 'stringio'
module Open3
  # Fake `osascript`: records the arguments and reports success.
  FakeStatus = Struct.new(:ok) { def success?; ok; end }
  FakeThread = Struct.new(:ok) do
    def join(_timeout); self; end
    def value; FakeStatus.new(true); end
    def pid; 0; end
  end
  def self.popen3(*args)
    $sent << ['imessage', args]
    yield StringIO.new, StringIO.new(''), StringIO.new(''), FakeThread.new(true)
  end
end

store = Lab::Store.new
store.update_config('demo_prices' => true, 'notify_telegram_token' => '123:abc', 'notify_imessage_to' => '+380000000000',
                    'notify_whatsapp_phone' => '+380000000000', 'notify_whatsapp_key' => 'k', 'notify_daily' => false,
                    'notify_morning' => false, 'ai_engine' => 'rules',
                    'notify_weekly' => false)
market = Lab::Market.new(store)
learner = Lab::Learner.new(store)
trader = Lab::Trader.new(store, market, learner)
notifier = Lab::Notifier.new(store, trader)

check 'telegram needs chat id before it counts as a channel', notifier.channels == %w[imessage whatsapp]
chat = notifier.telegram_chat_id
store.update_config('notify_telegram_chat' => chat['chat_id'])
check 'telegram chat id found from /start message', chat['chat_id'] == '987654' && notifier.channels.size == 3

# ---------------------------------------------------------------- news alerts
def item(source, owner, tier, title)
  { 'id' => Lab.id_for(source + title), 'source' => source, 'owner' => owner, 'tier' => tier, 'title' => title, 'summary' => '',
    'url' => "https://example.test/#{Lab.id_for(title)}", 'published_at' => Lab.iso(Lab.now - 120), 'fetched_at' => Lab.iso,
    'analysis' => nil, 'verification' => nil }
end
store.with do |s|
  s['news'] += [item('Federal Reserve', 'fed', 1, 'Federal Reserve raises interest rates by 0.5 percentage point'),
                item('BBC', 'bbc', 2, 'Apple unveils new colours for iPhone cases'),
                item('CNBC', 'cnbc', 2, 'Apple unveils new colours for iPhone cases, stores busy'),
                # notable (importance 3), confirmed by two owners -> goes to the digest, not sent at once
                item('Wall Street Journal', 'dowjones', 2, 'Nvidia beats estimates with record revenue'),
                item('BBC', 'bbc', 2, 'Nvidia beats estimates as record revenue surges')]
end
Lab::Analyzer.new(store, learner).run_once
Lab::Verifier.new(store).run_once
fed = store.read { |s| s['stories'].values.find { |st| st['headline'].to_s.include?('Federal') } }
apple = store.read { |s| s['stories'].values.find { |st| st['headline'].to_s.include?('Apple') } }
nvda = store.read { |s| s['stories'].values.find { |st| st['headline'].to_s.include?('Nvidia') } }
check 'rule importance: official rate hike = 4, routine news = 2', fed['importance'] == 4 && apple && apple['importance'] == 2
check 'notable news (importance 3) verified by two outlets', nvda && nvda['importance'] == 3 && nvda['status'] == 'corroborated'

notifier.tick
news_msgs = $sent.select { |ch, _| ch == 'telegram' }
check 'important verified news sent once to every channel', $sent.size == 3 && news_msgs.size == 1
tg_text = news_msgs[0][1]['text']
check 'news message has headline, verification, signal and link', tg_text.include?('Federal Reserve raises') &&
  tg_text.include?('Официальный источник') && tg_text.include?('Сигнал:') && tg_text.include?('https://example.test/')
check 'telegram message goes to the found chat', news_msgs[0][1]['chat_id'] == '987654'
im = $sent.find { |ch, _| ch == 'imessage' }[1]
check 'iMessage gets number and text as separate arguments (no script injection)', im[0] == 'osascript' && im[3] == '+380000000000' && im[4] == tg_text
wa = $sent.find { |ch, _| ch == 'whatsapp' }[1]
check 'WhatsApp request has phone, text and key', wa['phone'] == '+380000000000' && wa['apikey'] == 'k' && wa['text'] == tg_text
pending = ->() { store.read { |s| (s['notify']['pending'] || []).map(&:dup) } }
check 'notable news is not sent at once but queued for the digest', pending.call.any? { |p| p['type'] == 'news' && p['line'].include?('Nvidia') }
$sent.clear
notifier.tick
check 'same story is not sent twice; routine news not sent or queued', $sent.empty? && pending.call.none? { |p| p['line'].include?('Apple') }

# ---------------------------------------------------------------- trade alerts
notifier.tick # sets the trade cursor
mk = ->(pnl, ticker, ago) { { 'ticker' => ticker, 'direction' => 'long', 'pnl_eur' => pnl, 'exit_reason' => 'время вышло', 'minutes_held' => 15.0,
                             'headline' => 'Test headline', 'closed_at' => Lab.iso(Lab.now - ago), 'size_eur' => 1000, 'net_return_pct' => pnl / 10 } }
store.update_config('notify_trade_min_eur' => 5, 'notify_trade_instant_eur' => 10)
store.with { |s| s['trades'] += [mk.call(12.4, 'ITA', 30), mk.call(-1.0, 'GLD', 20), mk.call(-7.5, 'XLE', 10)] }
notifier.tick
tmsg = $sent.find { |ch, _| ch == 'telegram' }
check 'big trade (≥10 €) reported at once with day total', $sent.count { |ch, _| ch == 'telegram' } == 1 && tmsg[1]['text'].include?('+12,40 €') &&
  tmsg[1]['text'].include?('За сегодня: +3,90 € (3 сделок)')
check 'small trade waits for the digest, tiny one is dropped', !tmsg[1]['text'].include?('XLE') &&
  pending.call.any? { |p| p['type'] == 'trade' && p['line'].include?('−7,50 €') } && pending.call.none? { |p| p['line'].include?('GLD') }
$sent.clear
notifier.tick
check 'trades not reported twice', $sent.empty?

# ---------------------------------------------------------------- quiet hours and hourly limit
h = Time.now.hour
store.update_config('notify_quiet_from' => h, 'notify_quiet_to' => (h + 1) % 24)
store.with { |s| s['trades'] << mk.call(20, 'SPY', 1) }
notifier.tick
check 'quiet hours: big trade not sent, moved to the digest', $sent.empty? && pending.call.any? { |p| p['line'].include?('SPY') }
store.update_config('notify_quiet_from' => -1, 'notify_quiet_to' => -1)
store.update_config('notify_max_per_hour' => 1)
store.with { |s| s['trades'] << mk.call(30, 'QQQ', 0) }
notifier.tick
check 'hourly limit: alert not sent, moved to the digest', $sent.empty? && pending.call.any? { |p| p['line'].include?('QQQ') }
store.update_config('notify_max_per_hour' => 10)

# ---------------------------------------------------------------- morning digest
$sent.clear
store.update_config('notify_morning' => true, 'notify_morning_hour' => 0, 'notify_daily' => true, 'notify_daily_hour' => 23)
notifier.tick
morning = $sent.find { |ch, m| ch == 'telegram' && m['text'].start_with?('🌅 Утренняя сводка') }
mt = morning && morning[1]['text']
check 'morning digest has queued news and trades', mt && mt.include?('📰 Новости (1):') && mt.include?('Nvidia') &&
  mt.include?('💼 Сделки (3):') && mt.include?('XLE') && mt.include?('SPY') && mt.include?('QQQ')
check 'digest clears the queue', pending.call.empty?
$sent.clear
notifier.tick
check 'morning digest only once per day', $sent.none? { |_, m| m.is_a?(Hash) && m['text'].to_s.start_with?('🌅') }

# ---------------------------------------------------------------- evening digest
store.with { |s| s['trades'] << mk.call(-6, 'TLT', 0) }
$sent.clear
store.update_config('notify_daily_hour' => 0)
notifier.tick # queues the TLT trade, then sends the evening digest
weekday = !Time.now.saturday? && !Time.now.sunday?
daily = $sent.find { |ch, m| ch == 'telegram' && m['text'].start_with?('📊 Итог дня') }
dt = daily && daily[1]['text']
check 'evening digest: day result with month goal and account, plus queued items', dt && dt.include?('% цели') && dt.include?('Счёт:') &&
  dt.include?('💼 Сделки (1):') && dt.include?('TLT')
$sent.clear
notifier.tick
check 'evening digest only once per day', $sent.none? { |_, m| m.is_a?(Hash) && m['text'].to_s.start_with?('📊') }
check 'test ran on a weekday or the digest still went out with queued items', weekday || dt

log = store.read { |s| s['notify']['log'] }
check 'every alert logged with delivery result per channel', log.size >= 3 && log.all? { |l| l['results'].values.all? { |r| r == 'ok' } }

# ---------------------------------------------------------------- retry when the network is down (e.g. right after wake)
$sent.clear
$tg_down = true
notifier.deliver('Проверка повтора', 'news')
retries = store.read { |s| (s['notify']['retry'] || []).map(&:dup) }
check 'failed channel queued for retry, working channels not repeated', retries.size == 1 && retries[0]['channels'] == ['telegram'] &&
  $sent.count { |ch, _| ch == 'imessage' } == 1
$tg_down = false
notifier.tick
check 'retry waits for its time', $sent.none? { |ch, _| ch == 'telegram' }
store.with { |s| s['notify']['retry'].each { |r| r['due'] = Lab.iso(Lab.now - 1) } }
notifier.tick
check 'retry delivered once the network is back', $sent.count { |ch, m| ch == 'telegram' && m['text'] == 'Проверка повтора' } == 1 &&
  store.read { |s| s['notify']['retry'].empty? }

# ---------------------------------------------------------------- no empty weekly/monthly summaries
$sent.clear
store.with { |s| s['trades'].clear; s['notify'].delete('monthly') }
notifier.send(:summaries, store.config.merge('notify_weekly' => true, 'notify_morning' => false, 'notify_daily' => false))
check 'no monthly summary for a month without trades', $sent.none? { |_, m| m.is_a?(Hash) && m['text'].to_s.include?('📈') }

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
