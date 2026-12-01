# Checks that every translatable text has an English version.
# Run: ruby test/i18n_test.rb
ROOT = File.expand_path('..', __dir__)
require_relative '../lib/util'

$fail = 0
def check(name, cond, extra = nil)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  puts "      missing: #{extra.first(15).join(' | ')}" if !cond && extra
  $fail += 1 unless cond
end

read = ->(path) { File.read(File.join(ROOT, path), encoding: 'UTF-8') }

# ---------------------------------------------------------------- server side
ruby_src = (Dir[File.join(ROOT, 'lib/*.rb')] + [File.join(ROOT, 'server.rb')]).map { |f| File.read(f, encoding: 'UTF-8') }.join("\n")
                                                                       .lines.reject { |l| l.strip.start_with?('#') }.join
server_keys = ruby_src.scan(/Lab\.t\('((?:[^'\\]|\\.)*)'/).flatten.uniq
missing = server_keys.reject { |k| Lab::EN_TEXT.key?(k) }
check "server: all #{server_keys.size} Lab.t texts have English", missing.empty?, missing

# dynamic keys passed through Lab.t(variable): statuses, exit reasons, rule labels, directions
dynamic = %w[Официальный\ источник рост падение тейк-профит стоп-лосс время\ вышло нейтрально ▲\ рост ▼\ падение]
dynamic += ruby_src.scan(/\[(?:0\.0|0\.25|0\.5|1\.0|\[1\.0 \+ avg, 2\.0\]\.min), '([^']+)'\]/).flatten
missing = dynamic.uniq.reject { |k| Lab::EN_TEXT.key?(k) }
check 'server: statuses, exit reasons and rule labels have English', missing.empty?, missing

Lab.language = 'en'
check 'English text with parameters', Lab.t('За сегодня: {pnl} ({n} сделок)', pnl: '+3.90 €', n: 3) == 'Today: +3.90 € (3 trades)'
Lab.language = 'ru'
check 'Russian stays unchanged', Lab.t('За сегодня: {pnl} ({n} сделок)', pnl: '+3,90 €', n: 3) == 'За сегодня: +3,90 € (3 сделок)'

# ---------------------------------------------------------------- page
dict_src = read.call('public/i18n.js')
en_keys = dict_src.scan(/'((?:[^'\\]|\\.)*)':\s*'/).flatten.map { |k| k.gsub("\\'", "'").gsub('\\n', "\n") }
js = %w[app.js finance.js market.js stats.js news.js search.js terminal.js mt.js access.js books.js lab.js strategies.js].map { |f| read.call("public/#{f}") }.join("\n")
js_keys = js.scan(/(?<![\w.$])T\('((?:[^'\\]|\\.)*)'/).flatten.map { |k| k.gsub("\\'", "'").gsub('\\n', "\n") }.uniq
missing = js_keys.reject { |k| en_keys.include?(k) }
check "page scripts: all #{js_keys.size} T() texts have English", missing.empty?, missing

html = (read.call('public/index.html') + read.call('public/mt.html') + read.call('public/login.html')).gsub(%r{<script.*?</script>}m, '')
html_texts = html.scan(/>([^<>]*\p{Cyrillic}[^<>]*)</).flatten.map { |t| CGI.unescapeHTML(t.gsub(/\s+/, ' ').strip) } +
             html.scan(/(?:placeholder|title|aria-label)="([^"]*\p{Cyrillic}[^"]*)"/).flatten
missing = html_texts.uniq.reject { |k| en_keys.include?(k) }
check "page: all #{html_texts.uniq.size} texts have English", missing.empty?, missing

# Russian strings used as whole table cells / labels in scripts (translated automatically on screen)
# (the regex also catches the gap between two quoted values, e.g. "', финансы: '" in a word map - skip those)
literals = js.scan(/'([^'\n]*\p{Cyrillic}[^'\n]*)'/).flatten.uniq.reject { |s| s.include?('<') || s =~ /\{\w+\}/ || s =~ /\A,\s*[\p{L}_]+:\s*\z/ ||
                                                                                                       s.start_with?('/') } # typed commands like /новости (each also has an English spelling)
              .map { |s| s.gsub('\\n', "\n") }
PROPER_NAMES = ['Укрінформ', 'Українська правда', 'Економічна правда'].freeze # source names, never translated
missing = literals.reject { |k| en_keys.include?(k) || en_keys.include?(k.strip) || PROPER_NAMES.include?(k) }
check "page scripts: all #{literals.size} plain texts have English", missing.empty?, missing

categories = ruby_src[/CATEGORIES = \[(.*?)\]\.freeze/m, 1].scan(/'([^']+)'/).flatten
missing = categories.reject { |k| en_keys.include?(k) }
check "finance: all #{categories.size} categories have English", missing.empty?, missing

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
