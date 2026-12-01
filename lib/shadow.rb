# Shadow tests and experiments: EVERY news signal is checked against real prices, without money and risk.
#
# For each signal of each story (traded or not) the app notes the price when the story appeared, follows
# the price every 3 minutes for an hour, and records the result at 5, 15, 30 and 60 minutes in the signal's
# direction minus trading costs. It also notes the conditions: verified or single source, news age, time of
# day, weekday, market mood, signal confidence, number of newsrooms.
#
# Experiments then answer "what actually works" on the app's own data:
#   - 48 exit strategies (hold 5/15/30/60 min x take profit none/0.5/1/1.5 % x stop loss none/0.5/1 %)
#   - results sliced by every condition above
# Each result has a 95 % confidence interval; only a strategy whose whole interval is above zero counts as
# proven. The trader uses proven strategies per event type and switches off rules that lose in shadow tests.
module Lab
  class Shadow
    HORIZONS = [5, 15, 30, 60].freeze
    PATH_STEP_MIN = 3        # follow the price every 3 minutes
    MAX_AGE_MIN = 360        # stories older than this are not tested
    ENTRY_WINDOW_MIN = 5     # entry price must be taken within this time, otherwise the sample is dropped
    MIN_SAMPLES = 12         # below this a result is "too early to say"
    PROVEN_SAMPLES = 30      # a strategy needs this many samples before the trader may use it
    KEEP_SAMPLES = 3000
    HOLDS = [5, 15, 30, 60].freeze
    TPS = [nil, 0.5, 1.0, 1.5].freeze
    SLS = [nil, 0.5, 1.0].freeze

    attr_writer :terminal # market mood at the moment of the news (optional)

    def initialize(store, market)
      @store = store
      @market = market
    end

    def run_once
      scan
      fill
    end

    def scan
      cfg = @store.config
      fresh = @store.read do |s|
        s['stories'].values.select do |st|
          !st['shadowed'] && Array(st['signals']).any? && st['status'] != 'rejected' &&
            Lab.minutes_since(st['first_seen']) <= MAX_AGE_MIN
        end.map(&:dup)
      end
      return if fresh.empty?
      regime = (@terminal.regime rescue nil) || 'unknown'
      now = Time.now
      @store.with do |s|
        sh = state(s)
        fresh.each do |st|
          live = s['stories'][st['key']]
          next unless live
          live['shadowed'] = true
          age = Lab.minutes_since(st['first_seen'])
          variant = if age > cfg['max_signal_age_min'] then 'late'
                    elsif %w[verified_official corroborated].include?(st['status']) then 'verified'
                    else 'single'
                    end
          st['signals'].each do |sg|
            sh['pending'] << { 'id' => Lab.id_for("#{st['key']}#{sg['ticker']}#{sg['direction']}"), 'story' => st['key'],
                               'headline' => st['headline'].to_s[0, 140], 'event' => st['event_type'] || 'other',
                               'ticker' => sg['ticker'], 'dir' => sg['direction'], 'variant' => variant,
                               'age_min' => age.round, 'hour' => now.hour, 'wday' => now.wday, 'regime' => regime,
                               'confidence' => sg['confidence'].to_f.round(2), 'sources_n' => Array(st['sources']).size,
                               'at' => Lab.iso, 'entry' => nil, 'out' => {}, 'path' => [] }
          end
        end
        sh['pending'].uniq! { |x| x['id'] }
      end
    end

    def fill
      cfg = @store.config
      pending = @store.read { |s| state(s)['pending'].map(&:dup) }
      pending.each do |x|
        x['path'] ||= [] # tests started before price paths were recorded
        cost = 2 * Lab.cost_pct(x['ticker'], cfg) # same costs as a real trade in this instrument
        mins = Lab.minutes_since(x['at'])
        if x['entry'].nil?
          if mins > ENTRY_WINDOW_MIN
            drop(x)
            next
          end
          q = quote(x['ticker'])
          update(x['id']) { |r| r['entry'] = q['price'] } if q
          next
        end
        due = HORIZONS.reject { |h| x['out'].key?(h.to_s) }.select { |h| mins >= h }
        path_due = mins <= HORIZONS.max + 2 && (x['path'].empty? || mins - x['path'].last[0] >= PATH_STEP_MIN)
        next if due.empty? && !path_due
        q = quote(x['ticker'])
        if q.nil?
          finish(x) if mins > HORIZONS.max + 30 # market closed before the end: keep what we have
          next
        end
        gross = ((q['price'] / x['entry'] - 1) * 100 * (x['dir'] == 'long' ? 1 : -1)).round(3)
        point = [mins.round(1), gross]
        update(x['id']) do |r|
          (r['path'] ||= []) << point if path_due
          due.each { |h| r['out'][h.to_s] = (gross - cost).round(3) }
        end
        x['path'] << point if path_due
        due.each { |h| x['out'][h.to_s] = (gross - cost).round(3) }
        finish(x) if x['out'].size == HORIZONS.size
      end
    end

    # ---------------------------------------------------------------- results used by the trader
    def rule_result(rule, horizon = 15)
      @store.read do |s|
        st = (state(s)['stats'][rule] || {})
        agg(%w[verified single].map { |v| st.dig(v, horizon.to_s) }.compact)
      end
    end

    def best_hold(event)
      @store.read do |s|
        by_h = HORIZONS.map do |h|
          rows = state(s)['stats'].select { |k, _| k.start_with?("#{event}|") }.values
                                  .flat_map { |v| %w[verified single].map { |var| v.dig(var, h.to_s) } }.compact
          [h, agg(rows)]
        end
        best = by_h.select { |_, a| a['n'] >= MIN_SAMPLES * 2 }.max_by { |_, a| a['avg'] }
        best && best[1]['avg'] > 0 ? best[0] : nil
      end
    end

    # Single-source news earns more than its costs in shadow tests (15 min, at least PROVEN_SAMPLES tests)
    def single_source_ok?
      s = evidence['by_variant']['single']['15']
      s['n'] >= PROVEN_SAMPLES && s['avg'] > 0
    end

    # Proven exit strategy for an event type: enough samples and the whole 95 % interval above zero.
    # => { 'hold' =>, 'tp' =>, 'sl' =>, 'mean' =>, 'n' =>, 'lo' => } or nil
    def best_strategy(event)
      s = strategies('event' => event).find { |x| x['n'] >= PROVEN_SAMPLES && x['lo'] > 0 }
      s && s.slice('hold', 'tp', 'sl', 'mean', 'n', 'lo', 'hi')
    end

    # ---------------------------------------------------------------- experiments
    # All 48 exit strategies on finished samples (verified + single source unless a variant is given)
    def strategies(f = {})
      cfg = @store.config
      rows = samples(f).select { |x| x['path'].to_a.any? && x['out'].size == HORIZONS.size }
      HOLDS.product(TPS, SLS).map do |hold, tp, sl|
        rets = rows.map { |x| simulate(x, hold, tp, sl, 2 * Lab.cost_pct(x['ticker'], cfg)) }
        stats(rets).merge('hold' => hold, 'tp' => tp, 'sl' => sl)
      end.sort_by { |x| [-(x['n'] >= MIN_SAMPLES ? 1 : 0), -x['mean']] }
    end

    # Results sliced by one condition (at the given horizon)
    SLICES = {
      'variant' => ->(x) { x['variant'] },
      'event' => ->(x) { x['event'] },
      'regime' => ->(x) { x['regime'] || 'unknown' },
      'hour' => ->(x) { h = x['hour'].to_i; h < 9 ? '00–09' : h < 15 ? '09–15' : h < 22 ? '15–22' : '22–24' },
      'wday' => ->(x) { x['wday'].to_i },
      'confidence' => ->(x) { c = x['confidence'].to_f; c >= 0.8 ? '0.8+' : c >= 0.6 ? '0.6–0.8' : '<0.6' },
      'sources' => ->(x) { n = x['sources_n'].to_i; n >= 3 ? '3+' : n.to_s },
      'direction' => ->(x) { x['dir'] },
      'asset' => ->(x) { x['ticker'].to_s.start_with?('BINANCE:') ? 'crypto' : 'stocks' }
    }.freeze

    def slices(horizon = 15, f = {})
      rows = samples(f.merge('all_variants' => true)).select { |x| x['out'][horizon.to_s] }
      SLICES.map do |dim, key|
        groups = rows.group_by(&key).map { |k, xs| stats(xs.map { |x| x['out'][horizon.to_s] }).merge('name' => k.to_s) }
        [dim, groups.sort_by { |g| -g['n'] }]
      end.to_h
    end

    def evidence
      @store.read do |s|
        st = state(s)['stats'].values
        pick = ->(variants, h) { agg(st.flat_map { |v| variants.map { |var| v.dig(var, h.to_s) } }.compact) }
        {
          'by_variant' => %w[verified single late].map { |v| [v, HORIZONS.map { |h| [h.to_s, pick.call([v], h)] }.to_h] }.to_h,
          'by_horizon' => HORIZONS.map { |h| [h.to_s, pick.call(%w[verified single], h)] }.to_h,
          'samples' => state(s)['done'].to_i, 'pending' => state(s)['pending'].size, 'dropped' => state(s)['dropped'].to_i
        }
      end
    end

    def table
      @store.read do |s|
        state(s)['stats'].map do |rule, v|
          ev, t, d = rule.split('|')
          r = { 'rule' => rule, 'event_type' => ev, 'ticker' => t, 'direction' => d }
          HORIZONS.each { |h| r["h#{h}"] = agg(%w[verified single late].map { |var| v.dig(var, h.to_s) }.compact) }
          r
        end.sort_by { |r| -r['h15']['n'] }
      end
    end

    def recent(n = 60)
      @store.read { |s| state(s)['samples'].last(n).reverse.map { |x| x.reject { |k, _| k == 'path' } } }
    end

    def samples(f = {})
      @store.read do |s|
        list = state(s)['samples']
        list = list.select { |x| %w[verified single].include?(x['variant']) } unless f['all_variants'] || f['variant']
        list = list.select { |x| x['variant'] == f['variant'] } if f['variant']
        list = list.select { |x| x['event'] == f['event'] } if f['event'].to_s != ''
        list.map(&:dup)
      end
    end

    # Exit by take profit / stop loss along the sampled path, else at the holding time. (3-minute path:
    # a level touched between two samples is caught at the next sample, slightly later than in reality.)
    def simulate(x, hold, tp, sl, cost)
      x['path'].each do |m, g|
        break if m > hold + 0.5
        return tp - cost if tp && g >= tp
        return -sl - cost if sl && g <= -sl
      end
      x['out'][hold.to_s] || (x['path'].select { |m, _| m <= hold + 0.5 }.last || [0, 0])[1] - cost
    end

    def stats(rets)
      n = rets.size
      return { 'n' => 0, 'mean' => 0.0, 'lo' => 0.0, 'hi' => 0.0, 'win_rate' => nil, 'significant' => false } if n.zero?
      mean = rets.sum / n
      sd = n > 1 ? Math.sqrt(rets.sum { |r| (r - mean)**2 } / (n - 1)) : 0.0
      half = n > 1 ? 1.96 * sd / Math.sqrt(n) : Float::INFINITY
      lo = mean - half
      hi = mean + half
      { 'n' => n, 'mean' => mean.round(3), 'lo' => lo.finite? ? lo.round(3) : -99.0, 'hi' => hi.finite? ? hi.round(3) : 99.0,
        'win_rate' => (rets.count(&:positive?) * 100.0 / n).round(1), 'significant' => n >= MIN_SAMPLES && (lo > 0 || hi < 0) }
    end

    private

    def quote(ticker)
      q = @market.quote(ticker)
      q && q['fresh'] && q['price'].to_f > 0 && !@market.demo? ? q : nil
    end

    def state(s)
      sh = (s['shadow'] ||= {})
      sh['pending'] ||= []
      sh['stats'] ||= {}
      sh['samples'] ||= (sh.delete('recent') || [])
      sh['done'] ||= 0
      sh['dropped'] ||= 0
      sh
    end

    def update(id)
      @store.with do |s|
        r = state(s)['pending'].find { |x| x['id'] == id }
        yield r if r
      end
    end

    def drop(x)
      @store.with do |s|
        sh = state(s)
        sh['pending'].reject! { |r| r['id'] == x['id'] }
        sh['dropped'] += 1
      end
    end

    def finish(x)
      return drop(x) if x['out'].empty?
      @store.with do |s|
        sh = state(s)
        sh['pending'].reject! { |r| r['id'] == x['id'] }
        rule = Learner.key(x['event'], x['ticker'], x['dir'])
        x['out'].each do |h, ret|
          c = (((sh['stats'][rule] ||= {})[x['variant']] ||= {})[h] ||= { 'n' => 0, 'sum' => 0.0, 'wins' => 0 })
          c['n'] += 1
          c['sum'] += ret
          c['wins'] += 1 if ret > 0
        end
        sh['done'] += 1
        sh['samples'] << x.merge('closed_at' => Lab.iso)
        sh['samples'].shift(sh['samples'].size - KEEP_SAMPLES) if sh['samples'].size > KEEP_SAMPLES
      end
    end

    def agg(rows)
      n = rows.sum { |r| r['n'] }
      sum = rows.sum { |r| r['sum'] }
      wins = rows.sum { |r| r['wins'] }
      { 'n' => n, 'avg' => n.zero? ? 0.0 : (sum / n).round(3), 'win_rate' => n.zero? ? nil : (wins * 100.0 / n).round(1) }
    end
  end
end
