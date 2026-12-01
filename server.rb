#!/usr/bin/env ruby
# W1ssLock — personal news-driven paper-trading research tool.
# Virtual money only: this program never places real orders.
#
# Start:  ruby server.rb      then open http://localhost:4600
require 'webrick'
require_relative 'lib/util'
require_relative 'lib/store'
require_relative 'lib/news'
require_relative 'lib/analyzer'
require_relative 'lib/verifier'
require_relative 'lib/market'
require_relative 'lib/trader'
require_relative 'lib/llm'
require_relative 'lib/finance'
require_relative 'lib/monobank'
require_relative 'lib/importer'
require_relative 'lib/fin_assistant'
require_relative 'lib/notifier'
require_relative 'lib/reader'
require_relative 'lib/translator'
require_relative 'lib/terminal'
require_relative 'lib/feed'
require_relative 'lib/broker'
require_relative 'lib/auth'
require_relative 'lib/research'
require_relative 'lib/ledger'
require_relative 'lib/learnlog'
require_relative 'lib/strategies'
require_relative 'lib/tls'
require 'webrick/https'
require 'csv'

module Lab
  PORT = (ENV['PORT'] || 4600).to_i
  LAN_PORT = (ENV['LAN_PORT'] || 4601).to_i # HTTPS for the phone on the home network (only when switched on)

  class App
    attr_reader :store, :feed, :broker, :auth, :ledger, :learnlog, :research, :strategies, :manual

    def initialize
      @store = Store.new
      @market = Market.new(@store)
      @learner = Learner.new(@store)
      @news = NewsCollector.new(@store)
      @analyzer = Analyzer.new(@store, @learner)
      @verifier = Verifier.new(@store)
      @trader = Trader.new(@store, @market, @learner)
      @rates = Rates.new
      @mono = Monobank.new(@store)
      @fin_ai = FinanceAssistant.new(@store, @rates)
      @imports = {} # parsed statement files waiting for column mapping
      @notifier = Notifier.new(@store, @trader)
      @reader = Reader.new(@store)
      @translator = Translator.new(@store)
      @terminal = Terminal.new(@store, @market)
      @trader.terminal = @terminal
      @notifier.market = @market
      @notifier.terminal = @terminal
      @feed = Feed.new(@store, @market)
      @broker = Broker.new(@store, @feed) # manual DEMO account for /trade (virtual money only)
      @auth = Auth.new(@store) # login for devices on the home network
      @research = Research.new(@store) # free trading research, summarised by the local AI when it is idle
      @ledger = Ledger.new(@store)     # accounting for both virtual accounts
      @learnlog = LearnLog.new(@store, @learner, @trader.shadow, @research) # what was learned and changed, with dates
      @strategies = Strategies.new(@store, @market, @rates, @trader) # index, 60/40, gold, cash, bonds, OVDP, crypto - virtual
      @manual = ManualAssets.new(@store, @rates) # the user's own P2P, deposits, bonds (estimates from their own entries)
      @wake = Queue.new
    end

    # ------------------------------------------------------------ background loop
    def start_worker
      start_ai_worker
      start_translator
      start_mt_worker
      Thread.new do
        last_news = Time.at(0)
        loop do
          begin
            if Time.now - last_news > 180
              @news.run_once
              last_news = Time.now
            end
            @analyzer.quick_pass # every new item gets an instant first analysis
            @verifier.run_once
            @trader.run_once
            @learnlog.review
            @strategies.tick
            @mono.tick
            @notifier.tick
            @store.save_if_dirty
          rescue StandardError => e
            Log.info(Lab.t('Ошибка цикла: {e}', e: "#{e.class}: #{e.message} #{e.backtrace&.first}"))
          end
          begin
            Timeout.timeout(20) { @wake.pop }
            last_news = Time.at(0)
          rescue Timeout::Error
            nil
          end
        end
      end
    end

    # AI work (news analysis, sorting transactions) can take a minute with a local model,
    # so it runs in its own thread and never delays watching open positions.
    # Headlines are translated by Apple's translator (via Shortcuts) in their own thread: fast, no AI.
    # Demo terminal: SL/TP, pending orders and margin every 2 s; stock price samples (for stock candles) every minute
    def start_mt_worker
      Thread.new do
        last_sample = Time.at(0)
        loop do
          begin
            @broker.tick
            if Time.now - last_sample >= 60
              last_sample = Time.now
              @feed.sample_stocks
            end
          rescue StandardError => e
            Log.info(Lab.t('Ошибка цикла: {e}', e: "#{e.class}: #{e.message}"))
          end
          sleep 2
        end
      end
    end

    def mt_symbols
      Feed::INSTRUMENTS.map { |sym, sp| sp.reject { |k, _| k == 'id' }.merge('symbol' => sym) }
    end

    def mt_quotes(syms, focus)
      list = syms.to_s.split(',').map(&:strip).reject(&:empty?)
      list = Feed::INSTRUMENTS.keys if list.empty?
      @feed.quotes(list, focus: focus.to_s.split(',') + @broker.symbols_in_use)
    end

    def mt_status
      { 'twelvedata' => @feed.twelve_status, 'errors' => @feed.errors, 'live' => false }
    end

    def start_translator
      Thread.new do
        loop do
          n = begin
            @translator.tick
          rescue StandardError => e
            Log.info(Lab.t('Ошибка цикла: {e}', e: "#{e.class}: #{e.message}"))
            0
          end
          sleep(n.zero? ? 15 : 1)
        end
      end
    end

    # ------------------------------------------------------------ terminal
    def terminal_payload
      watch = @store.read { |s| (s['watchlist'] + s['holdings'].map { |h| h['ticker'] } + s['positions'].map { |p| p['ticker'] }).uniq }
      mine = (UNIVERSE.keys + watch).uniq
      earnings = @terminal.earnings
      next_big = @terminal.next_big_event
      {
        'overview' => @terminal.overview, 'groups' => Terminal::OVERVIEW, 'names' => Terminal::NAMES,
        'regime' => @terminal.regime, 'status' => @terminal.market_status, 'sessions' => @terminal.sessions,
        'economic' => @terminal.economic, 'next_big_event' => next_big,
        'earnings_mine' => earnings.select { |e| mine.include?(e['ticker']) },
        'earnings_count' => earnings.size,
        'event_pause_min' => @store.config['event_pause_min']
      }
    end

    def alerts_payload
      @store.read { |s| (s['alerts'] || []).sort_by { |a| a['created_at'].to_s }.reverse }
    end

    def add_alert(b)
      a = { 'id' => Lab.id_for("#{b.inspect}#{Time.now.to_f}"), 'type' => b['type'].to_s, 'active' => true, 'created_at' => Lab.iso,
            'note' => b['note'].to_s[0, 120] }
      case a['type']
      when 'price'
        t = b['ticker'].to_s.upcase.strip
        raise Lab.t('Неверный тикер') unless t =~ /\A[A-Z.\-]{1,10}\z/
        raise Lab.t('Укажите цену') unless b['value'].to_f > 0
        a.merge!('ticker' => t, 'op' => b['op'] == 'below' ? 'below' : 'above', 'value' => b['value'].to_f)
      when 'keyword'
        w = b['words'].to_s.strip
        raise Lab.t('Укажите слова для поиска') if w.empty?
        a['words'] = w[0, 80]
      else raise Lab.t('Неизвестный тип оповещения')
      end
      @store.with { |s| (s['alerts'] ||= []) << a }
      a
    end

    def delete_alert(b)
      @store.with { |s| (s['alerts'] ||= []).reject! { |a| a['id'] == b['id'] } }
    end

    # ------------------------------------------------------------ professional statistics and risk
    def analytics
      cfg = @store.config
      cap = cfg['start_capital_eur'].to_f
      trades, log, positions = @store.read { |s| [s['trades'].map(&:dup), s['equity_log'].map(&:dup), s['positions'].map(&:dup)] }
      by_day = Hash.new(0.0)
      trades.each { |t| by_day[Lab.parse_time(t['closed_at']).getlocal.strftime('%Y-%m-%d')] += t['pnl_eur'] }
      daily = by_day.values.map { |p| p / cap }
      mean = daily.empty? ? 0 : daily.sum / daily.size
      sd = daily.size > 1 ? Math.sqrt(daily.sum { |r| (r - mean)**2 } / (daily.size - 1)) : nil
      down = daily.select(&:negative?)
      dsd = down.size > 1 ? Math.sqrt(down.sum { |r| r**2 } / down.size) : nil
      peak = nil
      max_dd = 0.0
      log.each do |e|
        peak = [peak || e['equity'], e['equity']].max
        max_dd = [max_dd, (peak - e['equity']) / peak * 100].max
      end
      group = lambda do |&key|
        trades.group_by(&key).map do |k, ts|
          { 'name' => k.to_s, 'trades' => ts.size, 'win_rate' => (ts.count { |t| t['pnl_eur'] > 0 } * 100.0 / ts.size).round(1),
            'pnl_eur' => ts.sum { |t| t['pnl_eur'] }.round(2) }
        end
      end
      today = @trader.send(:today_trades)
      day_pnl = today.sum { |t| t['pnl_eur'].to_f }
      {
        'trades' => trades.size, 'days' => by_day.size,
        'sharpe' => sd && sd > 0 ? (mean / sd * Math.sqrt(252)).round(2) : nil,
        'sortino' => dsd && dsd > 0 ? (mean / dsd * Math.sqrt(252)).round(2) : nil,
        'expectancy_eur' => trades.empty? ? nil : (trades.sum { |t| t['pnl_eur'] } / trades.size).round(2),
        'avg_hold_min' => trades.empty? ? nil : (trades.sum { |t| t['minutes_held'].to_f } / trades.size).round(1),
        'best_trade' => trades.max_by { |t| t['pnl_eur'] }&.slice('ticker', 'pnl_eur', 'closed_at'),
        'worst_trade' => trades.min_by { |t| t['pnl_eur'] }&.slice('ticker', 'pnl_eur', 'closed_at'),
        'max_drawdown_pct' => max_dd.round(2),
        'by_hour' => group.call { |t| Lab.parse_time(t['opened_at']).getlocal.hour }.sort_by { |x| x['name'].to_i },
        'by_weekday' => group.call { |t| Lab.parse_time(t['opened_at']).getlocal.wday }.sort_by { |x| (x['name'].to_i + 6) % 7 },
        'by_ticker' => group.call { |t| t['ticker'] }.sort_by { |x| -x['trades'] }.first(15),
        'by_source' => group.call { |t| Array(t['sources']).first || '—' }.sort_by { |x| -x['trades'] }.first(15),
        'risk' => {
          'exposure_eur' => positions.sum { |p| p['size_eur'] }.round(2),
          'open_risk_eur' => positions.sum { |p| p['size_eur'] * cfg['stop_loss_pct'] / 100.0 }.round(2),
          'unrealized_eur' => positions.sum { |p| p['unrealized_eur'].to_f }.round(2),
          'day_pnl_eur' => day_pnl.round(2), 'daily_loss_limit_eur' => cfg['daily_loss_limit_eur'],
          'trades_today' => today.size, 'max_trades_per_day' => cfg['max_trades_per_day'],
          'regime' => @terminal.regime, 'next_big_event' => @terminal.next_big_event,
          'by_ticker' => positions.group_by { |p| p['ticker'] }.map { |k, ps| [k, ps.sum { |p| p['size_eur'] }.round(2)] }.to_h,
          'capital_eur' => cfg['start_capital_eur'], 'stop_loss_pct' => cfg['stop_loss_pct'], 'take_profit_pct' => cfg['take_profit_pct']
        }
      }
    end

    def export_csv(kind)
      @store.read do |s|
        CSV.generate do |csv|
          if kind == 'trades'
            csv << %w[opened_at closed_at ticker direction size_eur entry_price exit_price net_return_pct pnl_eur exit_reason event_type verification headline sources]
            s['trades'].each do |t|
              csv << [t['opened_at'], t['closed_at'], t['ticker'], t['direction'], t['size_eur'], t['entry_price'], t['exit_price'],
                      t['net_return_pct'], t['pnl_eur'], t['exit_reason'], t['event_type'], t['verification'], t['headline'], Array(t['sources']).join('; ')]
            end
          else
            csv << %w[published_at source title url topic importance content_type credibility summary_ru summary_en verification]
            s['news'].each do |n|
              a = n['analysis'] || {}
              csv << [n['published_at'], n['source'], n['title'], n['url'], a['topic'] || n['topic'], a['importance'], a['content_type'],
                      a['credibility'], a['summary_ru'], a['summary_en'], n.dig('verification', 'status')]
            end
          end
        end
      end
    end

    def translator_status
      { 'ru' => @translator.available?('ru'), 'en' => @translator.available?('en'),
        'names' => Translator::NAMES, 'status' => @store.read { |s| s['status']['translator'] } }
    end

    def start_ai_worker
      Thread.new do
        last_categorize = Time.at(0)
        last_research = Time.at(0)
        loop do
          begin
            analysed = 0
            3.times { analysed += @analyzer.ai_pass }
            @research.fetch # every 6 hours (checked inside)
            # news first; research when the AI is free, and at least one article every 8 minutes anyway
            if analysed.zero? || Time.now - last_research > 480
              n = @research.analyse_one
              last_research = Time.now if n.positive?
              analysed += n
            end
            if Time.now - last_categorize > 300
              @fin_ai.categorize_pending
              last_categorize = Time.now
            end
          rescue StandardError => e
            Log.info(Lab.t('Ошибка цикла: {e}', e: "#{e.class}: #{e.message} #{e.backtrace&.first}"))
          end
          sleep(analysed.zero? ? 20 : 2)
        end
      end
    end

    def wake!
      @wake << true
    end

    # ------------------------------------------------------------ API payloads
    def dashboard
      cfg = @store.config
      eq = @trader.equity
      @store.read do |s|
        trades = s['trades']
        month = Time.now.strftime('%Y-%m')
        month_trades = trades.select { |t| Lab.parse_time(t['closed_at']).getlocal.strftime('%Y-%m') == month }
        wins = trades.select { |t| t['pnl_eur'] > 0 }
        losses = trades.reject { |t| t['pnl_eur'] > 0 }
        days = [(Lab.now - Lab.parse_time(s['account_started'])) / 86_400.0, 0.01].max
        realized = trades.sum { |t| t['pnl_eur'] }
        {
          'equity' => eq.round(2), 'start_capital' => cfg['start_capital_eur'],
          'realized' => realized.round(2),
          'unrealized' => s['positions'].sum { |p| p['unrealized_eur'].to_f }.round(2),
          'month_pnl' => month_trades.sum { |t| t['pnl_eur'] }.round(2), 'month_trades' => month_trades.size,
          'target' => cfg['monthly_target_eur'], 'stretch' => cfg['monthly_stretch_eur'],
          'per_month_pace' => days >= 3 ? (realized / days * 30).round(2) : nil,
          'days_running' => days.round(1),
          'trades' => trades.size,
          'win_rate' => trades.empty? ? nil : (wins.size * 100.0 / trades.size).round(1),
          'avg_win' => wins.empty? ? nil : (wins.sum { |t| t['pnl_eur'] } / wins.size).round(2),
          'avg_loss' => losses.empty? ? nil : (losses.sum { |t| t['pnl_eur'] } / losses.size).round(2),
          'profit_factor' => losses.sum { |t| -t['pnl_eur'] } > 0 ? (wins.sum { |t| t['pnl_eur'] } / losses.sum { |t| -t['pnl_eur'] }).round(2) : nil,
          'fees_paid' => trades.sum { |t| t['size_eur'] * 2 * (t['fee_pct'] || cfg['fee_pct_per_side']) / 100 }.round(2),
          'max_drawdown' => max_drawdown(s['equity_log']),
          'benchmark' => s['benchmark'] && s['equity_log'].last ? s['equity_log'].last['benchmark'] : nil,
          'benchmark_since' => s['benchmark'] && s['benchmark']['at'],
          'positions' => s['positions'],
          'recent_trades' => trades.last(8).reverse,
          'equity_log' => downsample(s['equity_log'], 300),
          'status' => s['status'], 'claude_usage' => s['claude_usage'].reject { |k, _| k == 'recent_calls' },
          'fx' => @market.fx_info,
          'setup' => { 'finnhub' => !cfg['finnhub_key'].empty?, 'claude' => !cfg['anthropic_key'].empty?,
                       'ai' => cfg['ai_engine'], 'ai_ok' => LLM.available?(@store), 'ai_error' => LLM.local_error,
                       'demo' => cfg['demo_prices'] },
          'news_count' => s['news'].size,
          'verified_today' => s['stories'].values.count { |st| st['verified_at'] && Lab.minutes_since(st['verified_at']) < 1440 },
          'log' => Log.recent(40)
        }
      end
    end

    def news_payload
      @store.read do |s|
        top = s['stories'].values.max_by(800) { |st| st['first_seen'].to_s }
        keys = top.map { |st| [st['key'], []] }.to_h
        # one pass over the news (was: one full scan per story - 11 million comparisons with the data lock held)
        s['news'].each do |n|
          list = keys[n['story']]
          list << n.slice('id', 'source', 'tier', 'title', 'url', 'published_at', 'analysis', 'topic') if list
        end
        {
          'stories' => top.map { |st| st.reject { |k, _| k == 'tokens' }.merge('items' => keys[st['key']]) },
          'pending' => s['news'].count { |n| n['analysis'].nil? },
          'sources' => SOURCES.map { |x| x.slice('name', 'tier') }.uniq,
          'feeds' => s['status'].dig('news', 'feeds')
        }
      end
    end

    # What research says vs what the app measured itself (shadow tests). Only measurements change trading.
    def questions_payload
      ev = @trader.shadow.evidence
      rc = @research.counts['by_question']
      v = ev['by_variant']
      h = ev['by_horizon']
      fresh = { 'n' => v['verified']['15']['n'] + v['single']['15']['n'],
                'avg' => weighted(v['verified']['15'], v['single']['15']) }
      enough = ->(*xs) { xs.all? { |x| x['n'] >= Shadow::MIN_SAMPLES } }
      pct = ->(x) { format('%+.2f%%', x['avg']) }
      verdicts = {
        'priced_in' => if enough.call(fresh, v['late']['15'])
                         [v['late']['15']['avg'] < fresh['avg'] ? 'yes' : 'no',
                          Lab.t('свежие сигналы {a}, поздние {b} за 15 мин', a: pct.call(fresh), b: pct.call(v['late']['15']))]
                       end,
        'verification' => if enough.call(v['verified']['15'], v['single']['15'])
                            [v['verified']['15']['avg'] > v['single']['15']['avg'] ? 'yes' : 'no',
                             Lab.t('подтверждённые {a}, один источник {b} за 15 мин', a: pct.call(v['verified']['15']), b: pct.call(v['single']['15']))]
                          end,
        'drift' => if enough.call(h['5'], h['60'])
                     [h['60']['avg'] > h['5']['avg'] && h['60']['avg'] > 0 ? 'yes' : 'no',
                      Lab.t('через 5 мин {a}, через 60 мин {b}', a: pct.call(h['5']), b: pct.call(h['60']))]
                   end,
        'reversal' => if enough.call(h['5'], h['60'])
                        [h['60']['avg'] < h['5']['avg'] ? 'yes' : 'no', Lab.t('через 5 мин {a}, через 60 мин {b}', a: pct.call(h['5']), b: pct.call(h['60']))]
                      end
      }
      Research::QUESTIONS.reject { |k, _| k == 'not_relevant' }.map do |k, text|
        verdict, detail = verdicts[k]
        { 'key' => k, 'text' => text, 'articles' => rc[k].to_i, 'checked' => verdicts.key?(k),
          'verdict' => verdict, 'detail' => detail }
      end
    end

    def ledger_payload(q)
      acc = Ledger::ACCOUNTS.include?(q['account']) ? q['account'] : 'auto'
      journal = @ledger.journal(acc)
      { 'account' => acc, 'currency' => @ledger.currency(acc), 'balance' => @ledger.balance_sheet(acc),
        'statement' => @ledger.statement(acc, %w[day week month year].include?(q['period']) ? q['period'] : 'month'),
        'by_instrument' => @ledger.by_instrument(acc), 'journal' => journal.last(500).reverse, 'journal_total' => journal.size }
    end

    def experiments_payload(q)
      sh = @trader.shadow
      cfg = @store.config
      horizon = [5, 15, 30, 60].include?(q['horizon'].to_i) ? q['horizon'].to_i : 15
      f = { 'event' => q['event'].to_s }
      all = sh.samples(f)
      { 'strategies' => sh.strategies(f), 'slices' => sh.slices(horizon, f), 'horizon' => horizon,
        'samples' => all.size, 'with_path' => all.count { |x| x['path'].to_a.any? },
        'current' => { 'hold' => cfg['hold_minutes'], 'tp' => cfg['take_profit_pct'], 'sl' => cfg['stop_loss_pct'] },
        'proven' => EVENT_TYPES.map { |e| [e, sh.best_strategy(e)] }.to_h.compact,
        'events' => sh.samples('all_variants' => true).map { |x| x['event'] }.uniq.sort,
        'min_samples' => Shadow::MIN_SAMPLES, 'proven_samples' => Shadow::PROVEN_SAMPLES }
    end

    def library_payload(q)
      @research.library(q).merge('by_source' => @research.by_source, 'counts' => @research.counts,
                                 'foundations' => Research::FOUNDATIONS, 'questions' => Research::QUESTIONS)
    end

    def weighted(a, b)
      n = a['n'] + b['n']
      n.zero? ? 0.0 : ((a['avg'] * a['n'] + b['avg'] * b['n']) / n).round(3)
    end

    def learning_payload
      rows = @learner.table
      trades = @store.read { |s| s['trades'].dup }
      by = lambda do |key|
        trades.group_by { |t| t[key] }.map do |k, ts|
          { 'name' => k, 'trades' => ts.size, 'win_rate' => (ts.count { |t| t['pnl_eur'] > 0 } * 100.0 / ts.size).round(1),
            'pnl_eur' => ts.sum { |t| t['pnl_eur'] }.round(2),
            'avg_return_pct' => (ts.sum { |t| t['net_return_pct'] } / ts.size).round(3) }
        end.sort_by { |x| -x['trades'] }
      end
      { 'shadow' => { 'evidence' => @trader.shadow.evidence, 'rules' => @trader.shadow.table.first(40), 'recent' => @trader.shadow.recent,
                      'hold' => EVENT_TYPES.map { |e| [e, @trader.shadow.best_hold(e)] }.to_h.compact, 'default_hold' => @store.config['hold_minutes'] },
        'research' => { 'items' => @research.list, 'counts' => @research.counts }, 'questions' => questions_payload,
        'learning_mode' => @store.config['learning_mode'],
        'rules' => rows, 'by_event' => by.call('event_type'), 'by_verification' => by.call('verification'),
        'by_exit' => by.call('exit_reason'), 'trades' => trades.last(300).reverse }
    end

    def portfolio_payload
      fx = @market.usd_to_eur
      holdings = @store.read { |s| s['holdings'].map(&:dup) }
      rows = holdings.map do |h|
        q = @market.quote(h['ticker'])
        price = q && q['price']
        cost = h['qty'] * h['buy_price']
        value = price ? h['qty'] * price : nil
        h.merge('price' => price, 'prev_close' => q && q['prev_close'],
                'day_change_pct' => q && q['prev_close'].to_f > 0 ? ((price / q['prev_close'] - 1) * 100).round(2) : nil,
                'cost_usd' => cost.round(2), 'value_usd' => value&.round(2),
                'pnl_usd' => value ? (value - cost).round(2) : nil,
                'pnl_pct' => value && cost > 0 ? ((value / cost - 1) * 100).round(2) : nil,
                'value_eur' => value ? (value * fx).round(2) : nil, 'pnl_eur' => value ? ((value - cost) * fx).round(2) : nil)
      end
      { 'holdings' => rows, 'usd_eur' => fx, 'prices_available' => @market.available? }
    end

    def settings_payload
      cfg = @store.config
      mask = ->(k) { k.to_s.empty? ? '' : "••••#{k.to_s[-4..-1]}" }
      cfg.delete('auth_hash') # never leaves the server, not even masked
      SECRET_KEYS.each_with_object(cfg) { |k, c| c[k] = mask.call(cfg[k]) }
    end

    def save_settings(body)
      changes = body.dup
      SECRET_KEYS.each { |k| changes.delete(k) if changes[k].to_s.start_with?('••••') }
      %w[auth_hash lan_access].each { |k| changes.delete(k) } # only through the Mac-only access endpoints
      demo_before = @store.config['demo_prices']
      mono_before = @store.config['monobank_token']
      @store.update_config(changes)
      if mono_before != @store.config['monobank_token']
        @mono.reset!
        Log.info(Lab.t('Токен monobank изменён — начинаю загрузку выписок'))
      end
      if demo_before != @store.config['demo_prices']
        @store.reset_account!
        Log.info(Lab.t('Режим цен изменён — виртуальный счёт сброшен, чтобы не смешивать демо и реальные данные'))
      end
      wake!
    end

    def add_holding(b)
      t = b['ticker'].to_s.upcase.strip
      raise Lab.t('Укажите тикер') unless t =~ /\A[A-Z.\-]{1,10}\z/
      qty = b['qty'].to_f
      price = b['buy_price'].to_f
      raise Lab.t('Количество и цена должны быть больше 0') unless qty > 0 && price > 0
      @store.with do |s|
        s['holdings'] << { 'id' => Lab.id_for("#{t}#{Time.now.to_f}"), 'ticker' => t, 'qty' => qty, 'buy_price' => price,
                           'buy_date' => b['buy_date'].to_s, 'note' => b['note'].to_s[0, 120] }
      end
    end

    # ------------------------------------------------------------ market (watchlist + instrument page)
    def market_payload
      groups = @store.read do |s|
        recent = s['stories'].values.select { |st| st['verified_at'] && Lab.minutes_since(st['first_seen']) < 1440 }
        {
          'positions' => s['positions'].map { |p| p['ticker'] }.uniq,
          'signals' => recent.flat_map { |st| Array(st['signals']).map { |g| g['ticker'] } }.uniq,
          'portfolio' => s['holdings'].map { |h| h['ticker'] }.uniq,
          'watchlist' => s['watchlist'].dup
        }
      end
      tickers = groups.values.flatten.uniq.first(40)
      quotes = tickers.map do |t|
        q = @market.quote(t)
        [t, q && { 'price' => q['price'], 'change_pct' => q['prev_close'].to_f > 0 ? ((q['price'] / q['prev_close'] - 1) * 100).round(2) : nil,
                   'fresh' => q['fresh'] }]
      end.to_h
      { 'groups' => groups, 'quotes' => quotes, 'names' => UNIVERSE.select { |k, _| tickers.include?(k) },
        'universe' => UNIVERSE, 'prices_available' => @market.available?,
        'broker_url_template' => @store.config['broker_url_template'] }
    end

    def ticker_payload(t)
      t = t.to_s.upcase
      raise Lab.t('Неверный тикер') unless t =~ /\A[A-Z.\-]{1,10}\z/
      q = @market.quote(t)
      profile = @market.finnhub("/stock/profile2?symbol=#{t}", 86_400)
      recs = @market.finnhub("/stock/recommendation?symbol=#{t}", 6 * 3600)
      from = (Time.now - 7 * 86_400).strftime('%Y-%m-%d')
      news = @market.finnhub("/company-news?symbol=#{t}&from=#{from}&to=#{Time.now.strftime('%Y-%m-%d')}", 900)
      news = Array(news).select { |n| FINNHUB_ALLOWED.keys.any? { |k| n['source'].to_s.downcase.include?(k) } }.first(15).map do |n|
        { 'source' => n['source'], 'headline' => n['headline'], 'url' => n['url'], 'time' => Lab.iso(Time.at(n['datetime'].to_i)) }
      end
      app = @store.read do |s|
        {
          'stories' => s['stories'].values.select { |st| Array(st['signals']).any? { |g| g['ticker'] == t } }
                                   .sort_by { |st| st['first_seen'] }.reverse.first(15)
                                   .map { |st| st.slice('headline', 'status', 'status_ru', 'first_seen', 'sources', 'decisions').merge('signal' => st['signals'].find { |g| g['ticker'] == t }) },
          'positions' => s['positions'].select { |p| p['ticker'] == t },
          'trades' => s['trades'].select { |x| x['ticker'] == t }.last(30).reverse,
          'holding' => s['holdings'].select { |h| h['ticker'] == t },
          'watched' => s['watchlist'].include?(t)
        }
      end
      rules = @learner.table.select { |r| r['ticker'] == t }
      {
        'ticker' => t, 'name' => (profile.is_a?(Hash) && profile['name']) || UNIVERSE[t],
        'quote' => q && q.merge('time' => Lab.iso(q['time'])), 'profile' => profile.is_a?(Hash) && !profile.empty? ? profile : nil,
        'recommendations' => Array(recs).first(4), 'company_news' => news, 'rules' => rules,
        'broker_url_template' => @store.config['broker_url_template']
      }.merge(app)
    end

    def watch(b)
      t = b['ticker'].to_s.upcase.strip
      raise Lab.t('Неверный тикер') unless t =~ /\A[A-Z.\-]{1,10}\z/
      @store.with do |s|
        b['on'] ? (s['watchlist'] << t unless s['watchlist'].include?(t)) : s['watchlist'].delete(t)
        s['watchlist'] = s['watchlist'].first(30)
      end
    end

    def article(id)
      @reader.article(id.to_s)
    end

    def translate_first(b)
      { 'queued' => @analyzer.prioritize(Array(b['ids']).map(&:to_s)) }
    end

    # Quick search (⌘K): news of the last 48 h, bank transactions, tickers. Every word must match.
    def search(q, scope)
      words = q.to_s.dup.force_encoding('UTF-8').scrub.downcase.split(/\s+/).reject(&:empty?).first(8)
      return { 'news' => [], 'transactions' => [], 'tickers' => [] } if words.empty?
      hit = ->(text) { t = text.downcase; words.all? { |w| t.include?(w) } }
      out = {}
      @store.read do |s|
        if %w[all news].include?(scope)
          by_story = {}
          s['news'].each do |n|
            a = n['analysis'] || {}
            next unless hit.call([n['title'], n['summary'], a['summary_ru'], a['summary_en'], n['source']].compact.join(' '))
            k = n['story'] || n['id']
            prev = by_story[k]
            by_story[k] = n if prev.nil? || n['published_at'] > prev['published_at']
          end
          out['news'] = by_story.values.sort_by { |n| n['published_at'] }.reverse.first(40).map do |n|
            st = s['stories'][n['story']] || {}
            n.slice('id', 'source', 'title', 'url', 'published_at').merge(
              'story' => n['story'], 'summary_ru' => st['summary_ru'], 'summary_en' => st['summary_en'],
              'importance' => st['importance'] || n.dig('analysis', 'importance'), 'status' => st['status'],
              'topic' => st['topic'] || n['topic']
            )
          end
        end
        if %w[all tx].include?(scope)
          names = s['finance']['accounts'].map { |a| [a['id'], a['name']] }.to_h
          out['transactions'] = s['finance']['transactions'].select do |t|
            hit.call([t['description'], t['comment'], t['counter_name'], t['category'], t['amount'].to_s].compact.join(' '))
          end.first(30).map { |t| t.slice('id', 'time', 'amount', 'currency', 'description', 'category').merge('account' => names[t['account']]) }
        end
      end
      if %w[all tickers].include?(scope)
        out['tickers'] = UNIVERSE.select { |t, name| hit.call("#{t} #{name}") }.first(10).map { |t, name| { 'ticker' => t, 'name' => name } }
      end
      out
    end

    # ------------------------------------------------------------ phone alerts
    def notify_payload
      { 'channels' => @notifier.channels, 'log' => @store.read { |s| (s['notify'] || {})['log'].to_a.first(30) } }
    end

    def notify_test(b)
      ch = b['channel'].to_s
      raise Lab.t('Неизвестный канал') unless %w[telegram imessage whatsapp].include?(ch)
      raise Lab.t('Сначала заполните и сохраните настройки этого канала') unless @notifier.channels.include?(ch)
      { 'result' => @notifier.deliver("#{Lab.t('✅ W1ssLock: тестовое уведомление. Канал работает.')}\n#{Time.now.strftime('%d.%m.%Y %H:%M')}", 'test', only: ch)[ch] }
    end

    def telegram_chat
      r = @notifier.telegram_chat_id
      @store.update_config('notify_telegram_chat' => r['chat_id'])
      r
    end

    # ------------------------------------------------------------ personal finance
    def finance_payload(month)
      month = Time.now.strftime('%Y-%m') unless month.to_s =~ /\A\d{4}-\d{2}\z/
      rates = @rates.get
      fx = @market.usd_to_eur
      cfg = @store.config
      invest_usd = @store.read { |s| s['holdings'].sum { |h| h['qty'] * h['buy_price'] } }
      @store.read do |s|
        fin = s['finance']
        accounts = fin['accounts'].map do |a|
          a.merge('balance_uah' => Finance.to_uah(a['balance'].to_f, a['currency'], rates).round(2))
        end
        start = Time.now.to_i - cfg['finance_backfill_months'] * 30 * 86_400
        cursors = fin['mono']['cursors'] || {}
        mono_accounts = fin['accounts'].select { |a| a['bank'] == 'monobank' && a['synced'] }
        progress = mono_accounts.map do |a|
          back = cursors.dig(a['id'], 'back') || Time.now.to_i
          [(Time.now.to_i - back).to_f / (Time.now.to_i - start), 1].min
        end
        cash = accounts.sum { |a| a['balance_uah'] }
        {
          'summary' => Finance.summary(fin, rates, month),
          'accounts' => accounts,
          'net_worth' => { 'cash_uah' => cash.round(2), 'investments_uah' => (invest_usd * rates['USD'].to_f).round(2),
                           'total_uah' => (cash + invest_usd * rates['USD'].to_f).round(2),
                           'total_eur' => rates['EUR'] ? ((cash + invest_usd * rates['USD'].to_f) / rates['EUR']).round(2) : nil },
          'subscriptions' => Finance.subscriptions(fin, rates),
          'categories' => Finance::CATEGORIES,
          'rates' => rates.slice('USD', 'EUR', 'PLN'), 'rates_date' => @rates.date, 'usd_eur' => fx,
          'monobank' => { 'configured' => !cfg['monobank_token'].empty?,
                          'progress' => progress.empty? ? nil : (progress.sum / progress.size * 100).round,
                          'status' => s['status']['monobank'], 'client' => fin['mono']['client_name'] },
          'claude' => LLM.available?(@store),
          'transactions_total' => fin['transactions'].size,
          'import_mappings' => fin['import_mappings']
        }
      end
    end

    def transactions_payload(q)
      @store.read do |s|
        list = s['finance']['transactions']
        list = list.select { |t| Finance.month_of(t) == q['month'] } if q['month'].to_s =~ /\A\d{4}-\d{2}\z/
        list = list.select { |t| t['category'] == q['category'] } unless q['category'].to_s.empty?
        list = list.select { |t| t['account'] == q['account'] } unless q['account'].to_s.empty?
        unless q['q'].to_s.strip.empty?
          needle = q['q'].to_s.downcase
          list = list.select { |t| "#{t['description']} #{t['comment']} #{t['counter_name']}".downcase.include?(needle) }
        end
        names = s['finance']['accounts'].map { |a| [a['id'], a['name']] }.to_h
        { 'total' => list.size,
          'transactions' => list.first(500).map { |t| t.merge('account_name' => names[t['account']] || t['bank']) } }
      end
    end

    def set_category(b)
      cat = b['category'].to_s
      raise Lab.t('Неизвестная категория') unless Finance::CATEGORIES.include?(cat)
      @store.with do |s|
        fin = s['finance']
        tx = fin['transactions'].find { |t| t['id'] == b['id'] }
        raise Lab.t('Операция не найдена') unless tx
        if b['apply_all']
          key = Finance.norm_desc(tx['description'])
          fin['rules'][key] = cat unless key.empty?
          fin['transactions'].each do |t|
            next unless Finance.norm_desc(t['description']) == key
            t['category'] = cat
            t['category_source'] = 'rule'
          end
        else
          tx['category'] = cat
          tx['category_source'] = 'manual'
        end
      end
    end

    def set_budget(b)
      cat = b['category'].to_s
      raise Lab.t('Неизвестная категория') unless Finance::CATEGORIES.include?(cat)
      @store.with do |s|
        limit = b['limit'].to_f
        limit > 0 ? s['finance']['budgets'][cat] = limit.round(2) : s['finance']['budgets'].delete(cat)
      end
    end

    def import_preview(b)
      rows = Importer.parse(b['filename'].to_s, b['data'])
      raise Lab.t('В файле нет строк') if rows.empty?
      token = Lab.id_for("#{b['filename']}#{Time.now.to_f}")
      @imports.shift while @imports.size > 5
      @imports[token] = rows
      header = Importer.guess_header(rows)
      { 'token' => token, 'rows' => rows.first(header + 12), 'header_row' => header, 'row_count' => rows.size }
    end

    def import_commit(b)
      rows = @imports[b['token']]
      raise Lab.t('Файл устарел — загрузите его ещё раз') unless rows
      m = b['mapping'] || {}
      raise Lab.t('Выберите колонку с датой') if m['date'].to_s.empty?
      raise Lab.t('Выберите колонку суммы (или списание/зачисление)') if m['amount'].to_s.empty? && m['debit'].to_s.empty? && m['credit'].to_s.empty?
      m['bank'] = m['bank'].to_s.strip.empty? ? 'Sense Bank' : m['bank'].to_s.strip
      m['account'] = m['account'].to_s.strip.empty? ? "#{m['bank']} карта" : m['account'].to_s.strip
      m['account_currency'] = m['account_currency'].to_s =~ /\A[A-Z]{3}\z/ ? m['account_currency'] : 'UAH'
      txs, skipped = Importer.build_transactions(rows, m)
      raise Lab.t('Не найдено ни одной операции — проверьте выбор колонок') if txs.empty?
      added = 0
      @store.with do |s|
        fin = s['finance']
        acc_id = "imp:#{Lab.id_for(m['account'])}"
        unless fin['accounts'].any? { |a| a['id'] == acc_id }
          fin['accounts'] << { 'id' => acc_id, 'bank' => m['bank'], 'kind' => 'card', 'name' => m['account'],
                               'currency' => m['account_currency'], 'balance' => 0.0, 'synced' => false, 'manual' => true }
        end
        added = Finance.add_transactions(fin, txs)
        fin['import_mappings'][m['bank']] = m.reject { |k, _| k == 'account' }
      end
      @imports.delete(b['token'])
      Log.info(Lab.t('Импорт {bank}: +{n} операций (пропущено строк: {s})', bank: m['bank'], n: added, s: skipped))
      { 'added' => added, 'duplicates' => txs.size - added, 'skipped' => skipped }
    end

    def update_account(b)
      @store.with do |s|
        a = s['finance']['accounts'].find { |x| x['id'] == b['id'] }
        raise Lab.t('Счёт не найден') unless a
        a['name'] = b['name'].to_s.strip unless b['name'].to_s.strip.empty?
        a['balance'] = b['balance'].to_f if a['manual'] && !b['balance'].nil?
      end
    end

    def ask(b)
      q = b['question'].to_s.strip
      raise Lab.t('Введите вопрос') if q.empty?
      { 'answer' => @fin_ai.answer(q[0, 1000]) }
    end

    def categorize_now
      { 'changed' => @fin_ai.categorize_pending }
    end

    private

    def max_drawdown(log)
      peak = nil
      dd = 0.0
      log.each do |e|
        peak = [peak || e['equity'], e['equity']].max
        dd = [dd, peak - e['equity']].max
      end
      dd.round(2)
    end

    def downsample(arr, n)
      return arr if arr.size <= n
      step = arr.size.to_f / n
      (0...n).map { |i| arr[(i * step).floor] } + [arr.last]
    end
  end
