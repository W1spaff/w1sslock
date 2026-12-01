# Phone alerts: important verified news, virtual trade results and daily/weekly/monthly summaries.
# Channels (any combination):
#   - Telegram bot (official Bot API, free)
#   - iMessage via the Messages app on this Mac (no third party involved)
#   - WhatsApp via CallMeBot (free third-party gateway for messages to your own number)
require 'open3'
require 'timeout'

module Lab
  class Notifier
    attr_writer :market, :terminal # for price alerts and calendar alerts (optional)

    def initialize(store, trader)
      @store = store
      @trader = trader
    end

    def channels(cfg = @store.config)
      ch = []
      ch << 'telegram' if !cfg['notify_telegram_token'].empty? && !cfg['notify_telegram_chat'].empty?
      ch << 'imessage' unless cfg['notify_imessage_to'].empty?
      ch << 'whatsapp' if !cfg['notify_whatsapp_phone'].empty? && !cfg['notify_whatsapp_key'].empty?
      ch
    end

    # Called by the worker every ~20 s.
    def tick
      cfg = @store.config
      return if channels(cfg).empty?
      @store.with { |s| s['notify'] ||= {} }
      retry_failed
      news_alerts(cfg)
      trade_alerts(cfg)
      user_alerts
      econ_alerts(cfg)
      summaries(cfg)
    end

    # ---------------------------------------------------------------- your own alerts
    # price: { 'type' => 'price', 'ticker' => 'AAPL', 'op' => 'above'|'below', 'value' => 250.0 } - fires once
    # keyword: { 'type' => 'keyword', 'words' => 'nvidia export' } - fires for every new event that has all words
    def user_alerts
      alerts = @store.read { |s| (s['alerts'] || []).select { |a| a['active'] }.map(&:dup) }
      return if alerts.empty?
      alerts.each do |a|
        case a['type']
        when 'price' then check_price_alert(a)
        when 'keyword' then check_keyword_alert(a)
        end
      end
    end

    def check_price_alert(a)
      return unless @market
      q = @market.quote(a['ticker'])
      return unless q && q['fresh']
      hit = a['op'] == 'above' ? q['price'] >= a['value'].to_f : q['price'] <= a['value'].to_f
      return unless hit
      @store.with do |s|
        x = (s['alerts'] || []).find { |y| y['id'] == a['id'] }
        x['active'] = false if x
        x['fired_at'] = Lab.iso if x
      end
      word = a['op'] == 'above' ? Lab.t('выше') : Lab.t('ниже')
      text = "🔔 #{Lab.t('{t}: цена {p} $ — {w} {v} $', t: a['ticker'], p: q['price'].round(2), w: word, v: a['value'])}" +
             (a['note'].to_s.empty? ? '' : "\n#{a['note']}")
      deliver(text, 'alert')
    end

    def check_keyword_alert(a)
      words = a['words'].to_s.downcase.split(/\s+/).reject(&:empty?)
      return if words.empty?
      hits = @store.read do |s|
        seen = (s['notify']['kw_seen'] ||= {})[a['id']] || []
        s['stories'].values.select do |st|
          next false if seen.include?(st['key']) || Lab.minutes_since(st['first_seen']) > 180
          text = [st['headline'], st['summary_ru'], st['summary_en'], st['title_ru'], st['title_en'], st['description']].compact.join(' ').downcase
          words.all? { |w| text.include?(w) }
        end.map(&:dup)
      end
      return if hits.empty?
      @store.with do |s|
        k = (s['notify']['kw_seen'] ||= {})
        k[a['id']] = ((k[a['id']] || []) + hits.map { |st| st['key'] }).last(300)
      end
      hits.first(5).each do |st|
        text = "🔎 #{Lab.t('Слово «{w}» в новостях', w: a['words'])}\n#{story_summary(st)}\n" \
               "#{Array(st['sources']).first(3).join(', ')} · #{Lab.t(st['status_ru'].to_s)}\n#{st['url']}"
        allowed_now?(@store.config) ? deliver(text.strip, 'alert') : queue('news', "• #{story_summary(st)}", 4)
      end
    end

    # 15 minutes before high-impact releases for USD/EUR (they move markets in seconds)
    def econ_alerts(cfg)
      return unless cfg['notify_econ'] && @terminal
      @terminal.economic.each do |e|
        next unless e['impact'] == 'high' && %w[USD EUR].include?(e['country'])
        mins = (Lab.parse_time(e['time']) - Lab.now) / 60.0
        next unless mins.between?(0, 16)
        key = "#{e['time']}|#{e['title']}"
        next if @store.read { |s| (s['notify']['econ_done'] || []).include?(key) }
        @store.with { |s| s['notify']['econ_done'] = ((s['notify']['econ_done'] || []) + [key]).last(200) }
        text = "📅 #{Lab.t('Через {m} мин: {t} ({c})', m: mins.round, t: e['title'], c: e['country'])}\n" \
               "#{Lab.t('Прогноз: {f} · Было: {p}', f: e['forecast'].empty? ? '—' : e['forecast'], p: e['previous'].empty? ? '—' : e['previous'])}\n" \
               "#{Lab.t('Новые сделки приостановлены на ±{n} мин.', n: cfg['event_pause_min'])}"
        deliver(text, 'econ') if allowed_now?(cfg)
      end
    end

    RETRY_MINUTES = [2, 5, 10, 20].freeze

    # Sends to the given channel (or all) right away; returns { channel => 'ok' | error }.
    # Channels that fail (e.g. no network right after the Mac wakes up) are retried later.
    def deliver(text, kind, only: nil, attempt: 0)
      cfg = @store.config
      results = {}
      (only ? [only] : channels(cfg)).each do |ch|
        results[ch] = begin
          send("send_#{ch}", text, cfg)
        rescue StandardError => e
          e.message
        end
      end
      failed = results.reject { |_, r| r == 'ok' }.keys
      @store.with do |s|
        n = (s['notify'] ||= {})
        (n['log'] ||= []).unshift('at' => Lab.iso, 'kind' => kind, 'text' => text, 'results' => results,
                                  'attempt' => attempt + 1)
        n['log'] = n['log'].first(100)
        n['sent_times'] = ((n['sent_times'] || []) + [Lab.iso]).select { |t| Lab.minutes_since(t) < 60 }
        if !failed.empty? && kind != 'test' && attempt < RETRY_MINUTES.size
          (n['retry'] ||= []) << { 'text' => text, 'kind' => kind, 'channels' => failed, 'attempt' => attempt + 1,
                                   'due' => Lab.iso(Lab.now + RETRY_MINUTES[attempt] * 60) }
        end
      end
      Log.info(Lab.t('Уведомление ({kind}): {res}', kind: kind, res: results.map { |k, v| "#{k} #{v == 'ok' ? '✓' : v}" }.join(', ')))
      results
    end

    def retry_failed
      due = @store.with do |s|
        list = s['notify']['retry'] || []
        ready, later = list.partition { |r| Lab.parse_time(r['due']) <= Lab.now }
        s['notify']['retry'] = later
        ready
      end
      due.each do |r|
        r['channels'].each { |ch| deliver(r['text'], r['kind'], only: ch, attempt: r['attempt']) if channels.include?(ch) }
      end
    end

    # Finds the chat id after the user has written /start to their bot.
    def telegram_chat_id
      token = @store.config['notify_telegram_token']
      raise Lab.t('Сначала вставьте токен бота') if token.empty?
      code, d = Http.get_json("https://api.telegram.org/bot#{token}/getUpdates")
      if code == 409 # the bot has a webhook: another service already receives its messages
        raise Lab.t('Этот бот уже подключён к другому сервису (вебхук), поэтому найти чат через него нельзя. Создайте для W1ssLock отдельного бота в @BotFather или впишите ID чата вручную — свой ID покажет бот @userinfobot.')
      end
      raise Lab.t('Telegram отклонил токен') unless code == 200 && d.is_a?(Hash) && d['ok']
      msg = Array(d['result']).reverse.map { |u| u['message'] || u['edited_message'] }.compact.first
      raise Lab.t('Напишите вашему боту в Telegram любое сообщение (например /start) и нажмите ещё раз') unless msg
      { 'chat_id' => msg['chat']['id'].to_s, 'name' => [msg['chat']['first_name'], msg['chat']['last_name']].compact.join(' ') }
    end

    private

    # ---------------------------------------------------------------- channels
    def send_telegram(text, cfg)
      code, body = Http.request(:post, "https://api.telegram.org/bot#{cfg['notify_telegram_token']}/sendMessage",
                                headers: { 'Content-Type' => 'application/json' },
                                body: JSON.generate('chat_id' => cfg['notify_telegram_chat'], 'text' => text,
                                                    'disable_web_page_preview' => true))
      return 'ok' if code == 200
      (JSON.parse(body)['description'] rescue nil) || "HTTP #{code}"
    end

    def send_whatsapp(text, cfg)
      q = URI.encode_www_form('phone' => cfg['notify_whatsapp_phone'], 'text' => text, 'apikey' => cfg['notify_whatsapp_key'])
      code, body = Http.request(:get, "https://api.callmebot.com/whatsapp.php?#{q}")
      code == 200 && body !~ /error|invalid|not allowed/i ? 'ok' : "CallMeBot: #{Text.clean(body)[0, 120]}"
    end

    IMESSAGE_SCRIPT = <<~APPLESCRIPT.freeze
      on run argv
        tell application "Messages"
          set svc to 1st account whose service type = iMessage
          send (item 2 of argv) to participant (item 1 of argv) of svc
        end tell
      end run
    APPLESCRIPT

    def send_imessage(text, cfg)
      Open3.popen3('osascript', '-e', IMESSAGE_SCRIPT, cfg['notify_imessage_to'], text) do |stdin, _out, err, th|
        stdin.close
        # Wait up to 30 s without killing threads mid-read (that leaves noisy errors in the log).
        unless th.join(30)
          Process.kill('TERM', th.pid) rescue nil
          return Lab.t('iMessage: нет ответа от «Сообщений» (проверьте, что приложение настроено и разрешение выдано)')
        end
        return 'ok' if th.value.success?
        msg = err.read.to_s.strip
        msg = Lab.t('macOS не разрешил управлять «Сообщениями»: Системные настройки → Конфиденциальность → Автоматизация') if msg =~ /-1743|not allowed/i
        "iMessage: #{msg[0, 160]}"
      end
    end

    # ---------------------------------------------------------------- what to send
    def allowed_now?(cfg)
      from, to = cfg['notify_quiet_from'], cfg['notify_quiet_to']
      if from >= 0 && to >= 0 && from != to
        h = Time.now.hour
        quiet = from < to ? (h >= from && h < to) : (h >= from || h < to)
        return false if quiet
      end
      sent = @store.read { |s| (s['notify']['sent_times'] || []).count { |t| Lab.minutes_since(t) < 60 } }
      sent < cfg['notify_max_per_hour']
    end

    # Important news goes out at once; less important verified news waits for the morning/evening digest.
    def news_alerts(cfg)
      return unless cfg['notify_news']
      instant = cfg['notify_news_min_importance']
      digest_min = [cfg['notify_digest_min_importance'], instant].min
      stories = @store.read do |s|
        done = s['notify']['stories'] || []
        s['stories'].values.select do |st|
          st['verified_at'] && Lab.minutes_since(st['verified_at']) < 180 && !done.include?(st['key']) &&
            st['importance'].to_i >= digest_min
        end.map(&:dup)
      end
      stories.each do |st|
        sig = Array(st['signals']).sort_by { |g| -g['confidence'] }.first(4)
          .map { |g| "#{g['ticker']} #{Lab.t(g['direction'] == 'long' ? '▲ рост' : '▼ падение')} #{(g['confidence'] * 100).round}%" }
        if st['importance'].to_i >= instant && allowed_now?(cfg)
          text = "#{st['importance'].to_i >= 5 ? '🚨' : '⚠️'} #{Lab.t('Важная новость ({i}/5)', i: st['importance'])}\n" \
                 "#{story_summary(st)}\n\n" \
                 "#{Lab.t('Проверка: {s} — {src}', s: Lab.t(st['status_ru'].to_s), src: Array(st['sources']).join(', '))}\n" \
                 "#{sig.empty? ? Lab.t('Торгового сигнала нет.') : Lab.t('Сигнал: {s}', s: sig.join(', '))}\n" \
                 "#{st['url']}"
          deliver(text.strip, 'news')
        else
          line = "• #{story_summary(st)} (#{Array(st['sources']).first(2).join(', ')}" \
                 "#{sig.empty? ? '' : '; ' + sig.first(2).join(', ')})"
          queue('news', line, st['importance'].to_i)
        end
        @store.with { |s| (s['notify']['stories'] ||= []) << st['key']; s['notify']['stories'] = s['notify']['stories'].last(500) }
      end
    end

    # Summary in the app's language; the original headline when there is no translation.
    def story_summary(st)
      (Lab.language == 'en' ? st['summary_en'] : st['summary_ru']) || st['summary_orig'] || st['headline']
    end

    def queue(type, line, importance = 0)
      @store.with do |s|
        q = (s['notify']['pending'] ||= [])
        q << { 'type' => type, 'line' => line, 'importance' => importance, 'at' => Lab.iso }
        s['notify']['pending'] = q.last(100)
      end
    end

    def trade_alerts(cfg)
      return unless cfg['notify_trades']
      # Remember which trades were already handled by id (two trades can close in the same second).
      key = ->(t) { t['id'] || "#{t['closed_at']}|#{t['ticker']}|#{t['pnl_eur']}" }
      seen = @store.read { |s| s['notify']['trades_seen'] }
      if seen.nil? # first run: don't send old trades
        @store.with { |s| s['notify']['trades_seen'] = s['trades'].map(&key).last(2000) }
        return
      end
      fresh = @store.read { |s| s['trades'].reject { |t| seen.include?(key.call(t)) }.map(&:dup) }
      return if fresh.empty?
      @store.with { |s| s['notify']['trades_seen'] = (s['notify']['trades_seen'] + fresh.map(&key)).last(2000) }
      fresh = fresh.select { |t| t['pnl_eur'].abs >= cfg['notify_trade_min_eur'] }
      return if fresh.empty?
      line = lambda do |t|
        "#{t['pnl_eur'] >= 0 ? '✅' : '❌'} #{eur(t['pnl_eur'])} · #{t['ticker']} #{Lab.t(t['direction'] == 'long' ? 'рост' : 'падение')} · " \
          "#{Lab.t(t['exit_reason'].to_s)} (#{Lab.t('{m} мин', m: t['minutes_held'].round)})\n   #{t['headline'].to_s[0, 90]}"
      end
      # Big wins/losses go out at once; the rest waits for the digest.
      big, small = fresh.partition { |t| t['pnl_eur'].abs >= cfg['notify_trade_instant_eur'] }
      if !big.empty? && allowed_now?(cfg)
        today = day_stats(Time.now)
        text = "#{Lab.t('Виртуальные сделки закрыты:')}\n#{big.map(&line).join("\n")}\n\n" \
               "#{Lab.t('За сегодня: {pnl} ({n} сделок)', pnl: eur(today[:pnl]), n: today[:n])}"
        deliver(text, 'trades')
      else
        small += big
      end
      small.each { |t| queue('trade', line.call(t)) }
    end

    def summaries(cfg)
      now = Time.now
      n = @store.read { |s| s['notify'].dup }
      today = now.strftime('%Y-%m-%d')
      weekday = !now.saturday? && !now.sunday?
      pending = n['pending'] || []
      # Morning digest: what piled up overnight + yesterday's result
      if cfg['notify_morning'] && now.hour >= cfg['notify_morning_hour'] && now.hour < cfg['notify_daily_hour'] && n['morning'] != today
        @store.with { |s| s['notify']['morning'] = today }
        y = day_stats(now - 86_400)
        unless pending.empty? && y[:n].zero?
          head = [Lab.t('🌅 Утренняя сводка')]
          head << Lab.t('Вчера: {pnl} ({n} сделок)', pnl: eur(y[:pnl]), n: y[:n]) unless y[:n].zero?
          deliver((head + digest_sections(pending)).join("\n"), 'morning')
          clear_pending(pending)
        end
      end
      # Evening digest: result of the day + everything else that waited
      if cfg['notify_daily'] && now.hour >= cfg['notify_daily_hour'] && n['daily'] != today
        @store.with { |s| s['notify']['daily'] = today }
        if weekday || !pending.empty?
          parts = [daily_text(now)]
          sections = digest_sections(pending)
          parts << sections.join("\n") unless sections.empty?
          deliver(parts.join("\n\n"), 'daily')
          clear_pending(pending)
        end
      end
      week = now.strftime('%G-W%V')
      if cfg['notify_weekly'] && now.saturday? && now.hour >= 10 && n['weekly'] != week
        @store.with { |s| s['notify']['weekly'] = week }
        from = now - 6 * 86_400
        # A summary of a period without trades is just noise
        deliver(period_text(Lab.t('Итог недели'), from, now), 'weekly') unless trades_between(from, now).empty?
      end
      month = now.strftime('%Y-%m')
      if cfg['notify_weekly'] && now.day == 1 && now.hour >= 10 && n['monthly'] != month
        @store.with { |s| s['notify']['monthly'] = month }
        prev = Time.new(now.year, now.month, 1) - 86_400
        from = Time.new(prev.year, prev.month, 1)
        to = Time.new(now.year, now.month, 1) - 1
        deliver(period_text(Lab.t('Итог месяца ({m})', m: prev.strftime('%m.%Y')), from, to), 'monthly') unless trades_between(from, to).empty?
      end
    end

    def clear_pending(sent)
      ids = sent.map { |p| p['at'] + p['line'] }
      @store.with { |s| s['notify']['pending'] = (s['notify']['pending'] || []).reject { |p| ids.include?(p['at'] + p['line']) } }
    end

    def digest_sections(pending)
      out = []
      news = pending.select { |p| p['type'] == 'news' }.sort_by { |p| -p['importance'].to_i }
      trades = pending.select { |p| p['type'] == 'trade' }
      unless news.empty?
        out << "\n#{Lab.t('📰 Новости ({n}):', n: news.size)}"
        out.concat(news.first(10).map { |p| p['line'] })
        out << Lab.t('…и ещё {n}', n: news.size - 10) if news.size > 10
      end
      unless trades.empty?
        out << "\n#{Lab.t('💼 Сделки ({n}):', n: trades.size)}"
        out.concat(trades.first(10).map { |p| p['line'] })
        out << Lab.t('…и ещё {n}', n: trades.size - 10) if trades.size > 10
      end
      out
    end

    # ---------------------------------------------------------------- texts
    def eur(v)
      s = format('%s%.2f €', v.to_f >= 0 ? '+' : '−', v.to_f.abs)
      Lab.language == 'en' ? s : s.sub('.', ',')
    end

    def trades_between(from, to)
      @store.read { |s| s['trades'].select { |t| (tt = Lab.parse_time(t['closed_at'])) && tt >= from && tt <= to }.map(&:dup) }
    end

    def day_stats(day)
      start = Time.new(day.year, day.month, day.day)
      ts = trades_between(start, start + 86_399)
      { pnl: ts.sum { |t| t['pnl_eur'] }, n: ts.size, wins: ts.count { |t| t['pnl_eur'] > 0 }, trades: ts }
    end

    def daily_text(now)
      cfg = @store.config
      d = day_stats(now)
      week_start = Time.new(now.year, now.month, now.day) - ((now.wday + 6) % 7) * 86_400
      week = trades_between(week_start, now).sum { |t| t['pnl_eur'] }
      month = trades_between(Time.new(now.year, now.month, 1), now).sum { |t| t['pnl_eur'] }
      best = d[:trades].max_by { |t| t['pnl_eur'] }
      worst = d[:trades].min_by { |t| t['pnl_eur'] }
      bench = @trader.benchmark_equity
      eq = @trader.equity
      lines = [Lab.t('📊 Итог дня {d}: {pnl}', d: now.strftime('%d.%m.%Y'), pnl: eur(d[:pnl]))]
      lines << (d[:n].zero? ? Lab.t('Сделок не было.') : Lab.t('{n} сделок, прибыльных {w}%', n: d[:n], w: (d[:wins] * 100.0 / d[:n]).round))
      lines << Lab.t('Лучшая: {b} · худшая: {w}', b: "#{best['ticker']} #{eur(best['pnl_eur'])}", w: "#{worst['ticker']} #{eur(worst['pnl_eur'])}") if best && d[:n] > 1
      lines << Lab.t('Неделя: {w} · Месяц: {m} ({p}% цели {t} €)', w: eur(week), m: eur(month), p: (month / cfg['monthly_target_eur'] * 100).round, t: cfg['monthly_target_eur'])
      lines << Lab.t('Счёт: {eq} € ({pct}%)', eq: format('%.0f', eq), pct: format('%+.2f', (eq / cfg['start_capital_eur'] - 1) * 100)) +
               (bench ? Lab.t(' · S&P 500 за то же время: {pct}%', pct: format('%+.2f', (bench / cfg['start_capital_eur'] - 1) * 100)) : '')
      lines << Lab.t('Виртуальные деньги.')
      lines.join("\n")
    end

    def period_text(title, from, to)
      ts = trades_between(from, to)
      pnl = ts.sum { |t| t['pnl_eur'] }
      days = ts.group_by { |t| Lab.parse_time(t['closed_at']).getlocal.strftime('%d.%m') }.map { |k, v| [k, v.sum { |t| t['pnl_eur'] }] }
      best = days.max_by(&:last)
      lines = ["📈 #{title}: #{eur(pnl)}"]
      lines << (ts.empty? ? Lab.t('Сделок не было.') : Lab.t('{n} сделок, прибыльных {w}%', n: ts.size, w: (ts.count { |t| t['pnl_eur'] > 0 } * 100.0 / ts.size).round))
      lines << Lab.t('Лучший день: {d} {pnl}', d: best[0], pnl: eur(best[1])) if best
      lines << Lab.t('Подробности — вкладка «Статистика». Виртуальные деньги.')
      lines.join("\n")
    end
  end
end
