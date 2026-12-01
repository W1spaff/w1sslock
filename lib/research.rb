# Research reader: the app keeps reading free, reputable trading research (quant research blogs, central-bank
# and BIS working papers) and the local AI turns each article into a one-sentence finding, how strong the
# evidence is, and which of the app's questions it is about.
#
# Findings are NOT copied into trading rules: articles disagree, and a small local model can misread them.
# Instead every question is answered by the app's own shadow tests (lib/shadow.rb) on real prices; the
# Learning tab shows what the research says next to what the app has measured, and the trader adapts only to
# the measurements. Copyrighted books are not downloaded; only freely published articles are read.
module Lab
  class Research
    SOURCES = [
      { 'name' => 'Alpha Architect', 'url' => 'https://alphaarchitect.com/feed/' },
      { 'name' => 'Quantpedia', 'url' => 'https://quantpedia.com/feed/' },
      { 'name' => 'CXO Advisory', 'url' => 'https://www.cxoadvisory.com/feed/' },
      { 'name' => 'Federal Reserve (FEDS Notes)', 'url' => 'https://www.federalreserve.gov/feeds/feds_notes.xml' },
      { 'name' => 'ECB working papers', 'url' => 'https://www.ecb.europa.eu/rss/wppub.html' },
      { 'name' => 'BIS working papers', 'url' => 'https://www.bis.org/doclist/wppubls.rss' },
      { 'name' => 'Klement on Investing', 'url' => 'https://klementoninvesting.substack.com/feed' },
      { 'name' => 'Robot Wealth', 'url' => 'https://robotwealth.com/feed/' },
      { 'name' => 'QuantInsti', 'url' => 'https://blog.quantinsti.com/rss/' },
      { 'name' => 'Jonathan Kinlay', 'url' => 'https://jonathankinlay.com/feed/' },
      # academic preprints on trading and markets
      { 'name' => 'arXiv: Trading & Market Microstructure', 'url' => 'https://rss.arxiv.org/rss/q-fin.TR' },
      { 'name' => 'arXiv: Statistical Finance', 'url' => 'https://rss.arxiv.org/rss/q-fin.ST' },
      { 'name' => 'arXiv: Portfolio Management', 'url' => 'https://rss.arxiv.org/rss/q-fin.PM' },
      { 'name' => 'arXiv: Computational Finance', 'url' => 'https://rss.arxiv.org/rss/q-fin.CP' },
      { 'name' => 'NBER working papers', 'url' => 'https://www.nber.org/rss/new.xml' },
      { 'name' => 'CEPR VoxEU', 'url' => 'https://cepr.org/rss/vox-content' },
      # central banks
      { 'name' => 'New York Fed (Liberty Street)', 'url' => 'https://libertystreeteconomics.newyorkfed.org/feed/' },
      { 'name' => 'Federal Reserve working papers', 'url' => 'https://www.federalreserve.gov/feeds/working_papers.xml' },
      { 'name' => 'Federal Reserve (international papers)', 'url' => 'https://www.federalreserve.gov/feeds/ifdp.xml' },
      { 'name' => 'Bank of England (Bank Underground)', 'url' => 'https://bankunderground.co.uk/feed/' },
      { 'name' => 'ECB blog', 'url' => 'https://www.ecb.europa.eu/rss/blog.html' },
      { 'name' => 'BIS Financial Stability Institute', 'url' => 'https://www.bis.org/doclist/bis_fsi_publs.rss' },
      # practitioners' research
      { 'name' => 'Quantocracy (quant blogs)', 'url' => 'https://quantocracy.com/feed/' },
      { 'name' => 'Bespoke Investment Group', 'url' => 'https://www.bespokepremium.com/feed/' },
      { 'name' => 'Verdad', 'url' => 'https://www.verdadcap.com/archive?format=rss' },
      { 'name' => 'Allocate Smartly', 'url' => 'https://www.allocatesmartly.com/feed/' },
      { 'name' => 'Price Action Lab', 'url' => 'https://www.priceactionlab.com/Blog/feed/' },
      { 'name' => 'Systematic Individual Investor', 'url' => 'https://systematicindividualinvestor.com/feed/' },
      { 'name' => 'Hussman Funds', 'url' => 'https://www.hussmanfunds.com/feed/' },
      { 'name' => 'Abnormal Returns', 'url' => 'https://abnormalreturns.com/feed/' },
      { 'name' => 'Apricitas Economics', 'url' => 'https://www.apricitas.io/feed' },
      { 'name' => 'Net Interest', 'url' => 'https://www.netinterest.co/feed' },
      { 'name' => 'Market Sentiment', 'url' => 'https://marketsentiment.substack.com/feed' },
      { 'name' => 'Matt Levine (Bloomberg Opinion)', 'url' => 'https://www.bloomberg.com/opinion/authors/ARbTQlRLRjE/matthew-s-levine.rss' }
    ].freeze

    # Principles already built into the trading rules (from research read while building the app)
    FOUNDATIONS = [
      { 'ru' => 'Новости попадают в цену за минуты: после сюжета на CNBC основная реакция цены — в первые 1–5 минут.',
        'en' => 'News is priced in within minutes: after a CNBC report most of the price reaction happens in the first 1–5 minutes.',
        'source' => 'Busse & Green (2002), Journal of Financial Economics', 'used' => 'Сигнал старше 45 мин не торгуется; вход отменяется, если цена уже сдвинулась на 1,5%' },
      { 'ru' => 'Около 97% тех, кто торговал внутри дня 300+ дней, потеряли деньги.',
        'en' => 'About 97% of people who day-traded for 300+ days lost money.',
        'source' => 'Chague, De-Losso & Giovannetti (2019), «Day Trading for a Living?»', 'used' => 'Дневной лимит убытка, лимит сделок, только виртуальные деньги' },
      { 'ru' => 'Частая торговля снижает доходность частных инвесторов из-за издержек и самоуверенности.',
        'en' => 'Frequent trading lowers individual investors’ returns because of costs and overconfidence.',
        'source' => 'Barber & Odean (2000), Journal of Finance', 'used' => 'Комиссия и спред учитываются в каждой сделке и тесте' },
      { 'ru' => 'Негативный тон прессы ненадолго давит на цены, а затем движение частично разворачивается.',
        'en' => 'Negative press tone briefly pushes prices down, then the move partly reverses.',
        'source' => 'Tetlock (2007), Journal of Finance', 'used' => 'Короткое удержание; теневые тесты сравнивают 5, 15, 30 и 60 минут' },
      { 'ru' => 'После заметных новостей о компании цена дрейфует в ту же сторону, а после резких движений без новостей — разворачивается.',
        'en' => 'After notable company news prices drift the same way; after sharp moves without news they reverse.',
        'source' => 'Chan (2003), Journal of Financial Economics', 'used' => 'Торгуются только новости с источником; тесты проверяют дрейф' },
      { 'ru' => 'После неожиданных отчётов о прибыли цена неделями продолжает двигаться в сторону сюрприза.',
        'en' => 'After surprising earnings reports prices keep moving in the direction of the surprise for weeks.',
        'source' => 'Bernard & Thomas (1989), Journal of Accounting Research', 'used' => 'В день отчёта компания не торгуется по другим новостям' }
    ].freeze

    # Trading-related words: such articles are read by the AI first
    PRIORITY = /\b(news|trading|trader|momentum|reversal|drift|earnings|announcement|volatility|sentiment|intraday|stop.?loss|risk|returns?|backtest|factor|anomal\w*|liquidity|order flow|market impact|high.?frequency|event study|stock|equity|crypto|bitcoin|options?)\b/i

    # Questions the app can check on its own data (see Shadow#evidence)
    QUESTIONS = {
      'priced_in' => 'Новости учитываются в цене за минуты — поздний вход не работает',
      'verification' => 'Подтверждение вторым источником делает сигнал точнее',
      'drift' => 'После новости цена продолжает движение (дрейф)',
      'reversal' => 'Первая реакция на новость часто разворачивается',
      'risk' => 'Размер риска, стоп-лосс и просадки',
      'costs' => 'Издержки и частая торговля съедают доход',
      'volatility' => 'Поведение рынка в панике и при высокой волатильности',
      'other' => 'Другое о рынках и торговле',
      'not_relevant' => 'Не про торговлю'
    }.freeze

    FETCH_EVERY = 3600 # every hour
    KEEP = 1500

    PROMPT = <<~P.freeze
      You read one article about markets or trading research for a news-trading app. Reply with JSON only.
      finding_ru: the article's main finding in ONE plain Russian sentence (no hype, keep numbers it gives).
      finding_en: the same in English.
      question: which question it is mainly about:
        priced_in (how fast news is priced in), verification (value of confirming news), drift (moves continue
        after news/earnings), reversal (first reaction reverses), risk (position size, stop loss, drawdowns),
        costs (fees, turnover, overtrading), volatility (markets in panic / high volatility), other (other market
        or trading topic), not_relevant (not about markets).
      evidence: strong (large data study, many years/markets), medium (one study or backtest), weak (small sample,
        anecdote), opinion (no data).
      Use only what the text says. If the text is too short to tell, say so in finding and use evidence "opinion".
    P

    SCHEMA = {
      'type' => 'object',
      'properties' => {
        'finding_ru' => { 'type' => 'string' }, 'finding_en' => { 'type' => 'string' },
        'question' => { 'type' => 'string', 'enum' => QUESTIONS.keys },
        'evidence' => { 'type' => 'string', 'enum' => %w[strong medium weak opinion] }
      },
      'required' => %w[finding_ru finding_en question evidence], 'additionalProperties' => false
    }.freeze

    def initialize(store)
      @store = store
    end

    # Download new articles (every hour), all sources in parallel so one slow site does not hold up the rest.
    def fetch(force: false)
      last = @store.read { |s| (s['research'] || {})['fetched_at'] }
      return 0 if !force && last && Lab.minutes_since(last) * 60 < FETCH_EVERY
      found = []
      lock = Mutex.new
      SOURCES.map do |src|
        Thread.new do
          code, xml = Http.request(:get, src['url'], timeout: 20)
          items = code == 200 ? parse(xml, src) : []
          lock.synchronize { found.concat(items) }
        rescue StandardError
          nil
        end
      end.each(&:join)
      found.sort_by! { |f| f['published_at'] }
      added = 0
      @store.with do |s|
        r = (s['research'] ||= { 'items' => [] })
        have = r['items'].map { |x| x['id'] }
        found.each do |f|
          next if have.include?(f['id'])
          have << f['id'] # the same article can come from two feeds
          r['items'] << f
          added += 1
        end
        r['items'] = r['items'].sort_by { |x| x['published_at'] }.last(KEEP)
        r['fetched_at'] = Lab.iso
      end
      Log.info(Lab.t('Исследования: +{n} новых статей', n: added)) if added > 0
      added
    end

    # Analyse one article with the AI (called only when there is no news waiting). => 1 or 0
    def analyse_one
      return 0 unless LLM.available?(@store)
      item = @store.read do |s|
        todo = ((s['research'] || {})['items'] || []).select { |x| x['question'].nil? && !x['failed'] }
        # trading-related titles first, newest first
        todo.max_by { |x| [x['title'].to_s =~ PRIORITY ? 1 : 0, x['published_at'].to_s] }&.dup
      end
      return 0 unless item
      user = "Source: #{item['source']}\nTitle: #{item['title']}\n\n#{item['text'].to_s[0, 2000]}" # shorter input = faster answer
      begin
        a = JSON.parse(LLM.ask(@store, system: PROMPT, user: user, schema: SCHEMA, effort: 'low', max_tokens: 1200))
        a['finding_ru'] = nil if a['finding_ru'].to_s =~ /\p{Han}|\p{Hiragana}|\p{Katakana}/ # small models sometimes drift into Chinese
        save(item['id'], a.slice('finding_ru', 'finding_en', 'question', 'evidence').merge('analysed_at' => Lab.iso))
      rescue StandardError
        save(item['id'], 'failed' => true)
      end
      1
    end

    def list(limit = 40)
      @store.read do |s|
        items = ((s['research'] || {})['items'] || []).reverse
        items.select { |x| x['question'] && x['question'] != 'not_relevant' }.first(limit).map { |x| x.reject { |k, _| k == 'text' } }
      end
    end

    # Whole library for the Learning tab: filters by source, question, evidence, text; newest first
    def library(f = {})
      q = f['q'].to_s.downcase.strip
      @store.read do |s|
        items = ((s['research'] || {})['items'] || []).reverse
        items = items.select { |x| x['source'] == f['source'] } if f['source'].to_s != ''
        items = items.select { |x| x['question'] == f['question'] } if f['question'].to_s != ''
        items = items.select { |x| x['evidence'] == f['evidence'] } if f['evidence'].to_s != ''
        items = items.select { |x| x['question'] && x['question'] != 'not_relevant' } if f['read'] == 'relevant'
        items = items.select { |x| x['question'].nil? && !x['failed'] } if f['read'] == 'waiting'
        items = items.select { |x| "#{x['title']} #{x['finding_ru']} #{x['finding_en']} #{x['source']}".downcase.include?(q) } unless q.empty?
        { 'total' => items.size, 'items' => items.first((f['limit'] || 100).to_i).map { |x| x.reject { |k, _| k == 'text' } } }
      end
    end

    def by_source
      @store.read do |s|
        ((s['research'] || {})['items'] || []).group_by { |x| x['source'] }.map do |k, v|
          { 'source' => k, 'articles' => v.size, 'read' => v.count { |x| x['question'] }, 'relevant' => v.count { |x| x['question'] && x['question'] != 'not_relevant' },
            'latest' => v.map { |x| x['published_at'] }.max }
        end.sort_by { |x| -x['articles'] }
      end
    end

    def counts
      @store.read do |s|
        items = ((s['research'] || {})['items'] || [])
        by = items.group_by { |x| x['question'] }.map { |k, v| [k, v.size] }.to_h
        { 'total' => items.size, 'analysed' => items.count { |x| x['question'] }, 'by_question' => by,
          'sources' => SOURCES.map { |x| x['name'] }, 'fetched_at' => (s['research'] || {})['fetched_at'] }
      end
    end

    private

    def parse(xml, src)
      blocks = xml.scan(%r{<item[\s>].*?</item>}m)
      blocks = xml.scan(%r{<entry[\s>].*?</entry>}m) if blocks.empty?
      blocks.first(15).map do |b|
        title = Text.clean(b[%r{<title[^>]*>(.*?)</title>}m, 1])
        link = Text.clean(b[%r{<link[^>]*>(.*?)</link>}m, 1] || b[/<link[^>]+href="([^"]+)"/, 1])
        next if title.empty? || link.empty?
        body = b[%r{<content:encoded[^>]*>(.*?)</content:encoded>}m, 1] || b[%r{<description[^>]*>(.*?)</description>}m, 1] ||
               b[%r{<summary[^>]*>(.*?)</summary>}m, 1] || b[%r{<content[^>]*>(.*?)</content>}m, 1]
        date = b[%r{<pubDate>(.*?)</pubDate>}m, 1] || b[%r{<dc:date>(.*?)</dc:date>}m, 1] ||
               b[%r{<updated>(.*?)</updated>}m, 1] || b[%r{<published>(.*?)</published>}m, 1]
        { 'id' => Lab.id_for(link), 'source' => src['name'], 'title' => title, 'url' => link,
          'published_at' => Lab.iso(Lab.parse_time(date) || Lab.now), 'text' => Text.clean(body.to_s)[0, 3500] }
      end.compact
    end

    def save(id, fields)
      @store.with do |s|
        x = (s['research'] || {})['items'].to_a.find { |i| i['id'] == id }
        x&.merge!(fields)
      end
    end
  end
end
