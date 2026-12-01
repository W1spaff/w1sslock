# Reader view: downloads a news article and keeps only its text, so it can be read inside the app.
# Only URLs that are already in the news feed are opened (never arbitrary addresses).
module Lab
  class Reader
    CACHE_SIZE = 150

    def initialize(store)
      @store = store
      @cache = {}
      @lock = Mutex.new
    end

    def article(news_id)
      item = @store.read { |s| s['news'].find { |n| n['id'] == news_id }&.dup }
      raise Lab.t('Новость не найдена') unless item
      cached = @lock.synchronize { @cache[news_id] }
      return cached if cached

      result = { 'id' => item['id'], 'url' => item['url'], 'source' => item['source'], 'title' => item['title'],
                 'published_at' => item['published_at'], 'analysis' => item['analysis'], 'paragraphs' => [], 'image' => nil }
      begin
        code, html = Http.request(:get, item['url'], headers: { 'Accept' => 'text/html' }, timeout: 20)
        if code == 200
          result.merge!(extract(html))
          result['title'] = item['title'] if result['title'].to_s.empty?
        else
          result['error'] = "HTTP #{code}"
        end
      rescue StandardError => e
        result['error'] = e.message
      end
      # Paywalls and script-only pages give little text: the app then shows the summary and the original link.
      result['limited'] = result['paragraphs'].sum(&:size) < 400
      @lock.synchronize do
        @cache[news_id] = result
        @cache.shift while @cache.size > CACHE_SIZE
      end
      result
    end

    private

    def extract(html)
      meta = ->(prop) { html[/<meta[^>]+(?:property|name)=["']#{prop}["'][^>]+content=["']([^"']+)/i, 1] }
      image = meta.call('og:image')
      title = Text.clean(meta.call('og:title') || html[%r{<title[^>]*>(.*?)</title>}im, 1])
      body = html.dup
      %w[script style noscript nav header footer aside form svg figure iframe button].each do |tag|
        body.gsub!(%r{<#{tag}\b.*?</#{tag}>}im, ' ')
      end
      # Prefer the <article> element when the page has one
      articles = body.scan(%r{<article\b[^>]*>(.*?)</article>}im).flatten
      scope = articles.max_by(&:size)
      scope = body if scope.nil? || scope.scan(/<p\b/i).size < 2
      paras = scope.scan(%r{<p\b[^>]*>(.*?)</p>}im).flatten.map { |p| Text.clean(p) }
      paras = paras.select { |p| p.size >= 40 && p !~ /cookie|subscribe|sign up|newsletter|all rights reserved|©/i }
      { 'title' => title, 'image' => image && image =~ %r{\Ahttps://} ? CGI.unescapeHTML(image) : nil,
        'paragraphs' => paras.uniq.first(60) }
    end
  end
end
