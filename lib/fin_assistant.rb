require_relative 'llm'
require_relative 'finance'
# Claude-powered helpers for personal accounting:
#  - sorts transactions that the MCC/keyword rules could not categorize
#  - answers questions about your money in plain language
# Only merchant descriptions, amounts, dates and categories are sent - never card numbers, IBANs or tokens.
module Lab
  class FinanceAssistant
    BATCH = 60

    def initialize(store, rates)
      @store = store
      @rates = rates
    end

    # Background job: categorize up to BATCH "Другое" transactions per run (grouped by merchant).
    def categorize_pending
      return 0 unless LLM.available?(@store)
      pending = @store.read do |s|
        s['finance']['transactions'].select { |t| t['category'] == 'Другое' && t['category_source'] != 'claude-tried' }
      end
      return 0 if pending.empty?
      groups = pending.group_by { |t| Finance.norm_desc(t['description']) }.first(LLM.local?(@store) ? 25 : BATCH)
      items = groups.map do |key, ts|
        t = ts.first
        { 'key' => key, 'description' => t['description'], 'comment' => t['comment'].to_s[0, 80],
          'amount' => t['amount'], 'currency' => t['currency'], 'mcc' => t['mcc'] }
      end
      schema = {
        'type' => 'object',
        'properties' => { 'items' => { 'type' => 'array', 'items' => {
          'type' => 'object',
          'properties' => { 'key' => { 'type' => 'string' },
                            'category' => { 'type' => 'string', 'enum' => Finance::CATEGORIES } },
          'required' => %w[key category], 'additionalProperties' => false
        } } },
        'required' => ['items'], 'additionalProperties' => false
      }
      text = LLM.ask(@store, effort: 'low', schema: schema,
                                system: 'You categorize Ukrainian personal bank transactions (monobank, Sense Bank). ' \
                                        'Descriptions are usually Ukrainian merchant names. Pick the single best category ' \
                                        "from the allowed list. Use 'Між своими'-style own transfers -> 'Между своими счетами', " \
                                        "salary/incoming payments -> 'Доход', person-to-person transfers -> 'Переводы людям', " \
                                        "and 'Другое' only if truly unclear.",
                                user: JSON.generate(items))
      result = JSON.parse(text)['items'].map { |i| [i['key'], i['category']] }.to_h
      changed = 0
      @store.with do |s|
        s['finance']['transactions'].each do |t|
          next unless t['category'] == 'Другое' && t['category_source'] != 'claude-tried'
          key = Finance.norm_desc(t['description'])
          next unless groups.any? { |k, _| k == key }
          cat = result[key]
          if cat && cat != 'Другое' && Finance::CATEGORIES.include?(cat)
            t['category'] = cat
            t['category_source'] = 'claude'
            changed += 1
          else
            t['category_source'] = 'claude-tried'
          end
        end
      end
      Log.info(Lab.t('Claude разнёс по категориям {n} операций', n: changed)) if changed > 0
      changed
    rescue StandardError => e
      @store.status('claude', 'error' => e.message)
      0
    end

    # Answer a free-form question using aggregated data (plus recent transactions for detail).
    def answer(question)
      rates = @rates.get
      context = @store.read do |s|
        fin = s['finance']
        month = Time.now.strftime('%Y-%m')
        summary = Finance.summary(fin, rates, month)
        by_cat_month = Hash.new { |h, k| h[k] = Hash.new(0.0) }
        fin['transactions'].each do |t|
          next unless Finance.spending?(t)
          by_cat_month[Finance.month_of(t)][t['category']] -= Finance.to_uah(t['amount'], t['currency'], rates)
        end
        {
          'today' => Time.now.strftime('%Y-%m-%d'), 'base_currency' => 'UAH',
          'nbu_rates' => rates.slice('USD', 'EUR', 'PLN'),
          'accounts' => fin['accounts'].map { |a| a.slice('name', 'kind', 'currency', 'balance', 'goal') },
          'monthly_totals' => summary['months'],
          'spending_by_month_and_category' => by_cat_month.sort.last(12).map { |m, c| [m, c.transform_values { |v| v.round(0) }] }.to_h,
          'budgets_this_month' => summary['budgets'],
          'subscriptions' => Finance.subscriptions(fin, rates).first(30),
          'recent_transactions' => fin['transactions'].first(LLM.local?(@store) ? 120 : 400).map do |t|
            [Time.at(t['time']).getlocal.strftime('%Y-%m-%d'), t['amount'], t['currency'], t['description'].to_s[0, 50], t['category']]
          end,
          'investments' => s['holdings'].map { |h| h.slice('ticker', 'qty', 'buy_price') }
        }
      end
      LLM.ask(@store, effort: 'medium', max_tokens: 8000,
                         system: 'You are a careful personal accounting assistant. Answer in the language of the question ' \
                                 '(usually Russian or Ukrainian), concisely, with concrete numbers from the data. Amounts are ' \
                                 'in UAH unless stated. Negative transaction amounts are expenses. "Между своими счетами" ' \
                                 'are transfers between own accounts and are not spending. If the data cannot answer the ' \
                                 'question, say what is missing. Do not give investment advice; you may explain spending ' \
                                 'patterns and point out where money goes.',
                         user: "Data:\n#{JSON.generate(context)}\n\nQuestion: #{question}")
    end
  end
end
