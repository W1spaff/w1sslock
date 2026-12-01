# Strategy lab: other ways to invest, compared side by side on REAL prices and rates - virtual money only.
#
# Every strategy gets the same virtual 10 000 EUR on the same day and is then valued with real data:
#   - ETFs and crypto: real prices (Finnhub; Bitcoin/Ether via Binance through Finnhub)
#   - cash and bonds: real rates - euro cash at the ECB's euro short-term rate (€STR), US Treasury bills at the
#     US Treasury's average T-bill rate, Ukrainian government bonds (OVDP) at the latest auction yield (NBU)
#   - everything converted to EUR at the National Bank of Ukraine's official rates, so currency risk is included
#     (high hryvnia yields vs. a weakening hryvnia, dollar yields vs. the dollar/euro rate)
# Buying costs are charged; mixed portfolios are rebalanced monthly back to their target weights.
# If a source has no data, that strategy waits - nothing is invented. Not shown: dividends (the free price
# feed has none, so stock ETFs are slightly understated), taxes, and price swings of bonds held to maturity.
# P2P lending has no free data source, so it is tracked from the user's own entries (see ManualAssets).
require 'date'
require 'json'

module Lab
  class Strategies
    START_CAPITAL = 10_000.0
    SNAPSHOT_MIN = 30
    KEEP_POINTS = 12_000
    RATES_EVERY = 6 * 3600

    STRATEGIES = [
      { 'id' => 'news_trader', 'name' => 'Новостной трейдер (это приложение)', 'risk' => 'высокий', 'link' => true,
        'about' => 'Автоматические короткие сделки по проверенным новостям. Результат — виртуальный счёт автотрейдера с момента старта сравнения.' },
      { 'id' => 'sp500', 'name' => 'Индекс S&P 500', 'risk' => 'средний–высокий', 'weights' => { 'SPY' => 1.0 },
        'about' => 'Купить и держать 500 крупнейших компаний США одним фондом. Почти без действий и с минимальными расходами.' },
      { 'id' => 'world_6040', 'name' => 'Классика 60/40 (акции мира и облигации)', 'risk' => 'средний', 'rebalance' => true,
        'weights' => { 'SPY' => 0.40, 'EEM' => 0.10, 'EWG' => 0.05, 'EWJ' => 0.05, 'IEF' => 0.20, 'TLT' => 0.20 },
        'about' => '60% акций (США, развивающиеся рынки, Германия, Япония) и 40% облигаций США. Раз в месяц доли возвращаются к целевым.' },
      { 'id' => 'permanent', 'name' => 'Постоянный портфель (4 × 25%)', 'risk' => 'низкий–средний', 'rebalance' => true,
        'weights' => { 'SPY' => 0.25, 'TLT' => 0.25, 'GLD' => 0.25, 'tbill_usd' => 0.25 },
        'about' => 'Поровну акций, длинных облигаций, золота и кэша (казначейские векселя). Рассчитан на любую погоду на рынке.' },
      { 'id' => 'gold', 'name' => 'Золото', 'risk' => 'средний', 'weights' => { 'GLD' => 1.0 },
        'about' => 'Фонд физического золота. Защита в кризис, но без процентного дохода.' },
      { 'id' => 'cash_eur', 'name' => 'Евро-кэш по ставке ЕЦБ (€STR)', 'risk' => 'очень низкий', 'weights' => { 'cash_eur' => 1.0 },
        'about' => 'Как вклад или фонд денежного рынка в евро: доход по рыночной ставке, почти без колебаний.' },
      { 'id' => 'tbill_usd', 'name' => 'Казначейские векселя США', 'risk' => 'низкий + курс доллара', 'weights' => { 'tbill_usd' => 1.0 },
        'about' => 'Краткосрочный долг США в долларах. Доход по ставке, но в евро результат зависит от курса доллара.' },
      { 'id' => 'ovdp_uah', 'name' => 'ОВДП в гривне', 'risk' => 'курс гривны', 'weights' => { 'ovdp_uah' => 1.0 },
        'about' => 'Гособлигации Украины в гривне по доходности последнего размещения. Высокая ставка, но в евро её съедает падение гривны.' },
      { 'id' => 'ovdp_usd', 'name' => 'Валютные ОВДП (доллар)', 'risk' => 'низкий + курс доллара', 'weights' => { 'ovdp_usd' => 1.0 },
        'about' => 'Гособлигации Украины в долларах по доходности последнего размещения.' },
      { 'id' => 'crypto', 'name' => 'Крипта 50/50 (Bitcoin и Ether)', 'risk' => 'очень высокий', 'rebalance' => true,
        'weights' => { 'BINANCE:BTCUSDT' => 0.5, 'BINANCE:ETHUSDT' => 0.5 },
        'about' => 'Половина в биткоине, половина в эфире. Возможны падения на 50–80%.' }
    ].freeze

    # rate assets: currency and where the rate comes from
    RATE_ASSETS = { 'cash_eur' => 'EUR', 'tbill_usd' => 'USD', 'ovdp_uah' => 'UAH', 'ovdp_usd' => 'USD' }.freeze

    def initialize(store, market, rates, trader)
      @store = store
      @market = market
      @rates = rates
      @trader = trader
    end

    # Every few minutes from the main loop: start strategies that can start, accrue interest, rebalance, snapshot.
    def tick
      refresh_rates
      now = Time.now
      st = @store.read { |s| (s['strategies'] || {}).dup }
      return if st['last_tick'] && now - Lab.parse_time(st['last_tick']) < SNAPSHOT_MIN * 60
      prices = {}
      STRATEGIES.each do |d|
        next if d['link']
        d['weights'].each_key { |a| prices[a] ||= price_eur(a) unless RATE_ASSETS.key?(a) }
      end
      @store.with do |s|
        lab = (s['strategies'] ||= { 'items' => {} })
        lab['started_at'] ||= Lab.iso
        lab['items'] ||= {}
        STRATEGIES.each do |d|
          item = (lab['items'][d['id']] ||= { 'units' => {}, 'balances' => {}, 'history' => [], 'fees_eur' => 0.0, 'income_eur' => 0.0 })
          d['link'] ? link_news_trader(item) : run(d, item, prices)
        end
        lab['last_tick'] = Lab.iso
      end
    end

    def payload
      lab = @store.read { |s| JSON.parse(JSON.generate(s['strategies'] || {})) }
      items = lab['items'] || {}
      list = STRATEGIES.map do |d|
        it = items[d['id']] || {}
        hist = it['history'] || []
        value = hist.last && hist.last[1]
        { 'id' => d['id'], 'name' => d['name'], 'risk' => d['risk'], 'about' => d['about'],
          'weights' => d['weights'], 'started_at' => it['started_at'], 'waiting' => it['waiting'],
          'value' => value, 'return_pct' => value ? ((value / START_CAPITAL - 1) * 100).round(3) : nil,
          'max_drawdown_pct' => drawdown(hist), 'volatility_pct' => volatility(hist),
          'fees_eur' => it['fees_eur'].to_f.round(2), 'income_eur' => it['income_eur'].to_f.round(2),
          'history' => downsample(hist, 300) }
      end
      { 'started_at' => lab['started_at'], 'strategies' => list, 'rates' => lab['rates'] || {},
        'fx' => @rates.get.slice('USD', 'EUR'), 'fx_date' => @rates.date }
    end

    private

    # ---------------------------------------------------------------- one strategy
    def run(d, item, prices)
      needed = d['weights'].keys
      unless item['started_at']
        missing = needed.reject { |a| RATE_ASSETS.key?(a) ? rate_for(a) : prices[a] }
        if missing.any? || fx_eur('USD').nil?
          item['waiting'] = Lab.t('ждём данные: {a}', a: missing.join(', ').then { |m| m.empty? ? Lab.t('курс валют') : m })
          return
        end
        item.delete('waiting')
        item['started_at'] = Lab.iso
        item['month'] = Time.now.strftime('%Y-%m')
        buy_to_weights(d, item, START_CAPITAL, prices)
      end
      accrue(item)
      if d['rebalance'] && item['month'] != Time.now.strftime('%Y-%m') && needed.all? { |a| RATE_ASSETS.key?(a) || prices[a] }
        total = value_of(item, prices)
        sell_all(item, prices)
        buy_to_weights(d, item, total, prices)
        item['month'] = Time.now.strftime('%Y-%m')
      end
      v = value_of(item, prices)
      snapshot(item, v) if v
    end

    def buy_to_weights(d, item, total_eur, prices)
      cfg = @store.config
      d['weights'].each do |a, w|
        amount = total_eur * w
        if RATE_ASSETS.key?(a)
          cur = RATE_ASSETS[a]
          item['balances'][a] = (item['balances'][a].to_f + amount / fx_eur(cur)).round(6)
        else
          fee = amount * Lab.cost_pct(a, cfg) / 100
          item['fees_eur'] += fee
          item['units'][a] = item['units'][a].to_f + (amount - fee) / prices[a]
        end
      end
      item['accrued_at'] = Lab.iso
    end

    def sell_all(item, prices)
      cfg = @store.config
      item['units'].each do |a, u|
        item['fees_eur'] += u * prices[a] * Lab.cost_pct(a, cfg) / 100
      end
      item['units'] = {}
      item['balances'] = {}
    end

    # interest on cash and bonds, compounded by elapsed time
    def accrue(item)
      last = Lab.parse_time(item['accrued_at'])
      return unless last
      days = (Time.now - last) / 86_400.0
      return if days <= 0
      item['balances'].each do |a, bal|
        r = rate_for(a)
        next unless r
        grown = bal * (1 + r / 100.0)**(days / 365.0)
        item['income_eur'] += (grown - bal) * fx_eur(RATE_ASSETS[a]).to_f
        item['balances'][a] = grown
      end
      item['accrued_at'] = Lab.iso
    end

    def value_of(item, prices)
      v = 0.0
      item['units'].each do |a, u|
        return nil unless prices[a]
        v += u * prices[a]
      end
      item['balances'].each do |a, bal|
        fx = fx_eur(RATE_ASSETS[a])
        return nil unless fx
        v += bal * fx
      end
      v
    end

    def snapshot(item, v)
      h = item['history']
      last = h.last && Lab.parse_time(h.last[0])
      return if last && Time.now - last < SNAPSHOT_MIN * 60 - 30
      h << [Lab.iso, v.round(2)]
      h.shift(h.size - KEEP_POINTS) if h.size > KEEP_POINTS
    end

    # The news trader's own virtual account, scaled to 10 000 from the day the comparison started
    def link_news_trader(item)
      eq = @trader.equity
      item['base'] ||= eq
      item['started_at'] ||= Lab.iso
      snapshot(item, START_CAPITAL * eq / item['base'])
    end

    # ---------------------------------------------------------------- prices, currencies, rates
    def price_eur(ticker)
      q = @market.quote(ticker)
      return nil unless q && q['price'].to_f > 0 && !@market.demo?
      fx = fx_eur('USD')
      fx && q['price'] * fx
    end

    # EUR per 1 unit of currency, from NBU official rates (UAH per unit)
    def fx_eur(cur)
      r = @rates.get
      return 1.0 if cur == 'EUR'
      return nil unless r['EUR'].to_f > 0 && (cur == 'UAH' || r[cur].to_f > 0)
      (cur == 'UAH' ? 1.0 : r[cur]) / r['EUR']
    end

    def rate_for(asset)
      @store.read { |s| ((s['strategies'] || {})['rates'] || {}).dig(asset, 'value') }
    end

    def refresh_rates
      last = @store.read { |s| ((s['strategies'] || {})['rates_at']) }
      return if last && Time.now - Lab.parse_time(last) < RATES_EVERY
      found = {}
      begin
        code, csv = Http.request(:get, 'https://data-api.ecb.europa.eu/service/data/EST/B.EU000A2X2A25.WT?lastNObservations=1&format=csvdata', timeout: 20)
        if code == 200
          head, row = csv.lines.first(2).map { |l| l.strip.split(',') }
          v = row && row[head.index('OBS_VALUE')].to_f
          found['cash_eur'] = { 'value' => v, 'date' => row[head.index('TIME_PERIOD')], 'source' => 'ECB €STR' } if v && v != 0
        end
      rescue StandardError
        nil
      end
      begin
        code, d = Http.get_json('https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/avg_interest_rates?sort=-record_date&page%5Bsize%5D=1&filter=security_desc:eq:Treasury%20Bills')
        x = code == 200 && d.is_a?(Hash) && Array(d['data']).first
        found['tbill_usd'] = { 'value' => x['avg_interest_rate_amt'].to_f, 'date' => x['record_date'], 'source' => 'U.S. Treasury (average T-bill rate)' } if x
      rescue StandardError
        nil
      end
      begin
        code, d = Http.get_json('https://bank.gov.ua/depo_securities?json')
        if code == 200 && d.is_a?(Array)
          { 'ovdp_uah' => 'UAH', 'ovdp_usd' => 'USD' }.each do |key, cur|
            b = d.select { |x| x['val_code'] == cur && x['auk_proc'].to_f > 0 && x['razm_date'].to_s >= (Date.today - 365).to_s }.max_by { |x| x['razm_date'].to_s }
            found[key] = { 'value' => b['auk_proc'].to_f, 'date' => b['razm_date'], 'source' => "NBU (#{b['cpcode']}, до #{b['pgs_date']})" } if b
          end
        end
      rescue StandardError
        nil
      end
      @store.with do |s|
        lab = (s['strategies'] ||= { 'items' => {} })
        lab['rates'] = (lab['rates'] || {}).merge(found)
        lab['rates_at'] = Lab.iso unless found.empty?
      end
    end

    # ---------------------------------------------------------------- metrics
    def drawdown(hist)
      peak = nil
      worst = 0.0
      hist.each do |_, v|
        peak = [peak || v, v].max
        worst = [worst, (peak - v) / peak * 100].max
      end
      hist.empty? ? nil : worst.round(2)
    end

    # annualised volatility from daily closing values
    def volatility(hist)
      daily = hist.group_by { |t, _| t[0, 10] }.values.map { |pts| pts.last[1] }
      return nil if daily.size < 5
      rets = daily.each_cons(2).map { |a, b| b / a - 1 }
      m = rets.sum / rets.size
      sd = Math.sqrt(rets.sum { |r| (r - m)**2 } / (rets.size - 1))
      (sd * Math.sqrt(252) * 100).round(2)
    end

    def downsample(arr, n)
      return arr if arr.size <= n
      step = arr.size.to_f / n
      (0...n).map { |i| arr[(i * step).floor] } + [arr.last]
    end
  end

  # The user's own investments outside the stock market: P2P lending, deposits, bonds, anything with a rate.
  # Values are ESTIMATES from the entered annual rate (monthly compounding) - not a guarantee: P2P loans can
  # default and platforms can fail. Only what the user typed is used; nothing is fetched or invented.
  class ManualAssets
    TYPES = { 'p2p' => 'P2P-кредитование', 'deposit' => 'Депозит', 'bond' => 'ОВДП / облигации', 'other' => 'Другое' }.freeze

    def initialize(store, rates)
      @store = store
      @rates = rates
    end

    def add(b)
      type = TYPES.key?(b['type']) ? b['type'] : 'other'
      amount = b['amount'].to_s.tr(',', '.').to_f
      rate = b['rate_pct'].to_s.tr(',', '.').to_f
      cur = %w[EUR USD UAH].include?(b['currency']) ? b['currency'] : 'EUR'
      start = (Date.parse(b['start_date'].to_s) rescue Date.today)
      raise Lab.t('Укажите сумму больше 0') unless amount.positive?
      raise Lab.t('Ставка должна быть от 0 до 100% годовых') unless rate >= 0 && rate <= 100
      raise Lab.t('Укажите название (платформа, банк)') if b['name'].to_s.strip.empty?
      a = { 'id' => Lab.id_for("#{b.inspect}#{Time.now.to_f}"), 'type' => type, 'name' => b['name'].to_s.strip[0, 60],
            'currency' => cur, 'amount' => amount.round(2), 'rate_pct' => rate.round(3), 'start_date' => start.to_s,
            'end_date' => (Date.parse(b['end_date'].to_s).to_s rescue nil), 'note' => b['note'].to_s[0, 160] }
      @store.with { |s| (s['manual_assets'] ||= []) << a }
      a
    end

    def delete(id)
      @store.with { |s| (s['manual_assets'] ||= []).reject! { |a| a['id'] == id } }
    end

    def list
      r = @rates.get
      eur = ->(v, cur) { cur == 'EUR' ? v : (r['EUR'].to_f.positive? ? v * (cur == 'UAH' ? 1.0 : r[cur].to_f) / r['EUR'] : nil) }
      items = @store.read { |s| (s['manual_assets'] || []).map(&:dup) }.map do |a|
        start = Date.parse(a['start_date'])
        stop = a['end_date'] && Date.parse(a['end_date']) < Date.today ? Date.parse(a['end_date']) : Date.today
        months = [(stop - start).to_f / 30.4375, 0].max
        value = a['amount'] * (1 + a['rate_pct'] / 1200.0)**months
        a.merge('type_name' => TYPES[a['type']], 'value' => value.round(2), 'earned' => (value - a['amount']).round(2),
                'monthly_income' => (a['amount'] * a['rate_pct'] / 1200.0).round(2),
                'value_eur' => eur.call(value, a['currency'])&.round(2), 'matured' => a['end_date'] && Date.parse(a['end_date']) < Date.today)
      end
      { 'items' => items, 'total_eur' => items.sum { |x| x['value_eur'].to_f }.round(2),
        'monthly_income_eur' => items.reject { |x| x['matured'] }.sum { |x| eur.call(x['monthly_income'], x['currency']).to_f }.round(2),
        'types' => TYPES }
    end
  end
end
