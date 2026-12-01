# monobank official personal API (read-only). Docs: https://api.monobank.ua/docs/
# Limits: each endpoint at most once per 60 s; one statement request covers at most 31 days + 1 hour.
# We make at most one request per 61 s in total, so a 12-month history loads in roughly N_accounts x 12 minutes.
module Lab
  class Monobank
    API = 'https://api.monobank.ua'
    WINDOW = 31 * 86_400
    MIN_GAP = 61

    def initialize(store)
      @store = store
      @last_call = Time.at(0)
    end

    def configured?
      !@store.config['monobank_token'].to_s.empty?
    end

    # Called every ~20 s by the worker; performs at most one API request.
    def tick
      return unless configured?
      return if Time.now - @last_call < MIN_GAP
      st = @store.read { |s| s['finance']['mono'] ||= {} ; s['finance']['mono'].dup }
      if st['accounts_at'].nil? || Lab.minutes_since(st['accounts_at']) > 30
        fetch_client_info
      else
        job = next_statement_job
        fetch_statement(*job) if job
      end
    end

    def reset!
      @store.with { |s| s['finance']['mono'] = {} }
    end

    private

    def call(path)
      @last_call = Time.now
      code, body = Http.request(:get, API + path, headers: { 'X-Token' => @store.config['monobank_token'] })
      data = JSON.parse(body) rescue nil
      case code
      when 200 then data
      when 401, 403
        @store.status('monobank', 'error' => Lab.t('monobank отклонил токен. Создайте новый на api.monobank.ua'))
        nil
      when 429
        @store.status('monobank', 'error' => Lab.t('monobank: слишком частые запросы, подождём'))
        nil
      else
        msg = data.is_a?(Hash) ? data['errorDescription'] : nil
        @store.status('monobank', 'error' => "monobank: #{msg || "HTTP #{code}"}")
        nil
      end
    rescue StandardError => e
      @store.status('monobank', 'error' => "monobank: #{e.message}")
      nil
    end

    def fetch_client_info
      d = call('/personal/client-info')
      return unless d.is_a?(Hash)
      accounts = Array(d['accounts']).map do |a|
        cur = Finance::CURRENCY[a['currencyCode'].to_i] || a['currencyCode'].to_s
        { 'id' => "mono:#{a['id']}", 'api_id' => a['id'], 'bank' => 'monobank', 'kind' => 'card',
          'name' => "monobank #{type_ru(a['type'])} #{cur}#{a['maskedPan'] && a['maskedPan'][0] ? ' ' + a['maskedPan'][0][-4..-1] : ''}",
          'currency' => cur, 'balance' => a['balance'].to_i / 100.0,
          'credit_limit' => a['creditLimit'].to_i / 100.0, 'synced' => true }
      end
      jars = Array(d['jars']).map do |j|
        cur = Finance::CURRENCY[j['currencyCode'].to_i] || j['currencyCode'].to_s
        { 'id' => "mono:#{j['id']}", 'api_id' => j['id'], 'bank' => 'monobank', 'kind' => 'jar',
          'name' => Lab.t('Банка «{t}»', t: j['title']), 'currency' => cur, 'balance' => j['balance'].to_i / 100.0,
          'goal' => j['goal'] ? j['goal'].to_i / 100.0 : nil, 'synced' => false }
      end
      @store.with do |s|
        fin = s['finance']
        others = fin['accounts'].reject { |a| a['bank'] == 'monobank' }
        fin['accounts'] = others + accounts + jars
        fin['mono']['accounts_at'] = Lab.iso
        fin['mono']['client_name'] = d['name']
      end
      @store.status('monobank', 'ok' => true)
      Log.info(Lab.t('monobank: {a} счетов, {j} банок обновлено', a: accounts.size, j: jars.size))
    end

    def type_ru(t)
      { 'black' => 'чёрная', 'white' => 'белая', 'platinum' => 'platinum', 'iron' => 'iron', 'fop' => 'ФОП',
        'yellow' => 'жёлтая', 'eAid' => 'еПідтримка' }.transform_values { |v| Lab.t(v) }[t] || t.to_s
    end

    # Backfill each card account month by month, then keep it current.
    def next_statement_job
      cfg = @store.config
      @store.read do |s|
        mono = s['finance']['mono']
        accounts = s['finance']['accounts'].select { |a| a['bank'] == 'monobank' && a['synced'] }
        start = Time.now.to_i - cfg['finance_backfill_months'] * 30 * 86_400
        cursors = mono['cursors'] ||= {}
        # 1) history not loaded yet: oldest gap first
        acc = accounts.find { |a| cursors[a['id']].nil? || cursors[a['id']]['back'] > start }
        if acc
          c = cursors[acc['id']] || { 'back' => Time.now.to_i, 'fwd' => Time.now.to_i - 60 }
          to = c['back']
          from = [to - WINDOW + 3600, start].max
          return [acc, from, to, :back] if from < to
        end
        # 2) keep each account fresh, at most every 5 minutes, least recently synced first
        acc = accounts.min_by { |a| cursors.dig(a['id'], 'fwd_at') || '' }
        return nil unless acc && cursors[acc['id']]
        return nil if cursors[acc['id']]['fwd_at'] && Lab.minutes_since(cursors[acc['id']]['fwd_at']) < 5
        [acc, cursors[acc['id']]['fwd'] - 3600, Time.now.to_i, :fwd]
      end
    end

    def fetch_statement(acc, from, to, dir)
      items = call("/personal/statement/#{acc['api_id']}/#{from}/#{to}")
      return unless items.is_a?(Array)
      txs = items.map { |i| convert(i, acc) }
      added = 0
      @store.with do |s|
        fin = s['finance']
        added = Finance.add_transactions(fin, txs)
        c = (fin['mono']['cursors'][acc['id']] ||= { 'back' => to, 'fwd' => to })
        # If the API returned a full page (500), continue from the oldest item we got
        if dir == :back
          c['back'] = items.size >= 500 ? items.map { |i| i['time'] }.min : from
        else
          c['fwd'] = to
          c['fwd_at'] = Lab.iso
        end
      end
      @store.status('monobank', 'ok' => true)
      Log.info(Lab.t('monobank: {acc} {from}–{to}: +{n} операций', acc: acc['name'], from: Time.at(from).strftime('%d.%m.%Y'), to: Time.at(to).strftime('%d.%m.%Y'), n: added)) if added > 0
    end

    def convert(i, acc)
      {
        'id' => "mono:#{i['id']}", 'account' => acc['id'], 'bank' => 'monobank', 'time' => i['time'].to_i,
        'amount' => i['amount'].to_i / 100.0, 'currency' => acc['currency'],
        'operation_amount' => i['operationAmount'].to_i / 100.0, 'description' => i['description'].to_s,
        'comment' => i['comment'], 'counter_name' => i['counterName'], 'mcc' => i['mcc'],
        'cashback' => i['cashbackAmount'].to_i / 100.0, 'commission' => i['commissionRate'].to_i / 100.0,
        'balance' => i['balance'] ? i['balance'].to_i / 100.0 : nil, 'hold' => i['hold'] ? true : false
      }
    end
  end

  module Finance
    # Insert or update (a held transaction can later settle). Returns number of new transactions.
    def self.add_transactions(fin, txs)
      index = {}
      fin['transactions'].each_with_index { |t, i| index[t['id']] = i }
      added = 0
      txs.each do |t|
        if (i = index[t['id']])
          old = fin['transactions'][i]
          fin['transactions'][i] = old.merge(t.reject { |k, _| %w[category category_source note].include?(k) })
        else
          t['category'], t['category_source'] = categorize(t, fin['rules'])
          fin['transactions'] << t
          index[t['id']] = fin['transactions'].size - 1
          added += 1
        end
      end
      fin['transactions'].sort_by! { |t| -t['time'] }
      added
    end
  end
end
