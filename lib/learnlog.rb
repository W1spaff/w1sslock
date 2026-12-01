# Learning journal: a dated record of what the app learned and what it changed because of it.
# Every 10 minutes it compares the current state with the last review and writes down the differences:
#   - a rule switched off / on / given a bigger size (from shadow tests or real paper trades)
#   - a proven exit strategy adopted, changed or dropped for an event type
#   - milestones: number of finished experiments and research articles read
module Lab
  class LearnLog
    EVENT_RU = {
      'armed_conflict' => 'Вооружённый конфликт', 'peace_ceasefire' => 'Перемирие / мир', 'natural_disaster' => 'Стихийное бедствие',
      'energy_supply' => 'Нефть и энергия', 'central_bank' => 'Центробанк', 'inflation_jobs_data' => 'Инфляция / занятость',
      'trade_tariffs' => 'Пошлины / торговля', 'sanctions' => 'Санкции', 'health_outbreak' => 'Эпидемия', 'company_earnings' => 'Отчёт компании',
      'company_news' => 'Новость компании', 'regulation_legal' => 'Регулирование / суд', 'technology_ai' => 'Технологии / ИИ',
      'crypto' => 'Криптовалюты', 'politics_elections' => 'Политика / выборы', 'other' => 'Другое'
    }.freeze
    KEEP = 2000
    EVERY_MIN = 10
    MILESTONES = [10, 50, 100, 250, 500, 1000, 2500, 5000, 10_000, 25_000, 50_000].freeze

    def initialize(store, learner, shadow, research = nil)
      @store = store
      @learner = learner
      @shadow = shadow
      @research = research
    end

    def add(kind, text)
      @store.with do |s|
        log = (s['learn_log'] ||= [])
        log << { 'at' => Lab.iso, 'kind' => kind, 'text' => text }
        log.shift(log.size - KEEP) if log.size > KEEP
      end
    end

    def list(limit = 300)
      @store.read { |s| (s['learn_log'] || []).last(limit).reverse.map(&:dup) }
    end

    def review(force: false)
      last = @store.read { |s| (s['learn_state'] || {})['at'] }
      return if !force && last && Lab.minutes_since(last) < EVERY_MIN
      prev = @store.read { |s| (s['learn_state'] || {}).dup }
      now = { 'at' => Lab.iso, 'rules' => {}, 'strategies' => {} }

      rules = @store.read { |s| (s['rules'].keys + (s['shadow'] || {}).fetch('stats', {}).keys).uniq }
      rules.each do |rule|
        st = @learner.status(rule)
        now['rules'][rule] = st
        old = (prev['rules'] || {})[rule]
        fresh = ['новое правило — проверяем', 'мало данных — пробная сделка малым размером'] # both mean "no data yet"
        next if old == st || (fresh.include?(st) && (old.nil? || fresh.include?(old)))
        add('rule', Lab.t('Правило «{r}»: {a} → {b}', r: pretty(rule), a: Lab.t(old || 'новое правило — проверяем'), b: Lab.t(st)))
      end

      EVENT_TYPES.each do |ev|
        bs = @shadow.best_strategy(ev)
        key = bs && "#{bs['hold']}|#{bs['tp']}|#{bs['sl']}"
        now['strategies'][ev] = key
        old = (prev['strategies'] || {})[ev]
        next if old == key
        if key
          add('strategy', Lab.t('{e}: принята доказанная стратегия — {s} (в среднем {m}% за сделку, {n} тестов, 95% интервал {lo}…{hi}%)',
                                e: Lab.t(EVENT_RU[ev] || ev), s: describe(bs), m: format('%+.2f', bs['mean']), n: bs['n'],
                                lo: format('%+.2f', bs['lo']), hi: format('%+.2f', bs['hi'])))
        elsif old
          add('strategy', Lab.t('{e}: стратегия больше не доказана новыми данными — вернулись настройки по умолчанию', e: Lab.t(EVENT_RU[ev] || ev)))
        end
      end

      now['cost_model'] = 2
      if prev.key?('at') && prev['cost_model'] != 2
        add('milestone', Lab.t('Издержки теперь считаются по ликвидности инструмента: крупные ETF 0,03%, крупные акции 0,05%, остальные и крипта 0,10% за сторону'))
      end
      ok = @shadow.single_source_ok?
      now['single_ok'] = ok
      if prev.key?('at') && prev['single_ok'] != ok
        add('strategy', ok ? Lab.t('Новости из одного источника: тесты показали плюс после комиссий — снова разрешены сделки (половинным размером)')
                           : Lab.t('Новости из одного источника: в тестах минус после комиссий — по ним только теневые тесты, без сделок'))
      end

      done = @shadow.evidence['samples']
      read = @research ? @research.counts['analysed'] : 0
      { 'shadow_done' => [done, 'Завершено {n} теневых тестов'], 'research_read' => [read, 'Прочитано {n} исследований'] }.each do |k, (val, text)|
        crossed = MILESTONES.select { |m| m <= val && m > prev[k].to_i }.max
        add('milestone', Lab.t(text, n: crossed)) if crossed && prev.key?('at')
        now[k] = val
      end
      @store.with { |s| s['learn_state'] = now }
    end

    def describe(bs)
      parts = [Lab.t('держать {m} мин', m: bs['hold'])]
      parts << Lab.t('тейк-профит {p}%', p: bs['tp']) if bs['tp']
      parts << Lab.t('стоп-лосс {p}%', p: bs['sl']) if bs['sl']
      parts.join(', ')
    end

    private

    def pretty(rule)
      ev, t, d = rule.split('|')
      "#{Lab.t(EVENT_RU[ev] || ev)} → #{t} #{Lab.t(d == 'long' ? 'рост' : 'падение')}"
    end
  end
end
