# Market data: real-time quotes from Finnhub (free API key), or synthetic demo prices for testing.
# Also the USD->EUR rate (European Central Bank reference rate via frankfurter.dev).
module Lab
  class Market
    QUOTE_TTL = 15          # seconds a quote stays cached
    MAX_CALLS_PER_MIN = 50  # Finnhub free plan allows 60
    FRESH_MINUTES = 10      # a quote older than this means the market is closed

    DEMO_BASE = { 'SPY' => 600, 'QQQ' => 520, 'XLE' => 90, 'USO' => 75, 'GLD' => 240, 'TLT' => 90, 'ITA' => 160,
                  'LMT' => 480, 'NVDA' => 140, 'AAPL' => 230, 'JETS' => 22 }.freeze

    def initialize(store)
      @store = store
      @cache = {}
      @calls = []
      @lock = Mutex.new
      @fx = { 'rate' => 0.92, 'date' => nil, 'fetched' => Time.at(0) }
      @demo = {}
    end

    def demo?
      @store.config['demo_prices']
    end

    def available?
      demo? || !@store.config['finnhub_key'].to_s.empty?
    end

    # => { 'price' => Float, 'prev_close' => Float, 'time' => Time, 'fresh' => bool } or nil
    def quote(ticker)
      return demo_quote(ticker) if demo?
      key = @store.config['finnhub_key']
      return nil if key.to_s.empty?
      @lock.synchronize do
        c = @cache[ticker]
        return c[:q] if c && Time.now - c[:at] < QUOTE_TTL
      end
      return nil unless take_call_slot
      code, d = Http.get_json("https://finnhub.io/api/v1/quote?symbol=#{URI.encode_www_form_component(ticker)}",
                              headers: { 'X-Finnhub-Token' => key })
      if code == 401 || code == 403
        @store.status('prices', 'error' => Lab.t('Finnhub отклонил ключ или этот тикер недоступен на бесплатном тарифе'))
        return nil
      end
      return nil unless code == 200 && d.is_a?(Hash) && d['c'].to_f > 0
      t = Time.at(d['t'].to_i).utc
      q = { 'price' => d['c'].to_f, 'prev_close' => d['pc'].to_f, 'time' => t,
            'fresh' => (Time.now.utc - t) / 60.0 < FRESH_MINUTES }
      @lock.synchronize { @cache[ticker] = { q: q, at: Time.now } }
      @store.status('prices', 'ok' => true)
      q
    rescue StandardError => e
      @store.status('prices', 'error' => e.message)
      nil
    end

    def usd_to_eur
      if Time.now - @fx['fetched'] > 3600
        code, d = Http.get_json('https://api.frankfurter.dev/v1/latest?base=USD&symbols=EUR')
        if code == 200 && d.is_a?(Hash) && d.dig('rates', 'EUR')
          @fx = { 'rate' => d['rates']['EUR'].to_f, 'date' => d['date'], 'fetched' => Time.now }
        else
          @fx['fetched'] = Time.now - 3000 # retry in ~10 min
        end
      end
      @fx['rate']
    rescue StandardError
      @fx['rate']
    end

    def fx_info
      { 'usd_eur' => @fx['rate'], 'date' => @fx['date'] }
    end

    # Generic cached Finnhub GET (company profile, analyst recommendations, company news).
    # Returns parsed JSON or nil. Shares the per-minute call budget with quotes.
    def finnhub(path, ttl)
      key = @store.config['finnhub_key']
      return nil if key.to_s.empty?
      @lock.synchronize do
        c = @cache[path]
        return c[:q] if c && Time.now - c[:at] < ttl
      end
      return nil unless take_call_slot
      code, d = Http.get_json("https://finnhub.io/api/v1#{path}", headers: { 'X-Finnhub-Token' => key })
      d = nil unless code == 200
      @lock.synchronize { @cache[path] = { q: d, at: Time.now } }
      d
    rescue StandardError
      nil
    end

    private

    def take_call_slot
      @lock.synchronize do
        @calls.reject! { |t| Time.now - t > 60 }
        return false if @calls.size >= MAX_CALLS_PER_MIN
        @calls << Time.now
        true
      end
    end

    # Random walk with slight mean reversion; "market" is always open in demo mode.
    def demo_quote(ticker)
      @lock.synchronize do
        base = DEMO_BASE[ticker] || (50 + (ticker.bytes.sum % 200))
        st = (@demo[ticker] ||= { 'price' => base.to_f, 'at' => Time.now })
        steps = ((Time.now - st['at']) / 5).floor
        steps.times do
          st['price'] *= 1 + (rand - 0.5) * 0.004 + (base - st['price']) / base * 0.001
        end
        st['at'] += steps * 5
        { 'price' => st['price'].round(2), 'prev_close' => base.to_f, 'time' => Time.now.utc, 'fresh' => true }
      end
    end
  end
end