end

require 'timeout'
app = Lab::App.new
app.start_worker unless ENV["NEWSLAB_NO_WORKERS"] # tests start the server without background jobs
server = WEBrick::HTTPServer.new(Port: Lab::PORT, BindAddress: '127.0.0.1', AccessLog: [],
                                 Logger: WEBrick::Log.new($stderr, WEBrick::Log::WARN))

json = lambda do |res, obj, code = 200|
  res.status = code
  res['Content-Type'] = 'application/json; charset=utf-8'
  res['Cache-Control'] = 'no-store'
  res.body = JSON.generate(obj)
end

STATIC = { '/' => ['index.html', 'text/html'], '/app.js' => ['app.js', 'application/javascript'],
           '/app.css' => ['app.css', 'text/css'], '/finance.js' => ['finance.js', 'application/javascript'],
           '/market.js' => ['market.js', 'application/javascript'],
           '/stats.js' => ['stats.js', 'application/javascript'],
           '/i18n.js' => ['i18n.js', 'application/javascript'],
           '/news.js' => ['news.js', 'application/javascript'],
           '/search.js' => ['search.js', 'application/javascript'],
           '/terminal.js' => ['terminal.js', 'application/javascript'],
           '/trade' => ['mt.html', 'text/html'], '/mt.js' => ['mt.js', 'application/javascript'],
           '/mtchart.js' => ['mtchart.js', 'application/javascript'], '/mt.css' => ['mt.css', 'text/css'],
           '/login' => ['login.html', 'text/html'], '/access.js' => ['access.js', 'application/javascript'],
           '/books.js' => ['books.js', 'application/javascript'], '/lab.js' => ['lab.js', 'application/javascript'],
           '/strategies.js' => ['strategies.js', 'application/javascript'] }.freeze

