# News collection from an allowlist of qualified sources only.
#
# Tier 1 = official primary sources (central banks, regulators, statistics agencies).
# Tier 2 = established newsrooms with editorial standards and corrections policies.
# "owner" groups outlets of the same company, so WSJ + MarketWatch count as ONE source
# when checking whether a story is independently confirmed.
module Lab
  BASE_SOURCES = [
    { 'id' => 'fed',        'name' => 'Federal Reserve',          'owner' => 'fed',       'tier' => 1, 'url' => 'https://www.federalreserve.gov/feeds/press_all.xml' },
    { 'id' => 'ecb',        'name' => 'European Central Bank',    'owner' => 'ecb',       'tier' => 1, 'url' => 'https://www.ecb.europa.eu/rss/press.html' },
    { 'id' => 'sec',        'name' => 'U.S. SEC',                 'owner' => 'sec',       'tier' => 1, 'url' => 'https://www.sec.gov/news/pressreleases.rss' },
    { 'id' => 'boe',        'name' => 'Bank of England',          'owner' => 'boe',       'tier' => 1, 'url' => 'https://www.bankofengland.co.uk/rss/news' },
    { 'id' => 'eia',        'name' => 'U.S. Energy Information Administration', 'owner' => 'eia', 'tier' => 1, 'url' => 'https://www.eia.gov/rss/todayinenergy.xml' },
    { 'id' => 'wsj_mkts',   'name' => 'Wall Street Journal',      'owner' => 'dowjones',  'tier' => 2, 'url' => 'https://feeds.content.dowjones.io/public/rss/RSSMarketsMain' },
    { 'id' => 'wsj_world',  'name' => 'Wall Street Journal',      'owner' => 'dowjones',  'tier' => 2, 'url' => 'https://feeds.content.dowjones.io/public/rss/RSSWorldNews' },
    { 'id' => 'mw',         'name' => 'MarketWatch',              'owner' => 'dowjones',  'tier' => 2, 'url' => 'https://feeds.content.dowjones.io/public/rss/mw_topstories' },
    { 'id' => 'ft',         'name' => 'Financial Times',          'owner' => 'ft',        'tier' => 2, 'url' => 'https://www.ft.com/rss/home' },
    { 'id' => 'bbc_biz',    'name' => 'BBC',                      'owner' => 'bbc',       'tier' => 2, 'url' => 'https://feeds.bbci.co.uk/news/business/rss.xml' },
    { 'id' => 'bbc_world',  'name' => 'BBC',                      'owner' => 'bbc',       'tier' => 2, 'url' => 'https://feeds.bbci.co.uk/news/world/rss.xml' },
    { 'id' => 'cnbc',       'name' => 'CNBC',                     'owner' => 'cnbc',      'tier' => 2, 'url' => 'https://www.cnbc.com/id/100003114/device/rss/rss.html' },
    { 'id' => 'cnbc_world', 'name' => 'CNBC',                     'owner' => 'cnbc',      'tier' => 2, 'url' => 'https://www.cnbc.com/id/100727362/device/rss/rss.html' },
    { 'id' => 'nyt_biz',    'name' => 'New York Times',           'owner' => 'nyt',       'tier' => 2, 'url' => 'https://rss.nytimes.com/services/xml/rss/nyt/Business.xml' },
    { 'id' => 'nyt_world',  'name' => 'New York Times',           'owner' => 'nyt',       'tier' => 2, 'url' => 'https://rss.nytimes.com/services/xml/rss/nyt/World.xml' },
    { 'id' => 'npr',        'name' => 'NPR',                      'owner' => 'npr',       'tier' => 2, 'url' => 'https://feeds.npr.org/1006/rss.xml' },
    { 'id' => 'economist',  'name' => 'The Economist',            'owner' => 'economist', 'tier' => 2, 'url' => 'https://www.economist.com/finance-and-economics/rss.xml' },
    { 'id' => 'dw',         'name' => 'Deutsche Welle',           'owner' => 'dw',        'tier' => 2, 'url' => 'https://rss.dw.com/rdf/rss-en-all' },
    { 'id' => 'dw_biz',     'name' => 'Deutsche Welle',           'owner' => 'dw',        'tier' => 2, 'url' => 'https://rss.dw.com/rdf/rss-en-bus' },
    { 'id' => 'france24',   'name' => 'France 24',                'owner' => 'fmm',       'tier' => 2, 'url' => 'https://www.france24.com/en/rss' },
    { 'id' => 'aljazeera',  'name' => 'Al Jazeera',               'owner' => 'aljazeera', 'tier' => 2, 'url' => 'https://www.aljazeera.com/xml/rss/all.xml' },
    { 'id' => 'npr_world',  'name' => 'NPR',                      'owner' => 'npr',       'tier' => 2, 'url' => 'https://feeds.npr.org/1004/rss.xml' },
    { 'id' => 'kyivind',    'name' => 'Kyiv Independent',         'owner' => 'kyivindependent', 'tier' => 2, 'url' => 'https://kyivindependent.com/news-archive/rss/' },
    { 'id' => 'ukrinform',  'name' => 'Укрінформ',                'owner' => 'ukrinform', 'tier' => 2, 'url' => 'https://www.ukrinform.ua/rss/block-lastnews' },
    { 'id' => 'up',         'name' => 'Українська правда',        'owner' => 'up',        'tier' => 2, 'url' => 'https://www.pravda.com.ua/rss/view_news/' },
    { 'id' => 'epravda',    'name' => 'Економічна правда',        'owner' => 'up',        'tier' => 2, 'url' => 'https://www.epravda.com.ua/rss/' },
    { 'id' => 'bbc_tech',   'name' => 'BBC',                      'owner' => 'bbc',       'tier' => 2, 'url' => 'https://feeds.bbci.co.uk/news/technology/rss.xml' },
    { 'id' => 'bbc_sci',    'name' => 'BBC',                      'owner' => 'bbc',       'tier' => 2, 'url' => 'https://feeds.bbci.co.uk/news/science_and_environment/rss.xml' },
    { 'id' => 'verge',      'name' => 'The Verge',                'owner' => 'voxmedia',  'tier' => 2, 'url' => 'https://www.theverge.com/rss/index.xml' },
    { 'id' => 'techcrunch', 'name' => 'TechCrunch',               'owner' => 'techcrunch', 'tier' => 2, 'url' => 'https://techcrunch.com/feed/' }
  ].freeze

  # Plus ~200 more feeds checked to work (lib/feeds.json). Tier 3 = aggregators, blogs and think tanks:
  # shown in the feed, but they can never confirm an event on their own.
  SOURCES = (BASE_SOURCES + JSON.parse(File.read(File.join(__dir__, 'feeds.json'), encoding: 'UTF-8'))).freeze

  # Publishers accepted from Finnhub's news feed (needs a Finnhub key). Everything else is dropped.
  FINNHUB_ALLOWED = {
    'reuters' => ['Reuters', 'reuters'], 'bloomberg' => ['Bloomberg', 'bloomberg'],
    'cnbc' => ['CNBC', 'cnbc'], 'marketwatch' => ['MarketWatch', 'dowjones'],
    'wsj' => ['Wall Street Journal', 'dowjones'], 'financial times' => ['Financial Times', 'ft'],
    'associated press' => ['Associated Press', 'ap'], 'ap news' => ['Associated Press', 'ap']
  }.freeze

  # Default topic of each feed (the AI may pick a better one per item).
  FEED_TOPIC = {
    'fed' => 'economy', 'ecb' => 'economy', 'sec' => 'markets', 'boe' => 'economy', 'eia' => 'energy',
    'wsj_mkts' => 'markets', 'wsj_world' => 'world', 'mw' => 'markets', 'ft' => 'economy', 'bbc_biz' => 'economy',
    'bbc_world' => 'world', 'cnbc' => 'markets', 'cnbc_world' => 'world', 'nyt_biz' => 'business', 'nyt_world' => 'world',
    'npr' => 'economy', 'economist' => 'economy', 'dw' => 'world', 'dw_biz' => 'economy', 'france24' => 'world',
    'aljazeera' => 'world', 'npr_world' => 'world', 'kyivind' => 'ukraine', 'ukrinform' => 'ukraine', 'up' => 'ukraine',
    'epravda' => 'economy', 'bbc_tech' => 'technology', 'bbc_sci' => 'science_health', 'verge' => 'technology',
    'techcrunch' => 'technology'
  }.freeze

  # Topic from keywords in the headline (first match wins), else the feed's default.
  TOPIC_WORDS = [
    ['crypto', /bitcoin|crypto|ethereum|stablecoin|blockchain|біткоїн|крипт/i],
    ['ukraine', /ukrain|kyiv|zelensk|україн|київ|зеленськ|одес|харків|запоріж|дніпр|львів|генштаб|зсу/i],
    ['energy', /\boil\b|opec|crude|natural gas|\blng\b|pipeline|electricity|power grid|нафт|газ\b|енерг|електро/i],
    ['markets', /stocks?\b|shares|nasdaq|s&p|dow jones|wall street|bond yields?|treasur|ipo\b|біржа|акці|облігац/i],
    ['economy', /inflation|interest rate|central bank|federal reserve|\bfed\b|\becb\b|gdp|recession|tariff|unemployment|інфляц|ставк|нбу|ввп|економік|бюджет/i],
    ['technology', /\bai\b|artificial intelligence|openai|anthropic|nvidia|apple|google|microsoft|chip|semiconductor|software|smartphone|штучн|технолог/i],
    ['science_health', /vaccine|virus|outbreak|disease|health|hospital|nasa|space|climate|scientist|вакцин|здоров|лікар|клімат/i],
    ['politics', /election|parliament|president|prime minister|minister|senate|congress|vote|вибор|парламент|верховна рада|президент|прем.?єр|міністр/i]
  ].freeze
  SOURCE_TOPIC = {
    'Federal Reserve' => 'economy', 'European Central Bank' => 'economy', 'U.S. SEC' => 'markets', 'Bank of England' => 'economy',
    'U.S. Energy Information Administration' => 'energy', 'Wall Street Journal' => 'markets', 'MarketWatch' => 'markets',
    'Financial Times' => 'economy', 'CNBC' => 'markets', 'The Economist' => 'economy', 'Kyiv Independent' => 'ukraine',
    'Укрінформ' => 'ukraine', 'Українська правда' => 'ukraine', 'Економічна правда' => 'economy', 'The Verge' => 'technology',
    'TechCrunch' => 'technology', 'Reuters' => 'markets', 'Bloomberg' => 'markets'
  }.freeze

  def self.guess_topic(title, default = nil)
    TOPIC_WORDS.each { |topic, re| return topic if title.to_s =~ re }
    default || 'world'
  end

  class NewsCollector
    KEEP_HOURS = 48

    def initialize(store)
      @store = store
    end

    # 24 parallel downloads; feeds that did not change since last time answer "304 Not Modified" (no download).
    def run_once
      items = []
      feed_status = {}
      lock = Mutex.new
      queue = Queue.new
      SOURCES.each { |src| queue << src }
      Array.new(24) do
        Thread.new do
          while (src = (queue.pop(true) rescue nil))
            begin
              fetched = fetch_rss(src)
              lock.synchronize { items.concat(fetched); feed_status[src['id']] = 'ok' }
            rescue StandardError => e
              lock.synchronize { feed_status[src['id']] = "ошибка: #{e.message}" }
            end
          end
        end
      end.each(&:join)
      items.concat(fetch_finnhub)
      added = merge(items)
      @store.status('news', 'added' => added, 'feeds' => feed_status)
      Log.info(Lab.t('Новости: +{n} новых', n: added)) if added > 0
      added
    end

    private

    def fetch_rss(src)
      @cache_headers ||= {}
      headers = { 'Accept' => 'application/rss+xml, application/xml, text/xml' }
      prev = @cache_headers[src['id']] || {}
      headers['If-None-Match'] = prev[:etag] if prev[:etag]
      headers['If-Modified-Since'] = prev[:modified] if prev[:modified]
      code, xml, resp = Http.request(:get, src['url'], headers: headers, timeout: 20)
      return [] if code == 304
      raise "HTTP #{code}" unless code == 200
      resp ||= {}
      @cache_headers[src['id']] = { etag: Array(resp['etag']).first, modified: Array(resp['last-modified']).first }
      blocks = xml.scan(%r{<item[\s>].*?</item>}m)
      blocks = xml.scan(%r{<entry[\s>].*?</entry>}m) if blocks.empty?
      blocks.first(60).map do |b|
        title = Text.clean(b[%r{<title[^>]*>(.*?)</title>}m, 1])
        link = b[%r{<link[^>]*>(.*?)</link>}m, 1] || b[/<link[^>]+href="([^"]+)"/, 1]
        link = Text.clean(link)
        date = b[%r{<pubDate>(.*?)</pubDate>}m, 1] || b[%r{<dc:date>(.*?)</dc:date>}m, 1] ||
               b[%r{<updated>(.*?)</updated>}m, 1] || b[%r{<published>(.*?)</published>}m, 1]
        desc = Text.clean(b[%r{<description[^>]*>(.*?)</description>}m, 1] || b[%r{<summary[^>]*>(.*?)</summary>}m, 1])
        next if title.empty? || link.empty?
        build(src['name'], src['owner'], src['tier'], title, desc, link, Lab.parse_time(date), src['topic'] || FEED_TOPIC[src['id']] || 'world')
      end.compact
    end

    def fetch_finnhub
      key = @store.config['finnhub_key']
      return [] if key.to_s.empty?
      code, data = Http.get_json('https://finnhub.io/api/v1/news?category=general',
                                 headers: { 'X-Finnhub-Token' => key })
      return [] unless code == 200 && data.is_a?(Array)
      data.map do |n|
        match = FINNHUB_ALLOWED.find { |k, _| n['source'].to_s.downcase.include?(k) }
        next unless match
        name, owner = match[1]
        build(name, owner, 2, Text.clean(n['headline']), Text.clean(n['summary']), n['url'].to_s, nil, 'markets', 
              n['datetime'] ? Time.at(n['datetime'].to_i).utc : nil)
      end.compact
    rescue StandardError
      []
    end

    def build(name, owner, tier, title, desc, url, published, topic = 'world', published2 = nil)
      published ||= published2
      published ||= Lab.now
      # Some sites date items by the event (a talk next week) or have a wrong clock - never let news come "from the future"
      published = Lab.now if published > Lab.now
      {
        'id' => Lab.id_for(url), 'source' => name, 'owner' => owner, 'tier' => tier,
        'title' => title, 'summary' => desc[0, 600], 'url' => url, 'topic' => Lab.guess_topic(title, topic),
        'published_at' => Lab.iso(published), 'fetched_at' => Lab.iso,
        'analysis' => nil, 'verification' => nil
      }
    end

    def merge(items)
      cutoff = Lab.now - KEEP_HOURS * 3600
      @store.with do |s|
        known = s['news'].map { |n| n['id'] }.each_with_object({}) { |id, h| h[id] = true }
        titles = s['news'].map { |n| [n['owner'], n['title'].downcase] }.each_with_object({}) { |k, h| h[k] = true }
        added = 0
        items.each do |it|
          next if known[it['id']] || titles[[it['owner'], it['title'].downcase]]
          next if Lab.parse_time(it['published_at']) < cutoff
          known[it['id']] = true
          titles[[it['owner'], it['title'].downcase]] = true
          s['news'] << it
          added += 1
        end
        s['news'].select! { |n| Lab.parse_time(n['published_at']) >= cutoff }
        s['news'].sort_by! { |n| n['published_at'] }
        added
      end
    end
  end
end
