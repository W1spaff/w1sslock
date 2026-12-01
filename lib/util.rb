# Shared helpers: HTTP client, logging, time and text utilities.
require 'net/http'
require 'openssl'
require 'json'
require 'uri'
require 'cgi'
require 'digest'
require 'time'
require 'monitor'

module Lab
  ROOT = File.expand_path('..', __dir__)
  DATA_DIR = ENV['NEWSLAB_DATA'] || File.join(ROOT, 'data')
  UA = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 ' \
       '(KHTML, like Gecko) Chrome/120.0 Safari/537.36'

  module Log
    LOCK = Mutex.new
    LINES = []

    def self.info(msg)
      line = "#{Time.now.strftime('%H:%M:%S')}  #{msg}"
      LOCK.synchronize do
        LINES << line
        LINES.shift while LINES.size > 300
      end
      $stdout.puts line
      $stdout.flush
    end

    def self.recent(n = 80)
      LOCK.synchronize { LINES.last(n) }
    end
  end

  module Http
    module_function

    # Returns [status_code, body_string]. Never raises for HTTP errors; raises for network errors.
    def request(method, url, headers: {}, body: nil, timeout: 25, redirects: 5)
      uri = URI(url)
      http = Net::HTTP.new(uri.host, uri.port)
      http.use_ssl = uri.scheme == 'https'
      http.open_timeout = 10
      http.read_timeout = timeout
      req = method == :post ? Net::HTTP::Post.new(uri) : Net::HTTP::Get.new(uri)
      req['User-Agent'] = UA
      headers.each { |k, v| req[k] = v }
      req.body = body if body
      res = http.request(req)
      # 304 Not Modified is a Net::HTTPRedirection too, but has no Location - it is an answer, not a redirect
      if res.is_a?(Net::HTTPRedirection) && res['location'] && redirects > 0 && method == :get
        return request(:get, URI.join(url, res['location']).to_s, headers: headers, timeout: timeout,
                                                                  redirects: redirects - 1)
      end
      text = res.body.to_s.dup.force_encoding('UTF-8')
      text = text.encode('UTF-8', invalid: :replace, undef: :replace) unless text.valid_encoding?
      [res.code.to_i, text, res.to_hash]
    end

    def get_json(url, headers: {})
      code, body = request(:get, url, headers: headers)
      [code, (JSON.parse(body) rescue nil)]
    end
  end

  module Text
    module_function

    def clean(s)
      return '' if s.nil?
      s = s.to_s.gsub(/<!\[CDATA\[(.*?)\]\]>/m, '\1')
      s = CGI.unescapeHTML(s.gsub(/<[^>]+>/, ' '))
      # Some feeds encode their HTML twice (&lt;p&gt;): after decoding, strip those tags too.
      CGI.unescapeHTML(s.gsub(/<[^>]+>/, ' ')).gsub(/\s+/, ' ').strip
    end

    STOP = %w[the a an and or of to in on for with at by from as is are was were be been it its this that
              after over into amid says said will would could may might new more than up down how why what
              who about us uk eu his her their they he she not no yes
              что это как для при его она они был была были было будет после также из-за которые который
              после около более года году году чем или над под без про так уже ещё еще его ее их всех].freeze

    # Words of any alphabet; long words are cut to 5 letters so different word forms match
    # (пострадали / пострадавших, missile / missiles).
    def tokens(s)
      s.to_s.downcase.scan(/[\p{L}\p{N}]+/).reject { |w| w.size < 3 || STOP.include?(w) }
       .map { |w| w.size > 5 ? w[0, 5] : w }.uniq
    end

    def jaccard(a, b)
      return 0.0 if a.empty? || b.empty?
      (a & b).size.to_f / (a | b).size
    end
  end

  def self.now
    Time.now.utc
  end

  def self.iso(t = now)
    t.utc.iso8601
  end

  def self.parse_time(s)
    return nil if s.nil? || s.to_s.strip.empty?
    Time.parse(s.to_s).utc
  rescue ArgumentError
    nil
  end

  def self.minutes_since(iso_time)
    t = parse_time(iso_time)
    t ? (now - t) / 60.0 : Float::INFINITY
  end

  def self.id_for(s)
    Digest::SHA1.hexdigest(s.to_s)[0, 12]
  end
end

require_relative 'i18n'