static_proc = lambda do |req, res|
  if req.path == '/w1sslock-ca.crt' # public root certificate (no secret) to install on the phone once
    res['Content-Type'] = 'application/x-x509-ca-cert'
    res.body = OpenSSL::X509::Certificate.new(Lab::TLS.ca_pem).to_der
    next
  end
  file, type = STATIC[req.path]
  if file
    res['Content-Type'] = "#{type}; charset=utf-8"
    res.body = File.read(File.join(Lab::ROOT, 'public', file))
  else
    res.status = 404
    res.body = 'Not found'
  end
end

lan = {} # the HTTPS server for the home network (started/stopped from Settings on the Mac)
local_req = ->(req) { Lab::Auth.local?(req.peeraddr[3]) }
mac_only = ->(req) { raise Lab.t('Это можно сделать только на самом Mac') unless local_req.call(req) }

api_proc = lambda do |req, res|
  begin
    raw = begin
            req.body
          rescue WEBrick::HTTPStatus::LengthRequired # POST without a body
            nil
          end
    body = raw && !raw.empty? ? JSON.parse(raw) : {}
    case [req.request_method, req.path]
    when ['GET', '/api/dashboard'] then json.call(res, app.dashboard)
    when ['GET', '/api/news'] then json.call(res, app.news_payload)
    when ['GET', '/api/article'] then json.call(res, app.article(req.query['id']))
    when ['POST', '/api/translate'] then json.call(res, app.translate_first(body))
    when ['GET', '/api/translator'] then json.call(res, app.translator_status)
    when ['GET', '/api/terminal'] then json.call(res, app.terminal_payload)
    # ---- demo trading terminal (/trade). Orders: preview -> confirmed one-time ticket -> execute
    when ['GET', '/api/mt/symbols'] then json.call(res, { 'symbols' => app.mt_symbols, 'status' => app.mt_status })
    when ['GET', '/api/mt/quotes'] then json.call(res, app.mt_quotes(req.query['symbols'], req.query['focus']))
    when ['GET', '/api/mt/candles'] then json.call(res, app.feed.candles(req.query['symbol'].to_s, req.query['tf'].to_s, (req.query['limit'] || 300).to_i))
    when ['GET', '/api/mt/account'] then json.call(res, app.broker.snapshot)
    when ['POST', '/api/mt/preview'] then json.call(res, app.broker.preview(body))
    when ['POST', '/api/mt/execute'] then json.call(res, app.broker.execute(body['ticket']))
    when ['POST', '/api/mt/modify'] then json.call(res, ok: app.broker.modify(body))
    when ['POST', '/api/mt/cancel'] then json.call(res, ok: app.broker.cancel(body))
    when ['GET', '/api/mt/history'] then json.call(res, app.broker.history(req.query))
    when ['GET', '/api/mt/messages'] then json.call(res, app.broker.messages(mark_read: req.query['read'] == '1'))
    when ['POST', '/api/mt/reset']
      raise Lab.t('Для сброса подтвердите действие') unless body['confirm'] == 'RESET'
      app.broker.reset!
      json.call(res, ok: true)
    when ['GET', '/api/analytics'] then json.call(res, app.analytics)
    when ['GET', '/api/ledger'] then json.call(res, app.ledger_payload(req.query))
    when ['GET', '/api/strategies'] then json.call(res, app.strategies.payload)
    when ['GET', '/api/manual-assets'] then json.call(res, app.manual.list)
    when ['POST', '/api/manual-assets'] then json.call(res, app.manual.add(body))
    when ['POST', '/api/manual-assets/delete']
      app.manual.delete(body['id'].to_s)
      json.call(res, ok: true)
    when ['GET', '/api/experiments'] then json.call(res, app.experiments_payload(req.query))
    when ['GET', '/api/library'] then json.call(res, app.library_payload(req.query))
    when ['GET', '/api/learnlog'] then json.call(res, app.learnlog.list)
    when ['GET', '/api/export/ledger-auto.csv'], ['GET', '/api/export/ledger-demo.csv']
      acc = req.path.include?('demo') ? 'demo' : 'auto'
      res['Content-Type'] = 'text/csv; charset=utf-8'
      res['Content-Disposition'] = "attachment; filename=\"w1sslock-ledger-#{acc}-#{Time.now.strftime('%Y-%m-%d')}.csv\""
      res.body = app.ledger.csv(acc)
    when ['GET', '/api/alerts'] then json.call(res, app.alerts_payload)
    when ['POST', '/api/alerts'] then json.call(res, app.add_alert(body))
    when ['POST', '/api/alerts/delete']
      app.delete_alert(body)
      json.call(res, ok: true)
    when ['GET', '/api/export/trades.csv'], ['GET', '/api/export/news.csv']
      kind = req.path.include?('trades') ? 'trades' : 'news'
      res['Content-Type'] = 'text/csv; charset=utf-8'
      res['Content-Disposition'] = "attachment; filename=\"w1sslock-#{kind}-#{Time.now.strftime('%Y-%m-%d')}.csv\""
      res.body = "﻿" + app.export_csv(kind) # BOM so Excel opens Cyrillic correctly
    when ['GET', '/api/search'] then json.call(res, app.search(req.query['q'], req.query['scope'] || 'all'))
    when ['GET', '/api/learning'] then json.call(res, app.learning_payload)
    when ['GET', '/api/portfolio'] then json.call(res, app.portfolio_payload)
    when ['POST', '/api/portfolio']
      app.add_holding(body)
      json.call(res, ok: true)
    when ['DELETE', '/api/portfolio']
      app.store.with { |s| s['holdings'].reject! { |h| h['id'] == body['id'] } }
      json.call(res, ok: true)
    # ---- login for devices on the home network (requests from this Mac need no login)
    when ['GET', '/api/auth/state']
      token = req.cookies.find { |c| c.name == Lab::Auth::COOKIE }&.value
      json.call(res, { 'local' => local_req.call(req), 'password_set' => app.auth.password_set?, 'logged_in' => local_req.call(req) || app.auth.valid?(token) })
    when ['POST', '/api/login']
      token = app.auth.login(body['password'], req.peeraddr[3], req['User-Agent'])
      res['Set-Cookie'] = "#{Lab::Auth::COOKIE}=#{token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=#{Lab::Auth::SESSION_DAYS * 86_400}"
      json.call(res, ok: true)
    when ['POST', '/api/logout']
      app.auth.logout(req.cookies.find { |c| c.name == Lab::Auth::COOKIE }&.value)
      res['Set-Cookie'] = "#{Lab::Auth::COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0"
      json.call(res, ok: true)
    when ['GET', '/api/auth/status']
      mac_only.call(req)
      cfg = app.store.config
      json.call(res, { 'password_set' => app.auth.password_set?, 'lan_access' => cfg['lan_access'], 'running' => !lan[:server].nil?,
                       'error' => lan[:error], 'port' => Lab::LAN_PORT,
                       'urls' => (Lab::TLS.local_ips.map { |ip| "https://#{ip}:#{Lab::LAN_PORT}/trade" } + ["https://#{Lab::TLS.host_name}.local:#{Lab::LAN_PORT}/trade"]),
                       'fingerprint' => lan[:cert] && Lab::TLS.fingerprint(lan[:cert]),
                       'ca_fingerprint' => lan[:cert] && Lab::TLS.fingerprint(Lab::TLS.ensure_ca[0]), 'sessions' => app.auth.sessions })
    when ['POST', '/api/auth/password']
      mac_only.call(req)
      app.auth.set_password!(body['password'], body['confirm'])
      json.call(res, ok: true)
    when ['POST', '/api/auth/lan']
      mac_only.call(req)
      if body['enable']
        raise Lab.t('Сначала задайте пароль') unless app.auth.password_set?
        lan[:start].call
      else
        lan[:stop].call
      end
      app.store.update_config('lan_access' => body['enable'] ? true : false)
      json.call(res, ok: true)
    when ['POST', '/api/auth/revoke']
      mac_only.call(req)
      app.auth.revoke_all!
      json.call(res, ok: true)
    when ['GET', '/api/settings'] then json.call(res, app.settings_payload)
    when ['POST', '/api/settings']
      app.save_settings(body)
      json.call(res, ok: true)
    when ['POST', '/api/reset']
      app.store.reset_account!
      Lab::Log.info(Lab.t('Виртуальный счёт сброшен пользователем'))
      json.call(res, ok: true)
    when ['POST', '/api/refresh']
      app.wake!
      json.call(res, ok: true)
    when ['GET', '/api/stats']
      json.call(res, app.store.read do |s|
        { 'trades' => s['trades'].map { |t| [t['closed_at'], t['pnl_eur'], t['ticker'], t['net_return_pct']] },
          'account_started' => s['account_started'], 'start_capital' => app.store.config['start_capital_eur'],
          'target' => app.store.config['monthly_target_eur'], 'stretch' => app.store.config['monthly_stretch_eur'] }
      end)
    when ['GET', '/api/notify'] then json.call(res, app.notify_payload)
    when ['POST', '/api/notify/test'] then json.call(res, app.notify_test(body))
    when ['POST', '/api/notify/telegram-chat'] then json.call(res, app.telegram_chat)
    when ['GET', '/api/market'] then json.call(res, app.market_payload)
    when ['GET', '/api/market/ticker'] then json.call(res, app.ticker_payload(req.query['t']))
    when ['POST', '/api/market/watch']
      app.watch(body)
      json.call(res, ok: true)
    when ['GET', '/api/finance'] then json.call(res, app.finance_payload(req.query['month']))
    when ['GET', '/api/finance/transactions'] then json.call(res, app.transactions_payload(req.query))
    when ['POST', '/api/finance/category']
      app.set_category(body)
      json.call(res, ok: true)
    when ['POST', '/api/finance/budget']
      app.set_budget(body)
      json.call(res, ok: true)
    when ['POST', '/api/finance/account']
      app.update_account(body)
      json.call(res, ok: true)
    when ['POST', '/api/finance/import/preview'] then json.call(res, app.import_preview(body))
    when ['POST', '/api/finance/import/commit'] then json.call(res, app.import_commit(body))
    when ['POST', '/api/finance/ask'] then json.call(res, app.ask(body))
    when ['POST', '/api/finance/categorize'] then json.call(res, app.categorize_now)
    else json.call(res, { error: 'Not found' }, 404)
    end
  rescue StandardError => e
    json.call(res, { error: e.message }, 400)
  end
