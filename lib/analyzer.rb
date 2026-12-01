require_relative 'llm'

# News analysis: credibility check + market-impact signals.
# Uses the Claude API when a key is configured, otherwise a transparent keyword fallback.
module Lab
  # Liquid US-listed instruments (available on Finnhub's free plan).
  UNIVERSE = {
    'SPY' => 'S&P 500 ETF', 'QQQ' => 'Nasdaq 100 ETF', 'IWM' => 'Russell 2000 small caps ETF',
    'XLE' => 'Energy sector ETF', 'XOM' => 'Exxon Mobil', 'CVX' => 'Chevron', 'USO' => 'Crude oil fund',
    'UNG' => 'Natural gas fund', 'GLD' => 'Gold ETF', 'SLV' => 'Silver ETF', 'TLT' => '20y+ US Treasury bonds ETF',
    'ITA' => 'Aerospace & defense ETF', 'LMT' => 'Lockheed Martin', 'RTX' => 'RTX (Raytheon)',
    'NOC' => 'Northrop Grumman', 'GD' => 'General Dynamics',
    'XLB' => 'Materials sector ETF', 'VMC' => 'Vulcan Materials (construction aggregates)',
    'MLM' => 'Martin Marietta (construction materials)', 'CAT' => 'Caterpillar (construction machinery)',
    'XLF' => 'Financials sector ETF', 'JPM' => 'JPMorgan Chase', 'GS' => 'Goldman Sachs',
    'XLK' => 'Technology sector ETF', 'NVDA' => 'Nvidia', 'AAPL' => 'Apple', 'MSFT' => 'Microsoft',
    'AMZN' => 'Amazon', 'GOOGL' => 'Alphabet', 'META' => 'Meta Platforms', 'TSLA' => 'Tesla', 'AMD' => 'AMD',
    'INTC' => 'Intel', 'TSM' => 'TSMC', 'XLV' => 'Health care sector ETF', 'PFE' => 'Pfizer', 'MRNA' => 'Moderna',
    'LLY' => 'Eli Lilly', 'JETS' => 'Airlines ETF', 'DAL' => 'Delta Air Lines', 'BA' => 'Boeing',
    'CCL' => 'Carnival (cruises)', 'XLU' => 'Utilities sector ETF', 'XLP' => 'Consumer staples ETF',
    'XLY' => 'Consumer discretionary ETF', 'WMT' => 'Walmart', 'DBA' => 'Agriculture commodities fund',
    'WEAT' => 'Wheat fund', 'FXI' => 'China large caps ETF', 'EWG' => 'Germany ETF', 'EWJ' => 'Japan ETF',
    'EEM' => 'Emerging markets ETF', 'IBIT' => 'Bitcoin ETF', 'COIN' => 'Coinbase',
    # crypto trades around the clock (real Binance prices via Finnhub) - the app can learn at night and at weekends
    'BINANCE:BTCUSDT' => 'Bitcoin (24/7)', 'BINANCE:ETHUSDT' => 'Ethereum (24/7)'
  }.freeze

  EVENT_TYPES = %w[armed_conflict peace_ceasefire natural_disaster energy_supply central_bank inflation_jobs_data
                   trade_tariffs sanctions health_outbreak company_earnings company_news regulation_legal
                   technology_ai crypto politics_elections other].freeze

  CONTENT_TYPES = %w[official_statement confirmed_fact developing_report opinion analysis rumor_unconfirmed
                     speculation old_news not_market_related].freeze

  class Analyzer
    BATCH = 15

    def initialize(store, learner)
      @store = store
      @learner = learner
    end

    # Stage 1 (instant): every new item gets the keyword analysis right away, so it shows on the site and
    # can be verified and traded within seconds. Fresh items are then queued for the AI (stage 2).
    def quick_pass
      ai = LLM.engine(@store) != 'rules'
      @store.with do |s|
        done = 0
        s['news'].each do |n|
          next if n['analysis']
          age = Lab.minutes_since(n['published_at'])
          a = rule_analysis(n)
          a['content_type'] = 'old_news' if age > 360
          a['ai_pending'] = ai && age <= 360
          n['analysis'] = a
          done += 1
        end
        done
      end
    end

    # Stage 2 (AI): improves summaries (both languages), importance and credibility.
    # Order: official sources and important items first, then newest. Only one report per event is
    # sent to the AI - the other reports of the same event share its summary.
    def ai_pass
      return 0 if LLM.engine(@store) == 'rules' || !LLM.available?(@store)
      size = LLM.local?(@store) ? 8 : BATCH
      batch = @store.with do |s|
        with_ai = s['news'].each_with_object({}) do |n, h|
          h[n['story']] = true if n['story'] && n['analysis'] && !%w[rules].include?(n['analysis']['engine'].to_s)
        end
        pending = s['news'].select { |n| n['analysis'] && n['analysis']['ai_pending'] }
        pending.each do |n|
          a = n['analysis']
          # requested by the reader (visible in the feed): allowed up to the 48 h the feed keeps
          max_age = a['ai_priority'] ? 48 * 60 : 360
          if Lab.minutes_since(n['published_at']) > max_age || a['ai_tries'].to_i >= 2
            a['ai_pending'] = false
          elsif n['story'] && with_ai[n['story']]
            a['ai_pending'] = false
            a['ai_skip'] = 'same_story'
          end
        end
        pending = pending.select { |n| n['analysis']['ai_pending'] }
                         .sort_by do |n|
                           a = n['analysis']
                           [a['ai_priority'] ? 0 : 1, # what the user is looking at right now
                            n['tier'] == 1 || a['importance'].to_i >= 4 ? 0 : 1,
                            -Lab.parse_time(a['ai_priority'] || n['published_at']).to_i]
                         end
        seen = {}
        pending.select { |n| k = n['story'] || n['id']; seen[k] ? false : (seen[k] = true) }.first(size).map(&:dup)
      end
      return 0 if batch.empty?

      results = begin
        claude_analysis(batch, @store.config)
      rescue StandardError => e
        Log.info(Lab.t('Ошибка анализа ИИ — {e}. Использую правила.', e: e.message))
        @store.status('claude', 'error' => e.message)
        {}
      end
      @store.with do |s|
        ids = batch.map { |n| n['id'] }
        s['news'].each do |n|
          next unless ids.include?(n['id']) && n['analysis']
          if results[n['id']]
            n['analysis'] = results[n['id']].merge('ai_pending' => false, 'ai_at' => Lab.iso)
          else
            n['analysis']['ai_tries'] = n['analysis']['ai_tries'].to_i + 1
          end
        end
      end
      results.size
    end

    # The feed asks for these (visible, untranslated) items to be done first.
    def prioritize(ids)
      ids = Array(ids).first(60)
      return 0 if ids.empty? || LLM.engine(@store) == 'rules'
      @store.with do |s|
        n_done = 0
        s['news'].each do |n|
          a = n['analysis']
          next unless a && ids.include?(n['id']) && a['engine'] == 'rules' && !a['ai_priority']
          a['ai_pending'] = true
          a['ai_priority'] = Lab.iso
          a['ai_tries'] = 0
          a.delete('ai_skip')
          n_done += 1
        end
        n_done
      end
    end

    # Used by tests and the background worker: instant pass first, then one AI batch.
    def run_once
      quick_pass + ai_pass
    end

    private

    SYSTEM_PROMPT = <<~PROMPT.freeze
      You are the news desk of a private research tool that paper-trades (virtual money only) on news.
      For every news item you receive, decide two things.

      1. CREDIBILITY. Be skeptical. Classify content_type:
         official_statement (press release from the institution itself), confirmed_fact (reported as fact
         with named sources), developing_report (early/partial report), opinion, analysis (explainer,
         column, outlook piece), rumor_unconfirmed ("people familiar", "reportedly", unnamed sources),
         speculation ("could", "may", forecasts), old_news (re-hash of already known events),
         not_market_related. Give credibility 0..1 and short notes in Russian explaining any red flags
         (anonymous sourcing, sensational wording, contradicts earlier reports, single unnamed source...).
         Never invent facts that are not in the item.

      2. MARKET IMPACT for the next 15-60 minutes. Only propose signals when the item reports a NEW,
         SURPRISING, material event. Routine news, opinions, explainers and things markets already know
         get no signals. Remember that markets price obvious news in seconds, so prefer instruments with
         a direct, first-order link to the event. Use only tickers from the provided universe. Confidence
         0..1 must reflect real uncertainty; most items deserve none or low confidence.

      3. IMPORTANCE 1..5 for a private investor who gets a phone alert only for importance >= 4:
         1 = noise, 2 = routine, 3 = notable, 4 = important market-moving event (surprise central bank
         decision, major company shock, escalation of a war, big sanctions), 5 = exceptional (war
         outbreak, market crash, emergency rate move). Be strict: most items are 1-3. Daily routine reports
         of an ongoing war (casualty counts, single strikes, damaged buildings) are 2-3, not 4.

      4. FEED: topic (one of the allowed values); summary_ru = two short sentences in Russian that say what
         happened and why it matters, for a news feed; summary_en = the same two sentences in English.

      Also group items about the same real-world event: reuse an existing story_key from the list of
      recent stories when it is the same event, otherwise create a new short lowercase key (e.g.
      "fed-holds-rates-dec-2026") and a one-line English story_description.

      You also receive the historical results of past virtual trades by rule (event_type + ticker +
      direction). Learn from them: avoid rules with poor results unless the new event is clearly
      different, and say so in reason_ru.
    PROMPT

    # A small local model is good at summaries and classification but not at trading signals,
    # so it gets a shorter task; signals for it come from the transparent keyword rules.
    LOCAL_PROMPT = <<~PROMPT.freeze
      You are a careful news editor. For every news item return:
      - summary_ru: two short sentences IN RUSSIAN that say what happened and why it matters (no facts that are not in the item);
      - summary_en: the same two sentences IN ENGLISH;
      - topic: the best topic from the allowed list;
      - content_type: official_statement only for a press release by the institution itself; confirmed_fact for
        news reported as fact; developing_report for early or partial reports; opinion; analysis (explainers,
        columns); rumor_unconfirmed ("reportedly", unnamed sources); speculation (forecasts, "could", "may");
        old_news; not_market_related;
      - credibility 0..1: lower it for anonymous sources, sensational wording or speculation. A newsroom report
        is not an official statement;
      - importance 1..5: 1 noise, 2 routine, 3 notable, 4 important for markets or the world (surprise central bank
        decision, big sanctions, major escalation, major company shock), 5 exceptional (war outbreak, market crash).
        Most items are 2-3. Daily routine reports of an ongoing war (losses, single strikes, damage) are 2-3.
    PROMPT

    TOPICS = %w[world politics ukraine economy markets business technology energy crypto science_health other].freeze

    def schema(local = false)
      signal = {
        'type' => 'object',
        'properties' => {
          'ticker' => { 'type' => 'string', 'enum' => UNIVERSE.keys },
          'direction' => { 'type' => 'string', 'enum' => %w[long short] },
          'confidence' => { 'type' => 'number' },
          'reason_ru' => { 'type' => 'string' }
        },
        'required' => %w[ticker direction confidence reason_ru], 'additionalProperties' => false
      }
      item = {
        'type' => 'object',
        'properties' => {
          'id' => { 'type' => 'string' },
          'summary_ru' => { 'type' => 'string' },
          'summary_en' => { 'type' => 'string' },
          'event_type' => { 'type' => 'string', 'enum' => EVENT_TYPES },
          'content_type' => { 'type' => 'string', 'enum' => CONTENT_TYPES },
          'credibility' => { 'type' => 'number' },
          'credibility_notes_ru' => { 'type' => 'string' },
          'importance' => { 'type' => 'integer', 'enum' => [1, 2, 3, 4, 5] },
          'topic' => { 'type' => 'string', 'enum' => TOPICS },
          'story_key' => { 'type' => 'string' },
          'story_description' => { 'type' => 'string' },
          'signals' => { 'type' => 'array', 'items' => signal }
        },
        'required' => %w[id summary_ru summary_en event_type content_type credibility credibility_notes_ru importance topic
                         story_key story_description signals],
        'additionalProperties' => false
      }
      if local
        # Short answers are fast answers: the small model only writes what it is good at.
        slim = %w[signals story_key story_description credibility_notes_ru event_type]
        slim.each { |f| item['properties'].delete(f) }
        item['required'] -= slim
      end
      { 'type' => 'object', 'properties' => { 'items' => { 'type' => 'array', 'items' => item } },
        'required' => ['items'], 'additionalProperties' => false }
    end

    def claude_analysis(items, cfg)
      stories = @store.read do |s|
        s['stories'].values.select { |st| Lab.minutes_since(st['first_seen']) < 240 }
                    .map { |st| "#{st['key']}: #{st['description']}" }.last(60)
      end
      local = LLM.local?(@store)
      universe = UNIVERSE.map { |t, d| "#{t} (#{d})" }.join(', ')
      payload = items.map do |n|
        { 'id' => n['id'], 'source' => n['source'], 'source_type' => n['tier'] == 1 ? 'official' : 'newsroom',
          'published_at' => n['published_at'], 'title' => n['title'], 'summary' => n['summary'].to_s[0, 400] }
      end
      lang = Lab.language == 'en' ? 'English' : 'Russian'
      user = if local
               "Allowed topics: #{TOPICS.join(', ')}\n\n" \
                 "Write summary_ru in Russian and summary_en in English (never in Chinese).\n\nNews items:\n#{JSON.generate(payload)}"
             else
               "Instrument universe: #{universe}\n\n" \
                 "Recent stories (reuse key if same event):\n#{stories.empty? ? '(none)' : stories.join("\n")}\n\n" \
                 "Results of past virtual trades by rule:\n#{@learner.summary_for_prompt}\n\n" \
                 "Current time (UTC): #{Lab.iso}\n\nWrite summary_ru in Russian, summary_en in English, credibility_notes_ru and reason_ru in #{lang}.\n\nNews items:\n#{JSON.pretty_generate(payload)}"
             end

      parsed = JSON.parse(LLM.ask(@store, system: local ? LOCAL_PROMPT : SYSTEM_PROMPT, user: user, schema: schema(local)))
      by_id = items.map { |n| [n['id'], n] }.to_h
      parsed['items'].each_with_object({}) do |a, h|
        n = by_id[a['id']]
        next unless n
        a['credibility'] = a['credibility'].to_f.clamp(0, 1)
        a['topic'] = TOPICS.include?(a['topic']) ? a['topic'] : (n['topic'] || 'other')
        if local
          # Guard rails for a small model: only real institutions make official statements, newsroom reports
          # are never 100 % certain, and trading signals come from the transparent keyword rules.
          a['content_type'] = 'confirmed_fact' if a['content_type'] == 'official_statement' && n['tier'] != 1
          a['credibility'] = [a['credibility'], n['tier'] == 1 ? 0.95 : 0.85].min
          # The model sometimes drifts into Chinese: keep the headline-based summary instead.
          %w[summary_ru summary_en].each do |f|
            a[f] = nil if a[f].to_s =~ /[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}]/ || a[f].to_s.strip.empty?
          end
          a['summary_ru'] = nil if a['summary_ru'] && a['summary_ru'] !~ /\p{Cyrillic}/ # must really be Russian
          a['summary_en'] = nil if a['summary_en'] && a['summary_en'] =~ /\p{Cyrillic}/  # must really be English
          a['summary_orig'] = short_summary(n)
          a['credibility_notes_ru'] = '' if a['credibility_notes_ru'].to_s =~ /\p{Han}/
          # Its story keys are too broad (different strikes got one key): group by text similarity instead.
          a['story_key'] = nil
          a['credibility_notes_ru'] = '' if a['credibility_notes_ru'].to_s =~ /официальн|official/i
          rules = rule_analysis(n)
          a['signals'] = rules['signals']
          a['event_type'] = rules['event_type']
          a['credibility_notes_ru'] = ''
          a['importance'] = [a['importance'].to_i, 3].min if rules['signals'].empty? && a['importance'].to_i >= 4 &&
                                                             a['content_type'] != 'official_statement' && a['importance'].to_i < 5
        else
          a['signals'] = a['signals'].map { |sg| sg.merge('confidence' => sg['confidence'].to_f.clamp(0, 1)) }
        end
        a['summary_orig'] ||= short_summary(n)
        h[a['id']] = a.merge('engine' => LLM.engine(@store))
      end
    end

    # ---------------------------------------------------------------- keyword fallback
    SPECULATIVE = /\b(could|may|might|reportedly|rumou?r|sources say|people familiar|considering|weighs|eyes|expected to|plans? to|set to)\b/i
    OPINION = /\b(opinion|column|analysis|explainer|why |how |what .* means|lessons|the case for|review:)\b/i

    RULES = [
      [/\b(invasion|invades|missile strike|airstrikes?|declares war|military offensive|troops (enter|cross)|attack on)\b/i,
       'armed_conflict', [%w[ITA long], %w[LMT long], %w[GLD long], %w[XLE long], %w[JETS short]]],
      [/\b(ceasefire|peace (deal|agreement|talks succeed)|truce)\b/i,
       'peace_ceasefire', [%w[JETS long], %w[ITA short], %w[GLD short]]],
      [/\b(earthquake|hurricane|typhoon|flooding|wildfires?|tsunami)\b/i,
       'natural_disaster', [%w[VMC long], %w[MLM long], %w[CAT long]]],
      [/\b(opec\+?|oil output|crude)\b.*\b(cuts?|curbs?|slashes|disruption|halts?)\b/i,
       'energy_supply', [%w[USO long], %w[XLE long], %w[JETS short]]],
      [/\b(opec\+?|oil output|crude)\b.*\b(raises?|boosts?|increases?|ramps up)\b/i,
       'energy_supply', [%w[USO short], %w[XLE short]]],
      [/\b(cuts? (interest )?rates?|rate cut)\b/i, 'central_bank', [%w[QQQ long], %w[TLT long], %w[IWM long]]],
      [/\b(raises? (interest )?rates?|rate hike|hikes rates)\b/i, 'central_bank', [%w[QQQ short], %w[TLT short]]],
      [/\b(inflation|cpi)\b.*\b(hotter|jumps|accelerates|surges|higher than expected)\b/i,
       'inflation_jobs_data', [%w[TLT short], %w[QQQ short]]],
      [/\b(inflation|cpi)\b.*\b(cools|eases|slows|lower than expected)\b/i,
       'inflation_jobs_data', [%w[TLT long], %w[QQQ long]]],
      [/\b(tariffs?)\b.*\b(china|chinese)\b|\b(china|chinese)\b.*\btariffs?\b/i, 'trade_tariffs', [%w[FXI short]]],
      [/\b(outbreak|pandemic|new variant)\b/i, 'health_outbreak', [%w[MRNA long], %w[CCL short], %w[JETS short]]],
      # --- more frequent market-moving news (so the app gets enough samples to learn)
      [/\bsanctions?\b.*\b(oil|crude|energy|gas)\b|\b(oil|crude|energy)\b.*\bsanctions?\b/i, 'sanctions', [%w[USO long], %w[XLE long]]],
      [/\b(payrolls?|jobs report|nonfarm|unemployment rate)\b.*\b(beats?|tops|surges?|stronger|jumps?|falls to|drops to)\b/i,
       'inflation_jobs_data', [%w[TLT short], %w[XLF long]]],
      [/\b(payrolls?|jobs report|nonfarm|unemployment rate)\b.*\b(miss(es)?|weaker|slows|rises to|jumps to|disappoint)/i,
       'inflation_jobs_data', [%w[TLT long], %w[IWM short]]],
      [/\b(china|beijing|pboc)\b.*\b(stimulus|cuts? rates?|rate cut|easing|support package)\b/i, 'central_bank', [%w[FXI long], %w[EEM long]]],
      [/\bbanks?\b.*\b(collapse|run on|failure|fails|insolvent|bailout)\b/i, 'other', [%w[XLF short], %w[GLD long]]],
      [/\b(export (controls?|curbs?|ban|restrictions?))\b.*\b(chips?|semiconductors?|nvidia|ai)\b|\b(chips?|semiconductors?)\b.*\bexport (controls?|curbs?|ban)/i,
       'trade_tariffs', [%w[NVDA short], %w[AMD short]]],
      [/\b(wheat|grain|corn)\b.*\b(export ban|blockade|drought|crop failure)\b/i, 'energy_supply', [%w[WEAT long], %w[DBA long]]],
      [/\b(gas pipeline|lng|natural gas)\b.*\b(explosion|halt(ed|s)?|outage|shut(s| down)?|attack)\b/i, 'energy_supply', [%w[UNG long]]],
      [/\b(bitcoin|crypto|ether(eum)?)\b.*\b(etf (approval|approved|inflows)|record high|all-time high|legal tender|strategic reserve)\b/i,
       'crypto', [%w[BINANCE:BTCUSDT long], %w[COIN long]]],
      [/\b(bitcoin|crypto|exchange|ether(eum)?|defi)\b.*\b(hack(ed)?|exploit(ed)?|ban(s|ned)?|crackdown|collapse|insolven\w*)\b/i,
       'crypto', [%w[BINANCE:BTCUSDT short], %w[BINANCE:ETHUSDT short]]],
      [/\b(sec|regulators?)\b.*\b(sues|charges|lawsuit)\b.*\b(crypto|exchange|coinbase|binance)\b/i, 'regulation_legal', [%w[COIN short], %w[BINANCE:BTCUSDT short]]]
    ].freeze

    COMPANIES = {
      /\bnvidia\b/i => 'NVDA', /\bapple\b/i => 'AAPL', /\bmicrosoft\b/i => 'MSFT', /\bamazon\b/i => 'AMZN',
      /\b(alphabet|google)\b/i => 'GOOGL', /\bmeta\b/i => 'META', /\btesla\b/i => 'TSLA', /\bboeing\b/i => 'BA',
      /\bintel\b/i => 'INTC', /\bamd\b/i => 'AMD', /\bexxon\b/i => 'XOM', /\bchevron\b/i => 'CVX',
      /\bjpmorgan\b/i => 'JPM', /\bgoldman\b/i => 'GS', /\bpfizer\b/i => 'PFE', /\bmoderna\b/i => 'MRNA',
      /\b(eli )?lilly\b/i => 'LLY', /\bwalmart\b/i => 'WMT', /\bcoinbase\b/i => 'COIN', /\bdelta air\b/i => 'DAL',
      /\blockheed\b/i => 'LMT', /\b(raytheon|rtx)\b/i => 'RTX', /\bnorthrop\b/i => 'NOC', /\bgeneral dynamics\b/i => 'GD',
      /\bcaterpillar\b/i => 'CAT', /\b(tsmc|taiwan semiconductor)\b/i => 'TSM', /\bcarnival\b/i => 'CCL',
      /\bvulcan materials\b/i => 'VMC', /\bmartin marietta\b/i => 'MLM'
    }.freeze

    # Without AI: the title, plus the first sentence of the feed's description when it adds something.
    def short_summary(n)
      first = n['summary'].to_s.split(/(?<=[.!?])\s+/).first.to_s
      first = '' if first.size < 25 || Text.jaccard(Text.tokens(first), Text.tokens(n['title'])) > 0.6
      [n['title'].to_s.sub(/[.!?]?\z/, '.'), first[0, 220]].reject(&:empty?).join(' ')
    end

    def rule_analysis(n)
      text = "#{n['title']}. #{n['summary']}"
      content_type = if n['tier'] == 1 then 'official_statement'
                     elsif n['title'] =~ OPINION then 'analysis'
                     elsif text =~ SPECULATIVE then 'rumor_unconfirmed'
                     else 'developing_report'
                     end
      event = 'other'
      signals = []
      # questions and explainers ("How crypto scams work", "Why oil fell") describe, they are not events
      explainer = n['title'].to_s =~ /\A\W*(how|why|what|when|where|who|is|are|can|could|should|will|would|does|do)\b/i || content_type == 'analysis'
      RULES.each do |re, ev, sigs|
        break if explainer
        next unless text =~ re
        event = ev
        signals = sigs.map { |t, d| { 'ticker' => t, 'direction' => d, 'confidence' => 0.6, 'reason_ru' => Lab.t('Правило: {ev}', ev: ev) } }
        break
      end
      if signals.empty? && !explainer
        COMPANIES.each do |re, t|
          next unless n['title'] =~ re
          if n['title'] =~ /\b(beats|tops (estimates|expectations|forecasts)|record (profit|revenue|sales|quarter)|soars|surges|jumps|raises (guidance|forecast|outlook)|upgraded?|wins (contract|order|approval)|fda approv\w*|buyback)\b/i
            event = 'company_earnings'
            signals = [{ 'ticker' => t, 'direction' => 'long', 'confidence' => 0.6, 'reason_ru' => Lab.t('Правило: сильные результаты компании') }]
          elsif n['title'] =~ /\b(misses|plunges|tumbles|slumps|sinks|warns (of )?(lower|weak|slow)\w*|profit warning|cuts (guidance|forecast|outlook)|downgraded?|recalls?|probe|investigation|lawsuit|sued|fined|grounded|halts production|delays)\b/i
            event = 'company_news'
            signals = [{ 'ticker' => t, 'direction' => 'short', 'confidence' => 0.6, 'reason_ru' => Lab.t('Правило: негативная новость компании') }]
          end
          break unless signals.empty?
        end
      end
      cred = { 'official_statement' => 0.9, 'developing_report' => 0.65, 'analysis' => 0.5, 'rumor_unconfirmed' => 0.35 }[content_type]
      {
        # No AI: no translation, only the original-language summary
        'summary_ru' => nil, 'summary_en' => nil, 'summary_orig' => short_summary(n), 'topic' => n['topic'] || 'other',
        'event_type' => event, 'content_type' => content_type, 'credibility' => cred,
        'credibility_notes_ru' => content_type == 'rumor_unconfirmed' ? Lab.t('Неподтверждённые/предположительные формулировки') : '',
        # Keyword rules can't judge importance well: only big event types with a signal reach 4.
        'importance' => if signals.empty? then 2
                        elsif %w[armed_conflict central_bank energy_supply].include?(event) then 4
                        else 3
                        end,
        'story_key' => nil, 'story_description' => n['title'], 'signals' => signals, 'engine' => 'rules'
      }
    end
  end
end
