# Machine translation of headlines with Apple's built-in translator (the same one as in Safari and the
# Translate app), called through two macOS Shortcuts: "W1ssLock RU" and "W1ssLock EN". Free, fast, no AI.
# The AI model then only does analysis (importance, credibility, summary), not bulk translation.
require 'open3'
require 'tmpdir'

module Lab
  class Translator
    NAMES = { 'ru' => 'W1ssLock RU', 'en' => 'W1ssLock EN' }.freeze
    BATCH = 25
    SEP = "\n"

    def initialize(store)
      @store = store
      @checked = Time.at(0)
      @have = []
    end

    def name(lang)
      NAMES[lang]
    end

    # Which of the two shortcuts exist (checked once a minute).
    def available?(lang)
      if Time.now - @checked > 60
        out, _err, status = run_with_timeout(%w[shortcuts list], 20) # capture2 leaves thread errors in the log if cut off
        @have = status&.success? ? out.lines.map(&:strip) : []
        @checked = Time.now
      end
      @have.include?(NAMES[lang])
    rescue StandardError
      false
    end

    # Language of a headline: Ukrainian letters -> uk, other Cyrillic -> ru, otherwise en.
    def self.lang_of(text)
      t = text.to_s
      return 'uk' if t =~ /[іїєґІЇЄҐ]/
      return 'ru' if t =~ /\p{Cyrillic}/
      'en'
    end

    # => array of translations (same order) or nil
    def translate(texts, lang)
      return [] if texts.empty?
      Dir.mktmpdir('newslab-tr') do |dir|
        inp = File.join(dir, 'in.txt')
        out = File.join(dir, 'out.txt')
        # one headline per line; line breaks inside a headline would shift the lines
        File.write(inp, texts.map { |t| t.to_s.gsub(/\s+/, ' ').strip }.join(SEP))
        _o, err, status = run_with_timeout(['shortcuts', 'run', NAMES[lang], '-i', inp, '-o', out], 90)
        unless status&.success? && File.exist?(out)
          @store.status('translator', 'error' => err.to_s.strip[0, 200].then { |e| e.empty? ? Lab.t('Быстрая команда не ответила') : e })
          return nil
        end
        lines = File.read(out, encoding: 'UTF-8').scrub.split(/\r?\n/).map(&:strip).reject(&:empty?)
        return nil unless lines.size == texts.size # lines got merged or split: do not guess
        @store.status('translator', 'ok' => true)
        lines
      end
    end

    # Background job: translate headlines that have no translation in the app's language yet.
    # Order: what the reader is looking at (feed requests) first, then newest.
    def tick
      lang = Lab.language
      return 0 unless available?(lang)
      field = "title_#{lang}"
      todo = @store.read do |s|
        s['news'].select do |n|
          a = n['analysis']
          a && !a[field] && !a["tr_failed_#{lang}"] && Translator.lang_of(n['title']) != lang &&
            Lab.minutes_since(n['published_at']) < 48 * 60
        end.sort_by { |n| [n['analysis']['ai_priority'] ? 0 : 1, -Lab.parse_time(n['published_at']).to_i] }
         .first(BATCH).map { |n| [n['id'], n['title']] }
      end
      return 0 if todo.empty?
      result = translate(todo.map(&:last), lang)
      if result.nil? && todo.size > 1
        # retry one by one so a single odd headline does not block the rest
        result = todo.map { |_, t| (translate([t], lang) || [nil]).first }
      end
      # Nothing came back at all: the shortcut itself is not working - keep the items for later.
      return 0 if result.nil? || result.compact.empty?
      done = 0
      @store.with do |s|
        by_id = todo.each_with_index.map { |(id, _), i| [id, result[i]] }.to_h
        s['news'].each do |n|
          next unless by_id.key?(n['id']) && n['analysis']
          if by_id[n['id']].to_s.strip.empty?
            n['analysis']["tr_failed_#{lang}"] = true
          else
            n['analysis'][field] = by_id[n['id']]
            done += 1
          end
        end
      end
      done
    end

    private

    def run_with_timeout(cmd, seconds)
      Open3.popen3(*cmd) do |stdin, out, err, th|
        stdin.close
        unless th.join(seconds)
          Process.kill('TERM', th.pid) rescue nil
          return ['', Lab.t('Быстрая команда не ответила'), nil]
        end
        [out.read, err.read, th.value]
      end
    end
  end
end
