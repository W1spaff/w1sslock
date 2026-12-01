# Trading-terminal data: economic calendar, earnings calendar, market overview, fear gauge, world sessions.
# The trader and the notifier use it too (pause around big releases, skip earnings days, smaller size in panic).
module Lab
  class Terminal
    OVERVIEW = {
      'indices' => %w[SPY QQQ DIA IWM],
      'sectors' => %w[XLK XLF XLE XLV XLY XLP XLI XLB XLU XLRE XLC],
      'commodities' => %w[GLD SLV USO UNG DBA],
      'bonds' => %w[TLT IEF SHY],
      'world' => %w[EWG EWJ FXI EEM],
      'crypto' => %w[IBIT COIN],
      'fear' => %w[VIXY]
    }.freeze
    NAMES = {
      'SPY' => 'S&P 500', 'QQQ' => 'Nasdaq 100', 'DIA' => 'Dow Jones', 'IWM' => 'Russell 2000',
      'XLK' => 'Технологии', 'XLF' => 'Финансы', 'XLE' => 'Энергетика', 'XLV' => 'Здравоохранение', 'XLY' => 'Потребительский (циклич.)',
      'XLP' => 'Потребительский (базовый)', 'XLI' => 'Промышленность', 'XLB' => 'Материалы', 'XLU' => 'Коммунальные', 'XLRE' => 'Недвижимость',
      'XLC' => 'Связь и медиа', 'GLD' => 'Золото', 'SLV' => 'Серебро', 'USO' => 'Нефть', 'UNG' => 'Газ', 'DBA' => 'Агро',
      'TLT' => 'Облигации США 20+ лет', 'IEF' => 'Облигации США 7–10 лет', 'SHY' => 'Облигации США 1–3 года',
      'EWG' => 'Германия', 'EWJ' => 'Япония', 'FXI' => 'Китай', 'EEM' => 'Развивающиеся рынки', 'IBIT' => 'Биткоин', 'COIN' => 'Coinbase',
      'VIXY' => 'Индикатор страха (VIX)'
    }.freeze

    def initialize(store, market)
      @store = store
      @market = market
      @cache = {}
      @lock = Mutex.new
    end

    # ---------------------------------------------------------------- economic calendar (ForexFactory weekly feed)
    # The feed allows very few requests: keep the last copy on disk and refresh at most once an hour.
    def economic(force: false)
      cached(:econ, 3600, force) do
        saved = @store.read { |s| s['econ_calendar'] }
        next saved['events'] if !force && saved && Lab.minutes_since(saved['at']) < 60
        code, d = Http.get_json('https://nfs.faireconomy.media/ff_calendar_thisweek.json')
        next(saved && saved['events']) unless code == 200 && d.is_a?(Array)
        events = d.map do |e|
          t = Lab.parse_time(e['date'])
          next unless t
          { 'time' => Lab.iso(t), 'country' => e['country'], 'title' => e['title'], 'impact' => e['impact'].to_s.downcase,
            'forecast' => e['forecast'].to_s, 'previous' => e['previous'].to_s }
        end.compact.sort_by { |e| e['time'] }
        @store.with { |s| s['econ_calendar'] = { 'at' => Lab.iso, 'events' => events } }
        events
      end || []
    end

    # High-impact releases for currencies that move US markets most: USD and EUR.
    def big_event_near(minutes)
      now = Lab.now
      economic.find do |e|
        e['impact'] == 'high' && %w[USD EUR].include?(e['country']) &&
          ((Lab.parse_time(e['time']) - now) / 60.0).abs <= minutes
      end
    end

    # The next release the trader will pause for (high impact, USD or EUR)
    def next_big_event
      now = Lab.now
      economic.find { |e| e['impact'] == 'high' && %w[USD EUR].include?(e['country']) && Lab.parse_time(e['time']) >= now - 15 * 60 }
    end

    # ---------------------------------------------------------------- earnings calendar (Finnhub, next 7 days)
    def earnings
      cached(:earn, 6 * 3600) do
        key = @store.config['finnhub_key']
        next nil if key.to_s.empty?
        from = Time.now.strftime('%Y-%m-%d')
        to = (Time.now + 7 * 86_400).strftime('%Y-%m-%d')
        d = @market.finnhub("/calendar/earnings?from=#{from}&to=#{to}", 6 * 3600)
        next nil unless d.is_a?(Hash)
        Array(d['earningsCalendar']).map do |e|
          { 'ticker' => e['symbol'], 'date' => e['date'], 'hour' => e['hour'], 'eps_estimate' => e['epsEstimate'],
            'revenue_estimate' => e['revenueEstimate'] }
        end
      end || []
    end

    def earnings_today?(ticker)
      today = Time.now.strftime('%Y-%m-%d')
      earnings.any? { |e| e['ticker'] == ticker && e['date'] == today }
    end

    # ---------------------------------------------------------------- market overview and mood
    def overview
      cached(:overview, 60) do
        # 6 parallel requests (the market's own call limiter still keeps us under Finnhub's free limit)
        quotes = {}
        lock = Mutex.new
        queue = Queue.new
        OVERVIEW.values.flatten.each { |t| queue << t }
        Array.new(6) do
          Thread.new do
            while (t = (queue.pop(true) rescue nil))
              q = (@market.quote(t) rescue nil)
              v = q && { 'price' => q['price'], 'change_pct' => q['prev_close'].to_f > 0 ? ((q['price'] / q['prev_close'] - 1) * 100).round(2) : nil }
              lock.synchronize { quotes[t] = v }
            end
          end
        end.each(&:join)
        OVERVIEW.values.flatten.map { |t| [t, quotes[t]] }.to_h
      end || {}
    end

    # calm | normal | stress - from the fear gauge and the S&P 500 move today
    def regime
      o = overview
      vix = o.dig('VIXY', 'change_pct')
      spy = o.dig('SPY', 'change_pct')
      return 'unknown' if vix.nil? && spy.nil?
      return 'stress' if vix.to_f >= 8 || spy.to_f <= -2
      return 'calm' if vix.to_f <= -3 && spy.to_f >= 0
      'normal'
    end

    def market_status
      cached(:status, 60) do
        d = @market.finnhub('/stock/market-status?exchange=US', 60)
        d.is_a?(Hash) ? d.slice('isOpen', 'session', 'holiday') : nil
      end
    end

    # ---------------------------------------------------------------- world sessions (local exchange hours)
    SESSIONS = [
      ['Токио', 'jp', 9 * 60, 15 * 60 + 30], ['Шанхай', 'cn', 9 * 60 + 30, 15 * 60], ['Франкфурт', 'eu', 9 * 60, 17 * 60 + 30],
      ['Лондон', 'uk', 8 * 60, 16 * 60 + 30], ['Нью-Йорк', 'us', 9 * 60 + 30, 16 * 60]
    ].freeze

    def sessions
      now = Time.now.utc
      SESSIONS.map do |name, zone, open, close|
        local = now + utc_offset(zone, now)
        mins = local.hour * 60 + local.min
        weekday = !(local.saturday? || local.sunday?)
        is_open = weekday && mins >= open && mins < close
        { 'name' => Lab.t(name), 'open' => is_open, 'local_time' => local.strftime('%H:%M'),
          'opens_at' => format('%02d:%02d', open / 60, open % 60), 'closes_at' => format('%02d:%02d', close / 60, close % 60),
          'minutes_to_change' => is_open ? close - mins : (weekday && mins < open ? open - mins : nil) }
      end
    end

    private

    # Offsets with daylight saving: US (2nd Sun Mar - 1st Sun Nov), EU/UK (last Sun Mar - last Sun Oct).
    def utc_offset(zone, t)
      case zone
      when 'jp' then 9 * 3600
      when 'cn' then 8 * 3600
      when 'us' then (us_dst?(t) ? -4 : -5) * 3600
      when 'uk' then (eu_dst?(t) ? 1 : 0) * 3600
      when 'eu' then (eu_dst?(t) ? 2 : 1) * 3600
      else 0
      end
    end

    def nth_sunday(year, month, n)
      d = Time.utc(year, month, 1)
      d += 86_400 until d.sunday?
      d + (n - 1) * 7 * 86_400
    end

    def last_sunday(year, month)
      d = Time.utc(year, month + 1, 1) - 86_400
      d -= 86_400 until d.sunday?
      d
    end

    def us_dst?(t)
      t >= nth_sunday(t.year, 3, 2) + 7 * 3600 && t < nth_sunday(t.year, 11, 1) + 6 * 3600
    end

    def eu_dst?(t)
      t >= last_sunday(t.year, 3) + 3600 && t < last_sunday(t.year, 10) + 3600
    end

    def cached(key, ttl, force = false)
      @lock.synchronize do
        c = @cache[key]
        return c[:v] if !force && c && Time.now - c[:at] < ttl && !c[:v].nil?
      end
      v = yield
      @lock.synchronize { @cache[key] = { v: v, at: Time.now } } unless v.nil?
      v
    rescue StandardError
      @lock.synchronize { @cache[key] && @cache[key][:v] }
    end
  end
end
