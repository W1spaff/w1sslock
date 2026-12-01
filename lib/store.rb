# Persistent state (data/state.json) and settings (data/config.json).
module Lab
  DEFAULT_CONFIG = {
    'finnhub_key' => '',
    'auth_hash' => '',                # password hash for devices on the home network (never the password itself)
    'lan_access' => false,            # HTTPS access from the home network, only with a password
    'twelvedata_key' => '', # optional, free: spot gold, silver and currency pairs for the /trade terminal
    'anthropic_key' => '',
    'ai_engine' => 'local',           # local (free, Ollama on this Mac) | claude (paid API) | rules
    'local_model' => 'qwen2.5:7b',
    'ai_min_battery' => 30,         # on battery below this % the local model pauses (rules are used)
    'claude_model' => 'claude-opus-5-5',
    'demo_prices' => false,         # synthetic prices for testing without a Finnhub key
    'start_capital_eur' => 10_000,
    'monthly_target_eur' => 200,
    'monthly_stretch_eur' => 400,
    'position_size_eur' => 1000,    # base size of one virtual trade
    'max_open_positions' => 8,
    'hold_minutes' => 15,
    'take_profit_pct' => 1.5,
    'stop_loss_pct' => 1.0,
    'fee_pct_per_side' => 0.10,     # broker fee + spread, charged on entry and on exit
    'min_confidence' => 0.6,
    'learning_mode' => true,        # paper only: also trade single-source news (half size), up to 40 trades/day, 15 positions
    'max_signal_age_min' => 45,     # a story older than this is "already priced in"
    'max_premove_pct' => 1.5,       # skip if the price already moved this much today in the signal's direction
    'daily_loss_limit_eur' => 100,  # stop opening trades for the day after this loss
    'max_trades_per_day' => 20,
    'event_pause_min' => 15,        # no new trades this close to a high-impact USD/EUR release
    'notify_econ' => true,          # alert 15 min before high-impact releases
    'corroboration_window_min' => 120,
    'min_independent_sources' => 2,
    'max_claude_calls_per_hour' => 20,
    'monobank_token' => '',
    'broker_url_template' => '',    # e.g. a broker's instrument page with {ticker}, opened from the Market tab
    'finance_backfill_months' => 12,
    # phone alerts
    'notify_telegram_token' => '',
    'notify_telegram_chat' => '',
    'notify_imessage_to' => '',          # your phone number or Apple ID email
    'notify_whatsapp_phone' => '',
    'notify_whatsapp_key' => '',
    'notify_news' => true,
    'notify_news_min_importance' => 4,   # 1..5: sent at once
    'notify_digest_min_importance' => 3, # 1..5: below "at once" but at least this -> morning/evening digest
    'notify_trades' => true,
    'notify_trade_min_eur' => 0,         # trades smaller than this are not reported at all
    'notify_trade_instant_eur' => 25,    # |profit/loss| at least this -> sent at once, smaller -> digest
    'notify_morning' => true,
    'notify_morning_hour' => 8,          # morning digest, local time
    'notify_daily' => true,              # evening digest with the day's result
    'notify_daily_hour' => 23,           # local time, after the US close
    'notify_weekly' => true,
    'notify_quiet_from' => -1,           # hour, -1 = off
    'notify_quiet_to' => -1,
    'notify_max_per_hour' => 10,
    'language' => 'ru'                  # ru or en: alerts, server messages and Claude texts
  }.freeze
  SECRET_KEYS = %w[finnhub_key anthropic_key monobank_token notify_telegram_token notify_whatsapp_key twelvedata_key].freeze

  class Store
    attr_reader :lock

    def initialize
      Dir.mkdir(DATA_DIR) unless Dir.exist?(DATA_DIR)
      @state_path = File.join(DATA_DIR, 'state.json')
      @config_path = File.join(DATA_DIR, 'config.json')
      @lock = Monitor.new
      @config = DEFAULT_CONFIG.merge(load_json(@config_path) || {})
      Lab.language = @config['language']
      @state = fresh_state.merge(load_json(@state_path) || {})
      @state['finance'] = fresh_finance.merge(@state['finance'] || {})
      @dirty = false
    end

    def fresh_state
      {
        'news' => [], 'stories' => {}, 'positions' => [], 'trades' => [], 'rules' => {},
        'holdings' => [], 'benchmark' => nil, 'equity_log' => [], 'account_started' => Lab.iso,
        'claude_usage' => { 'calls' => 0, 'input_tokens' => 0, 'output_tokens' => 0, 'cost_usd' => 0.0,
                            'recent_calls' => [] },
        'status' => {},
        'watchlist' => %w[SPY QQQ GLD XLE ITA],
        'notify' => {},
        'finance' => fresh_finance
      }
    end

    def fresh_finance
      { 'accounts' => [], 'transactions' => [], 'rules' => {}, 'budgets' => {}, 'mono' => {}, 'import_mappings' => {} }
    end

    def config
      @lock.synchronize { @config.dup }
    end

    def update_config(changes)
      @lock.synchronize do
        changes.each do |k, v|
          next unless DEFAULT_CONFIG.key?(k)
          default = DEFAULT_CONFIG[k]
          @config[k] = case default
                       when Integer then v.to_i
                       when Float then v.to_f
                       when true, false then v == true || v.to_s == 'true'
                       else v.to_s.strip
                       end
        end
        File.write(@config_path, JSON.pretty_generate(@config))
        File.chmod(0o600, @config_path)
        Lab.language = @config['language']
      end
    end

    # Block receives the mutable state hash. Mark dirty so the saver thread persists it.
    def with
      @lock.synchronize do
        r = yield @state
        @dirty = true
        r
      end
    end

    def read
      @lock.synchronize { yield @state }
    end

    def status(key, value)
      with { |s| s['status'][key] = value.merge('at' => Lab.iso) }
    end

    def save_if_dirty
      json = @lock.synchronize do
        return unless @dirty
        @dirty = false
        JSON.generate(@state)
      end
      tmp = "#{@state_path}.tmp"
      File.write(tmp, json)
      File.rename(tmp, @state_path)
    end

    def reset_account!
      with do |s|
        keep = { 'news' => s['news'], 'stories' => s['stories'], 'holdings' => s['holdings'],
                 'claude_usage' => s['claude_usage'], 'finance' => s['finance'], 'watchlist' => s['watchlist'],
                 'notify' => s['notify'], 'mt' => s['mt'],
                 'strategies' => s['strategies'], 'manual_assets' => s['manual_assets'], 'research' => s['research'] } # the manual demo terminal has its own reset
        s.replace(fresh_state.merge(keep))
      end
    end

    private

    def load_json(path)
      File.exist?(path) ? JSON.parse(File.read(path)) : nil
    rescue JSON::ParserError
      nil
    end
  end
end
