# Fake-news protection: groups reports of the same event into "stories" and only lets a story
# be traded when it is
#   - an official statement from a Tier-1 source (central bank, regulator, statistics agency), or
#   - reported by at least N independent publishers (different owners) within the time window.
# Opinion, analysis, rumours, speculation and low-credibility items never count as confirmation.
module Lab
  class Verifier
    USABLE = %w[official_statement confirmed_fact developing_report].freeze
    STATUS_RU = {
      'verified_official' => 'Официальный источник',
      'corroborated' => 'Подтверждено независимыми СМИ',
      'single_source' => 'Один источник — ждём подтверждения',
      'rejected' => 'Отклонено (мнение/слух/низкая достоверность)'
    }.freeze

    def initialize(store)
      @store = store
    end

    def run_once
      cfg = @store.config
      @store.with do |s|
        assign_stories(s)
        # index once instead of scanning all news for every event (hundreds of sources -> thousands of items)
        by_story = {}
        s['news'].each { |n| (by_story[n['story']] ||= []) << n if n['story'] && n['analysis'] }
        # forget stories with no news left
        s['stories'].select! { |k, _| by_story.key?(k) }
        s['stories'].each_value { |st| evaluate(st, by_story[st['key']], cfg) }
      end
    end

    private

    def assign_stories(s)
      fresh = s['news'].select { |n| n['analysis'] && !n['story'] }
      return if fresh.empty?
      # Word index of known events: a new report is compared only with events that share words with it
      # (hundreds of sources give thousands of reports - comparing each with every event is far too slow).
      index = Hash.new { |h, k| h[k] = [] }
      times = {}
      s['stories'].each_value do |st|
        Array(st['tokens']).each { |t| index[t] << st['key'] }
        times[st['key']] = Lab.parse_time(st['first_seen']).to_i
      end
      fresh.each do |n|
        a = n['analysis']
        key = a['story_key'].to_s.strip.downcase.gsub(/[^a-z0-9-]/, '-')[0, 80]
        # Compare the AI's own-language summary when there is one, so reports in Ukrainian and English match.
        text = a['engine'] == 'local' && !a['summary_ru'].to_s.empty? ? a['summary_ru'] : n['title']
        toks = Text.tokens(text)
        if key.empty?
          shared = Hash.new(0)
          toks.each { |t| index.fetch(t, []).each { |k| shared[k] += 1 } }
          published = Lab.parse_time(n['published_at']).to_i
          best = nil
          best_score = 0
          shared.each do |k, cnt|
            next if cnt < 4 || (times[k] - published).abs > 4 * 3600 # same event = within 4 hours
            score = Text.jaccard(toks, s['stories'][k]['tokens'] || [])
            best, best_score = k, score if score > best_score
          end
          # Strict on purpose: wrongly merging two events would fake a "confirmed by two outlets".
          key = best && best_score >= 0.35 ? best : "auto-#{n['id']}"
        end
        unless s['stories'][key]
          s['stories'][key] = { 'key' => key, 'description' => a['story_description'] || n['title'],
                                'first_seen' => n['published_at'], 'tokens' => toks,
                                'traded' => false, 'status' => 'single_source' }
          toks.each { |t| index[t] << key }
          times[key] = Lab.parse_time(n['published_at']).to_i
        end
        st = s['stories'][key]
        st['first_seen'] = [st['first_seen'], n['published_at']].min
        n['story'] = key
      end
    end

    def evaluate(st, items, cfg)
      window_end = Lab.parse_time(st['first_seen']) + cfg['corroboration_window_min'] * 60
      usable = items.select do |n|
        a = n['analysis']
        # tier 3 = aggregators, blogs, think tanks: never count as confirmation
        n['tier'].to_i <= 2 && USABLE.include?(a['content_type']) && a['credibility'].to_f >= 0.5 &&
          Lab.parse_time(n['published_at']) <= window_end
      end
      owners = usable.map { |n| n['owner'] }.uniq
      official = usable.any? { |n| n['tier'] == 1 && n['analysis']['content_type'] == 'official_statement' }

      status = if usable.empty? then 'rejected'
               elsif official then 'verified_official'
               elsif owners.size >= cfg['min_independent_sources'] then 'corroborated'
               else 'single_source'
               end
      if %w[verified_official corroborated].include?(status) && st['verified_at'].nil?
        st['verified_at'] = Lab.iso
        Log.info(Lab.t('Проверено: «{d}» — {s} ({n} изд.)', d: st['description'][0, 80], s: Lab.t(STATUS_RU[status]), n: owners.size))
      end
      st['status'] = status
      st['status_ru'] = STATUS_RU[status]
      st['sources'] = items.map { |n| n['source'] }.uniq
      st['independent_owners'] = owners.size
      st['event_type'] = (usable.first || items.first)&.dig('analysis', 'event_type')
      st['headline'] = (usable.min_by { |n| n['tier'] } || items.first)&.dig('title')
      st['signals'] = aggregate_signals(usable)
      st['importance'] = usable.map { |n| n['analysis']['importance'].to_i }.max || 1
      lead = usable.first || items.first
      st['topic'] = lead && (lead.dig('analysis', 'topic') || lead['topic'])
      st['url'] = (usable.min_by { |n| n['tier'] } || items.first)&.dig('url')
      ai = items.find { |n| n['analysis']['engine'] != 'rules' && n['analysis']['summary_ru'] }
      lead_item = usable.first || items.first
      st['summary_ru'] = ai&.dig('analysis', 'summary_ru')
      st['summary_en'] = items.find { |n| n['analysis']['summary_en'] }&.dig('analysis', 'summary_en')
      st['summary_orig'] = lead_item && (lead_item.dig('analysis', 'summary_orig') || lead_item['title'])
      # machine translation of the lead headline (Apple translator), used until the AI summary is ready
      st['title_ru'] = lead_item && lead_item.dig('analysis', 'title_ru')
      st['title_en'] = lead_item && lead_item.dig('analysis', 'title_en')
      items.each do |n|
        n['verification'] = { 'status' => status, 'status_ru' => STATUS_RU[status], 'owners' => owners.size }
      end
    end

    # Strongest confidence per ticker+direction; drop tickers where reports disagree on direction.
    def aggregate_signals(items)
      best = {}
      items.each do |n|
        Array(n['analysis']['signals']).each do |sg|
          k = [sg['ticker'], sg['direction']]
          best[k] = sg if best[k].nil? || sg['confidence'] > best[k]['confidence']
        end
      end
      conflicted = best.keys.group_by(&:first).select { |_, v| v.size > 1 }.keys
      best.values.reject { |sg| conflicted.include?(sg['ticker']) }
    end
  end
end
