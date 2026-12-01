# Two-stage analysis: instant keyword pass for every item, then the AI improves one report per event.
# The AI is faked here (no Ollama needed). Run: ruby test/ai_pass_test.rb
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-ai-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/news'
require_relative '../lib/analyzer'
require_relative '../lib/verifier'
require_relative '../lib/trader'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end

$asked = []
module Lab
  module LLM
    class << self
      def available?(_store)
        true
      end

      def local?(_store)
        true
      end

      def ask(_store, system:, user:, schema: nil, effort: 'medium', max_tokens: 16_000)
        items = JSON.parse(user[/News items:\n(.*)\z/m, 1])
        $asked << items.map { |i| i['id'] }
        JSON.generate('items' => items.map do |i|
          { 'id' => i['id'], 'summary_ru' => "Кратко: #{i['title']}", 'summary_en' => "Brief: #{i['title']}",
            'topic' => 'economy', 'importance' => 3, 'content_type' => 'confirmed_fact', 'credibility' => 0.9 }
        end)
      end
    end
  end
end

store = Lab::Store.new
store.update_config('ai_engine' => 'local')
learner = Lab::Learner.new(store)
analyzer = Lab::Analyzer.new(store, learner)
verifier = Lab::Verifier.new(store)

def item(source, owner, tier, title, minutes_ago)
  { 'id' => Lab.id_for(source + title), 'source' => source, 'owner' => owner, 'tier' => tier, 'title' => title, 'summary' => '',
    'url' => "https://example.test/#{Lab.id_for(title)}", 'published_at' => Lab.iso(Lab.now - minutes_ago * 60),
    'fetched_at' => Lab.iso, 'analysis' => nil, 'verification' => nil, 'topic' => 'world' }
end
store.with do |s|
  s['news'] += [
    item('BBC', 'bbc', 2, 'Central bank raises interest rates in surprise move', 5),
    item('CNBC', 'cnbc', 2, 'Central bank raises interest rates in a surprise move today', 4),
    item('Federal Reserve', 'fed', 1, 'Federal Reserve statement on banking supervision', 30),
    item('NPR', 'npr', 2, 'Local bakery wins national award', 2),
    item('BBC', 'bbc', 2, 'Old story about a museum', 600)
  ]
end

n = analyzer.quick_pass
all = store.read { |s| s['news'].map(&:dup) }
check 'stage 1: every item analysed instantly', n == 5 && all.all? { |x| x['analysis'] && x['analysis']['engine'] == 'rules' }
check 'fresh items queued for AI, old ones not', all.count { |x| x['analysis']['ai_pending'] } == 4 &&
  !all.find { |x| x['title'].include?('museum') }['analysis']['ai_pending']

verifier.run_once
analyzer.ai_pass
asked = $asked.flatten
ids = ->(word) { all.select { |x| x['title'].include?(word) }.map { |x| x['id'] } }
check 'AI got one report per event (two outlets, same event -> one request)', (asked & ids.call('interest rates')).size == 1
check 'important and official items asked before routine ones', asked.index(ids.call('Federal Reserve').first) < asked.index(ids.call('bakery').first) &&
  asked.index((ids.call('interest rates') & asked).first) < asked.index(ids.call('bakery').first)
after = store.read { |s| s['news'].map(&:dup) }
fed = after.find { |x| x['title'].include?('Federal Reserve') }
check 'AI result replaces the quick one, in both languages', fed['analysis']['engine'] == 'local' &&
  fed['analysis']['summary_ru'].start_with?('Кратко') && fed['analysis']['summary_en'].start_with?('Brief') && !fed['analysis']['ai_pending']
verifier.run_once
analyzer.ai_pass
twin = after.select { |x| x['title'].include?('interest rates') }.map { |x| x['id'] }
skipped = store.read { |s| s['news'].select { |x| twin.include?(x['id']) }.map { |x| x['analysis'] } }
check 'second report of the same event skipped (shares the summary)', skipped.count { |a| a['engine'] == 'local' } == 1 &&
  skipped.count { |a| a['ai_skip'] == 'same_story' } == 1
st = store.read { |s| s['stories'].values.find { |x| x['headline'].to_s.include?('interest rates') } }
check 'event summary available for the feed in both languages', st && st['summary_ru'].to_s.start_with?('Кратко') && st['summary_en'].to_s.start_with?('Brief')

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
