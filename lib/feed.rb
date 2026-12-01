# Prices for the trading terminal (page /trade): bid/ask quotes and candles.
#
# Real data only, from three free sources:
#   - Binance (no key): crypto and PAXG (gold-backed token) - real bid/ask and real candles for every timeframe
#   - Finnhub (existing key): US stocks/ETFs - real last price; no bid/ask on the free plan -> spread is MODELLED
#     and marked as such; candles are built by the app itself from its own price samples (history starts at launch)
#   - Twelve Data (free key, optional): spot gold/silver and currency pairs - real prices and candles; the free plan
#     gives 800 requests a day, so only instruments in use are refreshed (once a minute) and a daily budget is kept
# Nothing is ever invented: without data an instrument is shown as "no data" and cannot be traded.
require 'json'
require 'time'

module Lab
  class Feed
    # symbol => spec. contract: units per 1 lot; leverage: EU retail limits (ESMA) for a demo account.
    INSTRUMENTS = {
      'BTCUSD' => { 'src' => 'binance', 'id' => 'BTCUSDT', 'name' => 'Bitcoin', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 2 },
      'ETHUSD' => { 'src' => 'binance', 'id' => 'ETHUSDT', 'name' => 'Ethereum', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 2 },
      'SOLUSD' => { 'src' => 'binance', 'id' => 'SOLUSDT', 'name' => 'Solana', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 2 },
      'BNBUSD' => { 'src' => 'binance', 'id' => 'BNBUSDT', 'name' => 'BNB', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 2 },
      'XRPUSD' => { 'src' => 'binance', 'id' => 'XRPUSDT', 'name' => 'XRP', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 4 },
      'ADAUSD' => { 'src' => 'binance', 'id' => 'ADAUSDT', 'name' => 'Cardano', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 4 },
      'DOGEUSD' => { 'src' => 'binance', 'id' => 'DOGEUSDT', 'name' => 'Dogecoin', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 5 },
      'LTCUSD' => { 'src' => 'binance', 'id' => 'LTCUSDT', 'name' => 'Litecoin', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 2 },
      'PAXGUSD' => { 'src' => 'binance', 'id' => 'PAXGUSDT', 'name' => 'PAX Gold (токен золота)', 'class' => 'crypto', 'contract' => 1, 'leverage' => 2, 'digits' => 2 },
      'XAUUSD' => { 'src' => 'twelvedata', 'id' => 'XAU/USD', 'name' => 'Золото', 'class' => 'metal', 'contract' => 100, 'leverage' => 20, 'digits' => 2, 'half_spread' => 0.15 },
      'XAGUSD' => { 'src' => 'twelvedata', 'id' => 'XAG/USD', 'name' => 'Серебро', 'class' => 'metal', 'contract' => 5000, 'leverage' => 10, 'digits' => 3, 'half_spread' => 0.015 },
      'EURUSD' => { 'src' => 'twelvedata', 'id' => 'EUR/USD', 'name' => 'Евро / доллар', 'class' => 'forex', 'contract' => 100_000, 'leverage' => 30, 'digits' => 5, 'half_spread' => 0.00006 },
      'GBPUSD' => { 'src' => 'twelvedata', 'id' => 'GBP/USD', 'name' => 'Фунт / доллар', 'class' => 'forex', 'contract' => 100_000, 'leverage' => 30, 'digits' => 5, 'half_spread' => 0.00008 },
      'AUDUSD' => { 'src' => 'twelvedata', 'id' => 'AUD/USD', 'name' => 'Австралийский доллар / доллар', 'class' => 'forex', 'contract' => 100_000, 'leverage' => 20, 'digits' => 5, 'half_spread' => 0.00008 },
      'AAPL' => { 'src' => 'finnhub', 'id' => 'AAPL', 'name' => 'Apple', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'MSFT' => { 'src' => 'finnhub', 'id' => 'MSFT', 'name' => 'Microsoft', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'NVDA' => { 'src' => 'finnhub', 'id' => 'NVDA', 'name' => 'NVIDIA', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'TSLA' => { 'src' => 'finnhub', 'id' => 'TSLA', 'name' => 'Tesla', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'AMZN' => { 'src' => 'finnhub', 'id' => 'AMZN', 'name' => 'Amazon', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'GOOGL' => { 'src' => 'finnhub', 'id' => 'GOOGL', 'name' => 'Alphabet', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'META' => { 'src' => 'finnhub', 'id' => 'META', 'name' => 'Meta', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'SPY' => { 'src' => 'finnhub', 'id' => 'SPY', 'name' => 'S&P 500 ETF', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'QQQ' => { 'src' => 'finnhub', 'id' => 'QQQ', 'name' => 'Nasdaq 100 ETF', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 },
      'GLD' => { 'src' => 'finnhub', 'id' => 'GLD', 'name' => 'Gold ETF', 'class' => 'stock', 'contract' => 100, 'leverage' => 5, 'digits' => 2 }
    }.freeze

    TIMEFRAMES = { 'M1' => 60, 'M5' => 300, 'M15' => 900, 'M30' => 1800, 'H1' => 3600, 'H4' => 14_400, 'D1' => 86_400, 'W1' => 604_800 }.freeze
    BINANCE_TF = { 'M1' => '1m', 'M5' => '5m', 'M15' => '15m', 'M30' => '30m', 'H1' => '1h', 'H4' => '4h', 'D1' => '1d', 'W1' => '1w' }.freeze
    TWELVE_TF = { 'M1' => '1min', 'M5' => '5min', 'M15' => '15min', 'M30' => '30min', 'H1' => '1h', 'H4' => '4h', 'D1' => '1day', 'W1' => '1week' }.freeze
    TWELVE_DAILY_BUDGET = 760 # free plan: 800 credits a day, keep a margin
    STOCK_HALF_SPREAD = 0.0001 # 0.01 % each side - modelled, Finnhub free gives no bid/ask
    TICKS_KEEP = 30_000

    attr_reader :errors

    def initialize(store, market, ticks_path: nil)
      @store = store
      @market = market
      @lock = Mutex.new
      @cache = {}
      @active = {} # symbol => last time someone looked at it (Twelve Data refreshes only these)
      @errors = {}
      @ticks_path = ticks_path || File.join(DATA_DIR, 'ticks.json')
      @ticks = load_ticks
      @ticks_saved = Time.now
    end

    def spec(sym)
      INSTRUMENTS[sym]
    end

    def twelve_key
      @store.config['twelvedata_key'].to_s
    end

    # Mark symbols as in use (open positions, pending orders, the chart or quote list on screen)
    def touch(symbols)
      now = Time.now
      @lock.synchronize { Array(symbols).each { |s| @active[s] = now } }
    end

    # ---------------------------------------------------------------- quotes
    # => { sym => { bid, ask, last, change_pct, high, low, time, source, spread_real, tradable, note } }
    # focus: symbols that need fresh prices (chart, positions, orders); the rest of a list may be a few minutes old
    def quotes(symbols, focus: nil)
      symbols = symbols.select { |s| INSTRUMENTS.key?(s) }
      focus ||= symbols
      touch(focus)
      out = {}
      binance = symbols.select { |s| INSTRUMENTS[s]['src'] == 'binance' }
      out.merge!(binance_quotes(binance)) unless binance.empty?
      symbols.select { |s| INSTRUMENTS[s]['src'] == 'finnhub' }.each { |s| out[s] = finnhub_quote(s) }
      twelve = symbols.select { |s| INSTRUMENTS[s]['src'] == 'twelvedata' }
      out.merge!(twelve_quotes(twelve, focus)) unless twelve.empty?
      symbols.each { |s| out[s] ||= { 'tradable' => false, 'note' => Lab.t('нет данных') } }
      out
    end

    def quote(sym)
      quotes([sym])[sym]
    end

    # ---------------------------------------------------------------- candles
    # => [[epoch_seconds, open, high, low, close], ...] oldest first, plus a note about where they come from
    def candles(sym, tf, limit = 300)
      sp = INSTRUMENTS[sym]
      raise Lab.t('Неизвестный инструмент') unless sp
      raise Lab.t('Неизвестный таймфрейм') unless TIMEFRAMES.key?(tf)
      touch([sym])
      case sp['src']
      when 'binance'
        bars = cached("kl:#{sym}:#{tf}", tf == 'M1' ? 5 : 20) do
          code, d = Http.get_json("https://api.binance.com/api/v3/klines?symbol=#{sp['id']}&interval=#{BINANCE_TF[tf]}&limit=#{limit.clamp(10, 1000)}")
          raise "Binance HTTP #{code}" unless code == 200 && d.is_a?(Array)
          d.map { |k| [k[0] / 1000, k[1].to_f, k[2].to_f, k[3].to_f, k[4].to_f] }
        end
        { 'bars' => bars, 'source' => 'Binance', 'note' => nil }
      when 'twelvedata'
        return { 'bars' => [], 'source' => 'Twelve Data', 'note' => Lab.t('Нужен бесплатный ключ Twelve Data (Настройки)') } if twelve_key.empty?
        ttl = { 'M1' => 60, 'M5' => 120, 'M15' => 300 }[tf] || 600
        bars = cached("td:#{sym}:#{tf}", ttl) do
          raise Lab.t('Дневной лимит Twelve Data исчерпан — данные обновятся завтра') unless twelve_spend(1)
          code, d = Http.get_json("https://api.twelvedata.com/time_series?symbol=#{URI.encode_www_form_component(sp['id'])}&interval=#{TWELVE_TF[tf]}&outputsize=#{limit.clamp(10, 1000)}&timezone=UTC&apikey=#{URI.encode_www_form_component(twelve_key)}")
          raise(d.is_a?(Hash) && d['message'] ? "Twelve Data: #{d['message'][0, 120]}" : "Twelve Data HTTP #{code}") unless code == 200 && d.is_a?(Hash) && d['values']
          d['values'].map { |v| [Time.parse("#{v['datetime']} UTC").to_i, v['open'].to_f, v['high'].to_f, v['low'].to_f, v['close'].to_f] }.reverse
        end
        { 'bars' => bars, 'source' => 'Twelve Data', 'note' => nil }
      else
        { 'bars' => tick_candles(sym, TIMEFRAMES[tf], limit), 'source' => 'Finnhub',
          'note' => Lab.t('Свечи построены приложением из собственных замеров цены (каждую минуту, пока биржа открыта) — история начинается с момента запуска') }
      end
    end

    # ---------------------------------------------------------------- stock price samples (for stock candles)
    # Called once a minute by the server: one Finnhub call per stock (cached 15 s by Market).
    def sample_stocks
      INSTRUMENTS.each do |sym, sp|
        next unless sp['src'] == 'finnhub'
        q = @market.quote(sp['id'])
        next unless q && q['fresh'] && q['price'] && !@market.demo?
        add_tick(sym, Time.now.to_i, q['price'])
      end
      save_ticks if Time.now - @ticks_saved > 300
    end

    def add_tick(sym, epoch, price)
      @lock.synchronize do
        list = (@ticks[sym] ||= [])
        list << [epoch, price.to_f] unless list.last && list.last[0] == epoch
        list.shift(list.size - TICKS_KEEP) if list.size > TICKS_KEEP
      end
    end

    def save_ticks
      data = @lock.synchronize { JSON.generate(@ticks) }
      tmp = "#{@ticks_path}.tmp"
      File.write(tmp, data)
      File.rename(tmp, @ticks_path)
      @ticks_saved = Time.now
    rescue StandardError => e
      @errors['ticks'] = e.message
    end

    def twelve_status
      day = Time.now.utc.strftime('%F')
      used = @store.read { |s| (s['mt'] || {}).dig('twelve', day).to_i }
      { 'key' => !twelve_key.empty?, 'used_today' => used, 'budget' => TWELVE_DAILY_BUDGET }
    end

    private

    def tick_candles(sym, step, limit)
      ticks = @lock.synchronize { (@ticks[sym] || []).dup }
      bars = []
      ticks.each do |t, p|
        start = t - t % step
        if bars.last && bars.last[0] == start
          b = bars.last
          b[2] = p if p > b[2]
          b[3] = p if p < b[3]
          b[4] = p
        else
          bars << [start, p, p, p, p]
        end
      end
      bars.last(limit)
    end

    def binance_quotes(symbols)
      ids = symbols.map { |s| INSTRUMENTS[s]['id'] }
      enc = URI.encode_www_form_component(JSON.generate(ids.sort))
      books = cached("bk:#{ids.sort.join}", 1) do
        code, d = Http.get_json("https://api.binance.com/api/v3/ticker/bookTicker?symbols=#{enc}")
        raise "Binance HTTP #{code}" unless code == 200 && d.is_a?(Array)
        d.map { |x| [x['symbol'], x] }.to_h
      end
      days = (cached("24:#{ids.sort.join}", 20) do
        code, d = Http.get_json("https://api.binance.com/api/v3/ticker/24hr?symbols=#{enc}")
        raise "Binance HTTP #{code}" unless code == 200 && d.is_a?(Array)
        d.map { |x| [x['symbol'], x] }.to_h
      end rescue {})
      now = Lab.iso
      symbols.map do |s|
        b = books[INSTRUMENTS[s]['id']]
        next [s, { 'tradable' => false, 'note' => Lab.t('нет данных') }] unless b
        d = days[INSTRUMENTS[s]['id']] || {}
        bid = b['bidPrice'].to_f
        ask = b['askPrice'].to_f
        [s, { 'bid' => bid, 'ask' => ask, 'last' => ((bid + ask) / 2), 'change_pct' => d['priceChangePercent']&.to_f,
              'high' => d['highPrice']&.to_f, 'low' => d['lowPrice']&.to_f, 'time' => now, 'source' => 'Binance',
              'spread_real' => true, 'tradable' => bid > 0 && ask > 0 }]
      end.to_h
    rescue StandardError => e
      @errors['binance'] = e.message
      symbols.map { |s| [s, { 'tradable' => false, 'note' => Lab.t('нет связи с Binance') }] }.to_h
    end

    def finnhub_quote(sym)
      # The auto-trader's "demo prices" are random numbers - never show them as market prices here
      return { 'tradable' => false, 'note' => Lab.t('Включены демо-цены — выключите их в Настройках') } if @market.demo?
      return { 'tradable' => false, 'note' => Lab.t('Нужен ключ Finnhub (Настройки)') } unless @market.available?
      # Finnhub's free limit is shared with the auto-trader: keep each stock price 20 s, fall back to the last one
      q = (cached("fq:#{sym}", 20) { @market.quote(INSTRUMENTS[sym]['id']) || raise('no quote') } rescue nil)
      q ||= @lock.synchronize { @cache["fq:#{sym}"] && @cache["fq:#{sym}"][:v] }
      return { 'tradable' => false, 'note' => Lab.t('нет данных') } unless q && q['price']
      p = q['price'].to_f
      half = [p * STOCK_HALF_SPREAD, 0.01].max
      { 'bid' => (p - half).round(2), 'ask' => (p + half).round(2), 'last' => p,
        'change_pct' => q['prev_close'].to_f > 0 ? ((p / q['prev_close'] - 1) * 100).round(2) : nil,
        'time' => q['time'].respond_to?(:utc) ? Lab.iso(q['time']) : Lab.iso, 'source' => 'Finnhub', 'spread_real' => false,
        'tradable' => q['fresh'] ? true : false, 'note' => q['fresh'] ? nil : Lab.t('биржа закрыта') }
    end

    # One batch request per minute for the instruments in use; others keep their last price.
    # Free plan: 800 requests a day. Focused symbols refresh every 2 min, the rest of the list every 15 min,
    # and nothing while the market is closed (weekend) - checked again every 30 min.
    def twelve_quotes(symbols, focus)
      return symbols.map { |s| [s, { 'tradable' => false, 'note' => Lab.t('Нужен бесплатный ключ Twelve Data (Настройки)') }] }.to_h if twelve_key.empty?
      stale = symbols.select do |s|
        c = @lock.synchronize { @cache["tq:#{s}"] }
        next true if c.nil?
        age = Time.now - c[:at]
        next age > 1800 unless c[:v]['tradable']
        age > (focus.include?(s) ? 120 : 900)
      end
      fetch_twelve(stale) unless stale.empty?
      symbols.map do |s|
        c = @lock.synchronize { @cache["tq:#{s}"] }
        next [s, { 'tradable' => false, 'note' => @errors['twelvedata'] || Lab.t('нет данных') }] unless c
        [s, c[:v]]
      end.to_h
    end

    def fetch_twelve(symbols)
      return unless twelve_spend(symbols.size)
      ids = symbols.map { |s| INSTRUMENTS[s]['id'] }.join(',')
      code, d = Http.get_json("https://api.twelvedata.com/quote?symbol=#{URI.encode_www_form_component(ids)}&apikey=#{URI.encode_www_form_component(twelve_key)}")
      raise "Twelve Data HTTP #{code}" unless code == 200 && d.is_a?(Hash)
      raise "Twelve Data: #{d['message'][0, 120]}" if d['status'] == 'error'
      per = symbols.size == 1 ? { INSTRUMENTS[symbols[0]]['id'] => d } : d
      symbols.each do |s|
        x = per[INSTRUMENTS[s]['id']]
        next unless x.is_a?(Hash) && x['close']
        p = x['close'].to_f
        half = INSTRUMENTS[s]['half_spread']
        open = x['is_market_open'] != false
        v = { 'bid' => (p - half).round(INSTRUMENTS[s]['digits']), 'ask' => (p + half).round(INSTRUMENTS[s]['digits']), 'last' => p,
              'change_pct' => x['percent_change']&.to_f&.round(2), 'high' => x['high']&.to_f, 'low' => x['low']&.to_f,
              'time' => x['timestamp'] ? Lab.iso(Time.at(x['timestamp'].to_i)) : Lab.iso, 'source' => 'Twelve Data',
              'spread_real' => false, 'tradable' => open, 'note' => open ? nil : Lab.t('рынок закрыт') }
        @lock.synchronize { @cache["tq:#{s}"] = { v: v, at: Time.now } }
      end
      @errors.delete('twelvedata')
    rescue StandardError => e
      @errors['twelvedata'] = e.message
    end

    # Daily request budget (kept in the state so a restart does not reset it)
    def twelve_spend(n)
      day = Time.now.utc.strftime('%F')
      ok = false
      @store.with do |s|
        t = ((s['mt'] ||= {})['twelve'] ||= {})
        t.delete_if { |k, _| k != day }
        if t[day].to_i + n <= TWELVE_DAILY_BUDGET
          t[day] = t[day].to_i + n
          ok = true
        end
      end
      @errors['twelvedata'] = Lab.t('Дневной лимит Twelve Data исчерпан — данные обновятся завтра') unless ok
      ok
    end

    def cached(key, ttl)
      @lock.synchronize do
        c = @cache[key]
        return c[:v] if c && Time.now - c[:at] < ttl
      end
      v = yield
      @lock.synchronize { @cache[key] = { v: v, at: Time.now } }
      v
    end

    def load_ticks
      File.exist?(@ticks_path) ? JSON.parse(File.read(@ticks_path)) : {}
    rescue StandardError
      {}
    end
  end
end
