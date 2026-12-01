# Virtual trading on verified stories + learning from results. No real orders are ever placed.
require_relative 'shadow'
module Lab
  # Trading cost per side (broker fee + half the bid/ask spread), by how liquid the instrument is.
  # Estimates for a low-cost broker: the biggest ETFs trade at ~0.01-0.02 % spread, large stocks a little more,
  # small funds and mid-size stocks more; crypto pays the exchange fee. Anything not listed uses Settings (0.10 %).
  LIQUID_ETFS = %w[SPY QQQ IWM DIA TLT IEF SHY GLD SLV XLE XLF XLK XLV XLU XLP XLY XLB XLI XLC XLRE EEM FXI EWG EWJ].freeze
  LARGE_STOCKS = %w[AAPL MSFT NVDA AMZN GOOGL META TSLA AMD INTC JPM GS XOM CVX PFE LLY WMT BA TSM LMT RTX NOC GD CAT].freeze

  def self.cost_pct(ticker, cfg)
    t = ticker.to_s
    return 0.03 if LIQUID_ETFS.include?(t)
    return 0.05 if LARGE_STOCKS.include?(t)
    return 0.10 if t.start_with?('BINANCE:')
    cfg['fee_pct_per_side'].to_f
  end

  # Tracks results per rule (event type + instrument + direction) and turns them into position weights.
  class Learner
    MIN_TRADES = 5       # below this a rule is still "exploring" at normal size
    DISABLE_AFTER = 15   # a rule losing on average after this many trades is switched off
    EXPLORE_P = 0.1      # disabled rules still get a small test trade 10% of the time

    attr_writer :shadow # shadow tests (lib/shadow.rb): many more samples than real trades

    def initialize(store)
      @store = store
    end

    def self.key(event, ticker, dir)
      "#{event}|#{ticker}|#{dir}"
    end

    def record(trade)
      @store.with do |s|
        r = (s['rules'][trade['rule']] ||= { 'n' => 0, 'wins' => 0, 'sum_ret' => 0.0, 'sum_pnl' => 0.0 })
        r['n'] += 1
        r['wins'] += 1 if trade['net_return_pct'] > 0
        r['sum_ret'] += trade['net_return_pct']
        r['sum_pnl'] += trade['pnl_eur']
        r['last_at'] = trade['closed_at']
      end
    end

    # => [weight, label]
    def weight(rule)
      r = @store.read { |s| s['rules'][rule] }
      return shadow_weight(rule) if r.nil? || r['n'] < MIN_TRADES
      avg = r['sum_ret'] / r['n']
      win = r['wins'].to_f / r['n']
      if avg < 0 && r['n'] >= DISABLE_AFTER
        rand < EXPLORE_P ? [0.25, 'отключено, пробная сделка'] : [0.0, 'отключено: убыточно']
      elsif avg < 0
        [0.5, 'на испытании: пока в минусе']
      elsif win > 0.5
        [[1.0 + avg, 2.0].min, 'работает — размер увеличен']
      else
        [1.0, 'нейтрально']
      end
    end

    # Status without the random test trade (for the learning journal)
    def status(rule)
      r = @store.read { |s| s['rules'][rule] }
      r.nil? || r['n'] < MIN_TRADES ? shadow_weight(rule, explore: false)[1] : weight_for_stats(r)[1]
    end

    def table
      @store.read do |s|
        s['rules'].map do |k, r|
          ev, t, d = k.split('|')
          w, label = r['n'] < MIN_TRADES ? [1.0, 'новое правило — проверяем'] : weight_for_stats(r)
          { 'rule' => k, 'event_type' => ev, 'ticker' => t, 'direction' => d, 'trades' => r['n'],
            'win_rate' => (r['wins'].to_f / r['n'] * 100).round(1), 'avg_return_pct' => (r['sum_ret'] / r['n']).round(3),
            'pnl_eur' => r['sum_pnl'].round(2), 'weight' => w.round(2), 'status' => label }
        end.sort_by { |x| -x['trades'] }
      end
    end

    def summary_for_prompt
      rows = table.first(40)
      return '(no trades yet)' if rows.empty?
      rows.map do |r|
        "#{r['rule']}: #{r['trades']} trades, #{r['win_rate']}% wins, avg net #{r['avg_return_pct']}%"
      end.join("\n")
    end

    private

    # Few real trades yet: decide by the shadow tests of this rule (15-minute result after costs).
    # Real (virtual-money) trades follow the evidence; learning itself never stops (shadow tests run on every signal):
    #   no data yet -> small test size; loses after costs -> off (rare test trade); covers costs -> normal; clearly wins -> bigger
    def shadow_weight(rule, explore: true)
      sh = @shadow&.rule_result(rule, 15)
      return [0.25, 'мало данных — пробная сделка малым размером'] unless sh && sh['n'] >= Shadow::MIN_SAMPLES
      if sh['avg'] < 0
        explore && rand < EXPLORE_P ? [0.25, 'отключено, пробная сделка'] : [0.0, 'отключено: теневые тесты убыточны']
      elsif sh['avg'] > 0.05
        [1.25, 'теневые тесты в плюсе — размер увеличен']
      else
        [1.0, 'нейтрально']
      end
    end

    def weight_for_stats(r)
      avg = r['sum_ret'] / r['n']
      win = r['wins'].to_f / r['n']
      if avg < 0 && r['n'] >= DISABLE_AFTER then [0.0, 'отключено: убыточно']
      elsif avg < 0 then [0.5, 'на испытании: пока в минусе']
      elsif win > 0.5 then [[1.0 + avg, 2.0].min, 'работает — размер увеличен']
      else [1.0, 'нейтрально']
      end
    end
  end

  class Trader
    # economic/earnings calendars and market mood (optional); the shadow tests note the mood too
    def terminal=(t)
      @terminal = t
      @shadow.terminal = t
    end

    attr_reader :shadow

    def initialize(store, market, learner)
      @store = store
      @market = market
      @learner = learner
      @shadow = Shadow.new(store, market)
      learner.shadow = @shadow
    end

    def run_once
      return unless @market.available?
      @shadow.run_once
      set_benchmark
      open_new_positions
      manage_positions
      snapshot_equity
    end

    def equity
      cfg = @store.config
      @store.read do |s|
        realized = s['trades'].sum { |t| t['pnl_eur'] }
        unrealized = s['positions'].sum { |p| p['unrealized_eur'].to_f }
        cfg['start_capital_eur'] + realized + unrealized
      end
    end

    private

    # Learning mode collects data faster: more (smaller) trades a day and more positions at once.
    HARD_STOP_PCT = 3.0 # when the proven strategy has no stop loss, a 3 % emergency stop still applies

    def max_trades(cfg)
      cfg['learning_mode'] ? [cfg['max_trades_per_day'], 40].max : cfg['max_trades_per_day']
    end

    def max_open(cfg)
      cfg['learning_mode'] ? [cfg['max_open_positions'], 15].max : cfg['max_open_positions']
    end

    def set_benchmark
      return if @store.read { |s| s['benchmark'] }
      q = @market.quote('SPY')
      return unless q && q['fresh']
      @store.with { |s| s['benchmark'] = { 'ticker' => 'SPY', 'price' => q['price'], 'at' => Lab.iso } }
    end

    def open_new_positions
      cfg = @store.config
      stories = @store.read do |s|
        # Single-source news is always shadow-tested; it is traded (half size) only in learning mode AND once
        # the shadow tests show single-source signals earn more than their costs. Until then: tests only.
        single_ok = cfg['learning_mode'] && @shadow.single_source_ok?
        s['stories'].values.select do |st|
          !st['traded'] && (st['verified_at'] || (single_ok && st['status'] == 'single_source' && Array(st['signals']).any?))
        end.map(&:dup)
      end
      stories.each do |st|
        decisions = []
        age = Lab.minutes_since(st['first_seen'])
        if age > cfg['max_signal_age_min']
          decisions << Lab.t('Пропущено: новости {n} мин — рынок уже учёл', n: age.round)
        elsif Array(st['signals']).empty?
          decisions << Lab.t('Нет торгового сигнала (событие не влияет на рынок)')
        else
          st['signals'].sort_by { |sg| -sg['confidence'] }.each do |sg|
            decisions << try_open(st, sg, cfg)
          end
        end
        @store.with do |s|
          live = s['stories'][st['key']]
          next unless live
          live['traded'] = true
          live['decisions'] = decisions
        end
      end
    end

    def try_open(st, sg, cfg)
      t = sg['ticker']
      label = "#{t} #{Lab.t(sg['direction'] == 'long' ? 'рост' : 'падение')}"
      return Lab.t('{l}: уверенность {c}% ниже порога', l: label, c: (sg['confidence'] * 100).round) if sg['confidence'] < cfg['min_confidence']
      open = @store.read { |s| s['positions'].map { |p| p['ticker'] } }
      return Lab.t('{l}: уже есть открытая позиция', l: label) if open.include?(t)
      return Lab.t('{l}: достигнут лимит открытых позиций', l: label) if open.size >= max_open(cfg)
      # Risk limits for the day (research: ~97% of persistent day traders lose money - losses must stay small)
      today = today_trades
      day_pnl = today.sum { |x| x['pnl_eur'].to_f }
      if day_pnl <= -cfg['daily_loss_limit_eur'].abs
        return Lab.t('{l}: дневной лимит убытка {lim} € достигнут — до завтра без новых сделок', l: label, lim: cfg['daily_loss_limit_eur'])
      end
      return Lab.t('{l}: достигнут лимит {n} сделок в день', l: label, n: max_trades(cfg)) if today.size >= max_trades(cfg)
      rule = Learner.key(st['event_type'], t, sg['direction'])
      w, wlabel = @learner.weight(rule)
      return Lab.t('{l}: правило отключено обучением ({w})', l: label, w: Lab.t(wlabel)) if w <= 0
      q = @market.quote(t)
      return Lab.t('{l}: нет цены', l: label) unless q
      return Lab.t('{l}: биржа закрыта', l: label) unless q['fresh']
      # Research: prices absorb news within minutes. If the price has already moved a lot in our
      # direction today, the news is most likely priced in - entering now means buying the top.
      if q['prev_close'].to_f > 0
        moved = (q['price'] / q['prev_close'] - 1) * 100 * (sg['direction'] == 'long' ? 1 : -1)
        if moved > cfg['max_premove_pct']
          return Lab.t('{l}: цена уже сдвинулась на {m}% — новость, скорее всего, уже учтена', l: label, m: moved.round(1))
        end
      end

      if @terminal
        # Big scheduled releases (Fed, CPI, jobs...) make prices jump randomly for a few minutes
        macro = %w[central_bank inflation_jobs_data].include?(st['event_type'])
        if !macro && (ev = @terminal.big_event_near(cfg['event_pause_min']))
          return Lab.t('{l}: пауза — скоро важная публикация «{e}» ({c})', l: label, e: ev['title'], c: ev['country'])
        end
        # Earnings day: the stock moves on the report, not on other news
        if @terminal.earnings_today?(t) && st['event_type'] != 'company_earnings'
          return Lab.t('{l}: сегодня отчёт компании — по другим новостям не торгуем', l: label)
        end
      end
      regime = @terminal ? @terminal.regime : 'unknown'
      single = st['status'] == 'single_source'
      size = (cfg['position_size_eur'] * w * (regime == 'stress' ? 0.5 : 1) * (single ? 0.5 : 1)).round(2) # panic / one source: half size
      # Exit plan: a strategy PROVEN in experiments for this event type, else the best holding time, else Settings.
      strat = @shadow.best_strategy(st['event_type'])
      hold = strat ? strat['hold'] : (@shadow.best_hold(st['event_type']) || cfg['hold_minutes'])
      tp_pct = strat ? (strat['tp'] || 100.0) : cfg['take_profit_pct']
      sl_pct = strat ? (strat['sl'] || HARD_STOP_PCT) : cfg['stop_loss_pct'] # never without a stop
      free = equity - @store.read { |s| s['positions'].sum { |p| p['size_eur'] } }
      size = [size, free].min
      return Lab.t('{l}: нет свободного капитала', l: label) if size < 50

      dir = sg['direction'] == 'long' ? 1 : -1
      pos = {
        'id' => Lab.id_for("#{t}#{Time.now.to_f}"), 'ticker' => t, 'direction' => sg['direction'],
        'entry_price' => q['price'], 'last_price' => q['price'], 'opened_at' => Lab.iso, 'size_eur' => size,
        'take_profit' => (q['price'] * (1 + dir * tp_pct / 100.0)).round(4),
        'stop_loss' => (q['price'] * (1 - dir * sl_pct / 100.0)).round(4),
        'strategy' => strat ? strat.slice('hold', 'tp', 'sl') : nil,
        'exit_due' => Lab.iso(Lab.now + hold * 60), 'hold_minutes' => hold, 'unrealized_eur' => 0.0,
        'story' => st['key'], 'headline' => st['headline'], 'event_type' => st['event_type'],
        'verification' => single ? 'Один источник (учебный режим)' : st['status_ru'], 'sources' => st['sources'], 'confidence' => sg['confidence'],
        'reason' => sg['reason_ru'], 'rule' => rule, 'weight' => w, 'weight_label' => wlabel, 'regime' => regime,
        'demo' => @market.demo?, 'fee_pct' => Lab.cost_pct(t, cfg)
      }
      @store.with { |s| s['positions'] << pos }
      Log.info(Lab.t('ОТКРЫТО {t} {dir} {size}€ @ {price} — {h}', t: t, dir: sg['direction'], size: size, price: q['price'], h: st['headline'].to_s[0, 70]))
      Lab.t('{l}: ОТКРЫТА позиция {size}€ (вес {w}, {wl})', l: label, size: size.round, w: w.round(2), wl: Lab.t(wlabel))
    end

    def manage_positions
      cfg = @store.config
      positions = @store.read { |s| s['positions'].map(&:dup) }
      positions.each do |p|
        q = @market.quote(p['ticker'])
        next unless q
        dir = p['direction'] == 'long' ? 1 : -1
        gross = (q['price'] / p['entry_price'] - 1) * dir * 100
        net_now = gross - 2 * (p['fee_pct'] || cfg['fee_pct_per_side'])
        reason = if dir * (q['price'] - p['take_profit']) >= 0 then 'тейк-профит'
                 elsif dir * (q['price'] - p['stop_loss']) <= 0 then 'стоп-лосс'
                 elsif Lab.now >= Lab.parse_time(p['exit_due']) then 'время вышло'
                 end
        if reason
          close(p, q['price'], gross, net_now, reason)
        else
          @store.with do |s|
            live = s['positions'].find { |x| x['id'] == p['id'] }
            next unless live
            live['last_price'] = q['price']
            live['unrealized_eur'] = (p['size_eur'] * net_now / 100).round(2)
            live['unrealized_pct'] = net_now.round(3)
          end
        end
      end
    end

    def close(p, price, gross, net, reason)
      trade = p.merge(
        'exit_price' => price, 'closed_at' => Lab.iso, 'exit_reason' => reason,
        'gross_return_pct' => gross.round(3), 'net_return_pct' => net.round(3),
        'pnl_eur' => (p['size_eur'] * net / 100).round(2),
        'minutes_held' => Lab.minutes_since(p['opened_at']).round(1)
      )
      trade.delete('unrealized_eur')
      trade.delete('unrealized_pct')
      @store.with do |s|
        s['positions'].reject! { |x| x['id'] == p['id'] }
        s['trades'] << trade
      end
      @learner.record(trade)
      Log.info(Lab.t('ЗАКРЫТО {t} {reason}: {pnl}€ ({pct}%)', t: p['ticker'], reason: Lab.t(reason), pnl: format('%+.2f', trade['pnl_eur']), pct: format('%+.2f', net)))
    end

    def snapshot_equity
      last = @store.read { |s| s['equity_log'].last }
      return if last && Lab.minutes_since(last['at']) < 5
      eq = equity.round(2)
      bench = benchmark_equity
      @store.with do |s|
        s['equity_log'] << { 'at' => Lab.iso, 'equity' => eq, 'benchmark' => bench }
        s['equity_log'].shift while s['equity_log'].size > 5000
      end
    end

    # Trades closed today (local time) plus the ones still open count towards the daily limits.
    def today_trades
      start = Time.now.to_date.to_time
      @store.read do |s|
        s['trades'].select { |x| (t = Lab.parse_time(x['closed_at'])) && t >= start } +
          s['positions'].map { |p| p.merge('pnl_eur' => p['unrealized_eur'].to_f) }
      end
    end

    public

    def benchmark_equity
      b = @store.read { |s| s['benchmark'] }
      return nil unless b
      q = @market.quote('SPY')
      return nil unless q
      (@store.config['start_capital_eur'] * q['price'] / b['price']).round(2)
    end
  end
end