end

# ---------------------------------------------------------------- access control
# This Mac: no login. Any other device: valid session cookie, otherwise the login page (or 401 for the API).
PUBLIC_PATHS = ['/login', '/i18n.js', '/api/login', '/api/auth/state', '/w1sslock-ca.crt'].freeze
guard = lambda do |req, res|
  res['X-Frame-Options'] = 'DENY'
  res['X-Content-Type-Options'] = 'nosniff'
  res['Referrer-Policy'] = 'no-referrer'
  next true if local_req.call(req) || PUBLIC_PATHS.include?(req.path)
  next true if app.auth.valid?(req.cookies.find { |c| c.name == Lab::Auth::COOKIE }&.value)
  if req.path.start_with?('/api')
    json.call(res, { error: Lab.t('Нужно войти'), login: true }, 401)
  else
    res.status = 303
    res['Location'] = "/login?next=#{URI.encode_www_form_component(req.path)}"
  end
  false
end
mount = lambda do |s|
  s.mount_proc('/') { |req, res| static_proc.call(req, res) if guard.call(req, res) }
  s.mount_proc('/api') { |req, res| api_proc.call(req, res) if guard.call(req, res) }
end
mount.call(server)

lan[:start] = lambda do
  next if lan[:server]
  cert, key = Lab::TLS.ensure_cert
  s = WEBrick::HTTPServer.new(Port: Lab::LAN_PORT, BindAddress: '0.0.0.0', AccessLog: [],
                              Logger: WEBrick::Log.new($stderr, WEBrick::Log::FATAL), # rejected certificates are normal on first visit
                              SSLEnable: true, SSLCertificate: cert, SSLPrivateKey: key)
  mount.call(s)
  lan.merge!(server: s, cert: cert, error: nil)
  Thread.new { s.start }
  Lab::Log.info(Lab.t('Доступ из домашней сети включён: {u}', u: Lab::TLS.local_ips.map { |ip| "https://#{ip}:#{Lab::LAN_PORT}" }.join(', ')))
rescue StandardError => e
  lan[:error] = e.message
  raise
end
lan[:stop] = lambda do
  s = lan.delete(:server)
  next unless s
  s.shutdown
  Lab::Log.info(Lab.t('Доступ из домашней сети выключен'))
end
if app.store.config['lan_access'] && app.auth.password_set?
  begin
    lan[:start].call
  rescue StandardError => e
    Lab::Log.info(Lab.t('Ошибка цикла: {e}', e: e.message))
  end
end

# Locks can't be taken inside a signal handler, so save from a regular thread.
shutdown = proc do
  Thread.new do
    app.store.save_if_dirty
    lan[:server]&.shutdown
    server.shutdown
  end
end
trap('INT', &shutdown)
trap('TERM', &shutdown)
Lab::Log.info(Lab.t('W1ssLock запущен → {url}  (только виртуальные деньги)', url: "http://localhost:#{Lab::PORT}"))
server.start
