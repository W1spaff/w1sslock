# Personal accounting: categories, own-transfer detection, budgets, subscriptions, net worth.
# All money values are stored in major units (hryvnias, dollars), base currency UAH.
module Lab
  module Finance
    CURRENCY = { 980 => 'UAH', 840 => 'USD', 978 => 'EUR', 985 => 'PLN', 826 => 'GBP', 756 => 'CHF' }.freeze

    CATEGORIES = [
      'Продукты', 'Кафе и рестораны', 'Транспорт', 'Такси', 'Авто и топливо', 'Коммунальные услуги',
      'Связь и интернет', 'Подписки и цифровое', 'Здоровье и аптеки', 'Одежда и обувь', 'Электроника',
      'Дом и ремонт', 'Покупки и маркетплейсы', 'Доставка и почта', 'Развлечения и спорт', 'Путешествия',
      'Образование и книги', 'Красота', 'Наличные', 'Переводы людям', 'Донаты и благотворительность',
      'Налоги и госуслуги', 'Инвестиции', 'Комиссии банка', 'Другое',
      'Доход', 'Между своими счетами'
    ].freeze
    # Not counted as spending:
    NON_SPENDING = ['Доход', 'Между своими счетами'].freeze

    MCC = {}
    {
      'Продукты' => [5411, 5412, 5422, 5441, 5451, 5462, 5499, 5331],
      'Кафе и рестораны' => [5811, 5812, 5813, 5814],
      'Транспорт' => [4111, 4112, 4131, 4784, 4789],
      'Такси' => [4121],
      'Авто и топливо' => [5541, 5542, 5983, 5172, 7523, 7538, 7542, 5531, 5532, 5533, 7512, 7531, 7534, 7535],
      'Коммунальные услуги' => [4900],
      'Связь и интернет' => [4812, 4814, 4816],
      'Подписки и цифровое' => [4899, 5815, 5816, 5817, 5818, 5735, 7372, 5968],
      'Здоровье и аптеки' => [5912, 5122, 5047, 8011, 8021, 8031, 8041, 8042, 8043, 8049, 8050, 8062, 8071, 8099],
      'Одежда и обувь' => [5611, 5621, 5631, 5641, 5651, 5655, 5661, 5681, 5691, 5699, 5137, 5139, 5948],
      'Электроника' => [5732, 5734, 5045, 5946, 5065],
      'Дом и ремонт' => [5200, 5211, 5231, 5251, 5261, 5712, 5713, 5714, 5718, 5719, 5722, 5950, 7349],
      'Покупки и маркетплейсы' => [5300, 5309, 5310, 5311, 5399, 5999, 5964, 5965, 5969, 5947, 5992, 5995],
      'Доставка и почта' => [4215, 9402],
      'Развлечения и спорт' => [7832, 7841, 7922, 7929, 7932, 7933, 7941, 7991, 7992, 7993, 7994, 7995, 7996,
                                7997, 7998, 7999, 5945, 5940, 5941],
      'Путешествия' => [4411, 4511, 4722, 7011, 7012, 4582, 3000..3350, 3501..3999],
      'Образование и книги' => [8211, 8220, 8241, 8244, 8249, 8299, 5942, 5943, 5192],
      'Красота' => [7230, 7297, 7298, 5977],
      'Наличные' => [6010, 6011],
      'Переводы людям' => [4829, 6538],
      'Донаты и благотворительность' => [8398, 8661],
      'Налоги и госуслуги' => [9211, 9222, 9223, 9311, 9399],
      'Инвестиции' => [6211]
    }.each do |cat, codes|
      codes.each { |c| c.is_a?(Range) ? c.each { |x| MCC[x] = cat } : MCC[c] = cat }
    end
    MCC.freeze

    OWN_TRANSFER = Regexp.new('\A(' + [
      'на банку', 'з банки', 'поповнення банки', 'на чорну картку', 'з чорної картки', 'на білу картку',
      'з білої картки', 'між власними', 'переказ між', 'на свою картку', 'зі своєї картки', 'own account',
      'between own', 'обмін валют', 'купівля валют', 'продаж валют', 'конвертація'
    ].join('|') + ')', Regexp::IGNORECASE)
    INCOME_WORDS = /(зарплат|заробітн|salary|аванс|кешбек|cashback|відсотки|проценты|dividend|дивіденд|повернення коштів від)/i
    DONATION_WORDS = /(повернись живим|prytula|притул|come back alive|united24|savelife|збір|на дрон|зсу|донат)/i

    module_function

    def categorize(tx, rules = {})
      key = norm_desc(tx['description'])
      return [rules[key], 'rule'] if rules[key]
      d = "#{tx['description']} #{tx['comment']}"
      return ['Между своими счетами', 'auto'] if d =~ OWN_TRANSFER
      return ['Донаты и благотворительность', 'auto'] if d =~ DONATION_WORDS
      if tx['amount'] > 0
        return ['Доход', 'auto'] if d =~ INCOME_WORDS || tx['mcc'].nil? || [4829, 6538, 6012, 0].include?(tx['mcc'].to_i)
        # a positive amount with a shop MCC is a refund: keep it in the shop's category so it reduces spending
        return [MCC[tx['mcc'].to_i] || 'Доход', 'mcc']
      end
      cat = MCC[tx['mcc'].to_i]
      return [cat, 'mcc'] if cat
      return ['Переводы людям', 'auto'] if d =~ /(переказ|перевод|transfer|від:|кому:)/i
      return ['Комиссии банка', 'auto'] if d =~ /(комісі|commission|fee\b)/i
      ['Другое', 'none']
    end

    def norm_desc(s)
      s.to_s.downcase.gsub(/[0-9*#№]+/, ' ').gsub(/[^\p{L}\s]/u, ' ').split.first(4).join(' ')
    end

    def spending?(tx)
      !NON_SPENDING.include?(tx['category'])
    end

    def month_of(tx)
      Time.at(tx['time']).getlocal.strftime('%Y-%m')
    end

    # ---------------------------------------------------------------- analytics
    def summary(fin, rates, month)
      txs = fin['transactions'].select { |t| !t['hold'] || t['amount'] > 0 }
      in_uah = ->(t) { to_uah(t['amount'], t['currency'], rates) }
      months = txs.map { |t| month_of(t) }.uniq.sort.last(12)
      by_month = months.map do |m|
        ts = txs.select { |t| month_of(t) == m }
        spend = -ts.select { |t| spending?(t) }.sum { |t| in_uah.call(t) }
        income = ts.select { |t| t['category'] == 'Доход' }.sum { |t| in_uah.call(t) }
        { 'month' => m, 'spending' => spend.round(2), 'income' => income.round(2), 'saved' => (income - spend).round(2) }
      end
      cur = txs.select { |t| month_of(t) == month }
      cats = Hash.new(0.0)
      cur.select { |t| spending?(t) }.each { |t| cats[t['category']] -= in_uah.call(t) }
      prev_months = months.reject { |m| m >= month }.last(3)
      avg = Hash.new(0.0)
      txs.select { |t| prev_months.include?(month_of(t)) && spending?(t) }.each { |t| avg[t['category']] -= in_uah.call(t) }
      by_cat = cats.map do |c, v|
        a = prev_months.empty? ? nil : (avg[c] / prev_months.size).round(2)
        { 'category' => c, 'amount' => v.round(2), 'avg_3m' => a, 'budget' => fin['budgets'][c] }
      end.sort_by { |x| -x['amount'] }
      budgets = fin['budgets'].map do |c, limit|
        spent = cats[c] || 0
        { 'category' => c, 'limit' => limit, 'spent' => spent.round(2),
          'pct' => limit.to_f > 0 ? (spent / limit * 100).round(1) : nil }
      end.sort_by { |b| -(b['pct'] || 0) }
      merchants = Hash.new { |h, k| h[k] = { 'amount' => 0.0, 'count' => 0 } }
      cur.select { |t| spending?(t) && t['amount'] < 0 }.each do |t|
        m = merchants[t['description'].to_s.strip[0, 60]]
        m['amount'] -= in_uah.call(t)
        m['count'] += 1
      end
      top = merchants.map { |k, v| v.merge('name' => k, 'amount' => v['amount'].round(2)) }.sort_by { |x| -x['amount'] }.first(12)
      cur_row = by_month.find { |x| x['month'] == month } || { 'spending' => 0, 'income' => 0, 'saved' => 0 }
      {
        'month' => month, 'months' => by_month, 'spending' => cur_row['spending'], 'income' => cur_row['income'],
        'saved' => cur_row['saved'], 'by_category' => by_cat, 'budgets' => budgets, 'top_merchants' => top,
        'uncategorized' => fin['transactions'].count { |t| t['category'] == 'Другое' }
      }
    end

    # Recurring payments: same merchant in 3+ different months (or 2 months ~30 days apart) with similar amounts.
    def subscriptions(fin, rates)
      since = Time.now.to_i - 200 * 86_400
      groups = fin['transactions'].select { |t| t['amount'] < 0 && t['time'] >= since && spending?(t) && t['category'] != 'Переводы людям' }
                                  .group_by { |t| norm_desc(t['description']) }
      groups.map do |key, ts|
        next if key.empty?
        ts = ts.sort_by { |t| t['time'] }
        months = ts.map { |t| month_of(t) }.uniq
        next if months.size < 2
        next if ts.size > months.size + 1 # paid about once a month, not a place you visit often
        amounts = ts.map { |t| -to_uah(t['amount'], t['currency'], rates) }
        med = amounts.sort[amounts.size / 2]
        similar = amounts.count { |a| (a - med).abs <= med * 0.15 + 1 }
        next if similar < [2, (amounts.size * 0.7).ceil].max
        gaps = ts.each_cons(2).map { |a, b| (b['time'] - a['time']) / 86_400.0 }
        monthly = gaps.count { |g| g.between?(25, 35) } >= [1, gaps.size / 2].max
        next unless monthly || months.size >= 3
        last = ts.last
        prev = ts[-2]
        last_amt = -to_uah(last['amount'], last['currency'], rates)
        prev_amt = -to_uah(prev['amount'], prev['currency'], rates)
        {
          'name' => last['description'], 'category' => last['category'], 'last_amount' => last_amt.round(2),
          'previous_amount' => prev_amt.round(2),
          'price_change_pct' => prev_amt > 0 && (last_amt - prev_amt).abs > 0.5 ? ((last_amt / prev_amt - 1) * 100).round(1) : nil,
          'last_date' => Time.at(last['time']).getlocal.strftime('%d.%m.%Y'),
          'next_expected' => Time.at(last['time'] + 30 * 86_400).getlocal.strftime('%d.%m.%Y'),
          'months_seen' => months.size, 'yearly_cost' => (med * 12).round(2),
          'stale' => Time.now.to_i - last['time'] > 45 * 86_400
        }
      end.compact.reject { |s| s['stale'] }.sort_by { |s| -s['yearly_cost'] }
    end

    def to_uah(amount, currency, rates)
      return amount if currency.nil? || currency == 'UAH'
      amount * (rates[currency] || 1)
    end
  end

  # National Bank of Ukraine official rates (UAH per 1 unit), refreshed every 6 hours.
  class Rates
    def initialize
      @rates = { 'UAH' => 1.0 }
      @fetched = Time.at(0)
      @date = nil
    end

    def get
      refresh if Time.now - @fetched > 6 * 3600
      @rates
    end

    def date
      @date
    end

    private

    def refresh
      code, d = Http.get_json('https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json')
      if code == 200 && d.is_a?(Array)
        d.each { |x| @rates[x['cc']] = x['rate'].to_f if x['cc'] && x['rate'] }
        @date = d.first && d.first['exchangedate']
        @fetched = Time.now
      else
        @fetched = Time.now - 6 * 3600 + 600 # retry in 10 min
      end
    rescue StandardError
      @fetched = Time.now - 6 * 3600 + 600
    end
  end
end
