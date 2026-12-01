# Tests for personal finance: monobank sync (API faked), statement import, categories, subscriptions, budgets.
# Run: ruby test/finance_test.rb   (temporary data folder; no network calls to monobank)
require 'tmpdir'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-fin-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/finance'
require_relative '../lib/monobank'
require_relative '../lib/importer'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end

now = Time.now.to_i
DAY = 86_400

# ---------------------------------------------------------------- fake monobank API
FAKE_TXS = [
  { 'id' => 'g1', 'time' => now - 2 * DAY, 'description' => 'Сільпо', 'mcc' => 5411, 'amount' => -84_550, 'balance' => 1_000_000, 'hold' => false },
  { 'id' => 'j1', 'time' => now - 3 * DAY, 'description' => 'На банку «Відпустка»', 'mcc' => 4829, 'amount' => -500_000, 'hold' => false },
  { 'id' => 's1', 'time' => now - 4 * DAY, 'description' => 'Зарплата ТОВ Ромашка', 'mcc' => 4829, 'amount' => 4_500_000, 'hold' => false },
  { 'id' => 'r1', 'time' => now - 5 * DAY, 'description' => 'Rozetka', 'mcc' => 5732, 'amount' => 129_900, 'hold' => false },
  { 'id' => 'd1', 'time' => now - 6 * DAY, 'description' => 'Повернись живим', 'mcc' => 4829, 'amount' => -100_000, 'hold' => false },
  { 'id' => 'h1', 'time' => now - 1 * DAY, 'description' => 'Bolt', 'mcc' => 4121, 'amount' => -15_000, 'hold' => true }
] + (0..3).map do |i|
  { 'id' => "nf#{i}", 'time' => now - (5 + 30 * i) * DAY, 'description' => 'Netflix.com', 'mcc' => 4899,
    'amount' => i.zero? ? -49_900 : -39_900, 'hold' => false }
end

$calls = []
module Lab
  module Http
    def self.request(_m, url, headers: {}, body: nil, timeout: 25, redirects: 5)
      $calls << url
      raise 'token not sent' unless headers['X-Token'] == 'test-token'
      if url.end_with?('/personal/client-info')
        return [200, JSON.generate('clientId' => 'x', 'name' => 'Тест Тестович', 'accounts' => [
          { 'id' => 'acc1', 'balance' => 1_234_567, 'creditLimit' => 0, 'type' => 'black', 'currencyCode' => 980, 'maskedPan' => ['537541******1234'] }
        ], 'jars' => [{ 'id' => 'jar1', 'title' => 'Відпустка', 'currencyCode' => 980, 'balance' => 500_000, 'goal' => 3_000_000 }])]
      end
      if (m = url.match(%r{/personal/statement/(\w+)/(\d+)/(\d+)}))
        from, to = m[2].to_i, m[3].to_i
        items = FAKE_TXS.select { |t| t['time'] >= from && t['time'] <= to }.map { |t| t.merge('currencyCode' => 980) }
        return [200, JSON.generate(items.sort_by { |t| -t['time'] })]
      end
      [404, '{}']
    end
  end
end

store = Lab::Store.new
store.update_config('monobank_token' => 'test-token', 'finance_backfill_months' => 5)
mono = Lab::Monobank.new(store)
# run the sync loop without waiting 61 s between calls
mono.instance_variable_set(:@last_call, Time.at(0))
30.times do
  mono.tick
  mono.instance_variable_set(:@last_call, Time.at(0))
end
fin = store.read { |s| s['finance'] }
txs = fin['transactions']
by_id = ->(id) { txs.find { |t| t['id'] == "mono:#{id}" } }

check 'accounts and jars loaded', fin['accounts'].size == 2 && fin['accounts'].any? { |a| a['kind'] == 'jar' && a['goal'] == 30_000.0 }
check 'balances converted from kopecks', fin['accounts'].find { |a| a['kind'] == 'card' }['balance'] == 12_345.67
check 'full 5-month history loaded via 31-day windows', txs.size == FAKE_TXS.size
check 'statement windows never exceed 31 days + 1 h', $calls.grep(%r{/statement/}).all? { |u| a = u.split('/'); a[-1].to_i - a[-2].to_i <= 2_682_000 }
check 'grocery by MCC', by_id.call('g1')['category'] == 'Продукты' && by_id.call('g1')['amount'] == -845.5
check 'jar top-up is own transfer (not spending)', by_id.call('j1')['category'] == 'Между своими счетами'
check 'salary is income', by_id.call('s1')['category'] == 'Доход'
check 'refund keeps shop category', by_id.call('r1')['category'] == 'Электроника'
check 'donation detected', by_id.call('d1')['category'] == 'Донаты и благотворительность'

# a held transaction settles: same id, no duplicate, manual category preserved
store.with { |s| s['finance']['transactions'].find { |t| t['id'] == 'mono:h1' }['category'] = 'Транспорт' }
store.with { |s| Lab::Finance.add_transactions(s['finance'], [by_id.call('h1').merge('hold' => false, 'category' => nil)]) }
fin = store.read { |s| s['finance'] }
h1 = fin['transactions'].select { |t| t['id'] == 'mono:h1' }
check 'settled hold updates in place, keeps category', h1.size == 1 && !h1[0]['hold'] && h1[0]['category'] == 'Транспорт'

rates = { 'UAH' => 1.0, 'USD' => 45.0, 'EUR' => 49.0 }
subs = Lab::Finance.subscriptions(fin, rates)
nf = subs.find { |s| s['name'] == 'Netflix.com' }
check 'subscription detected', nf && nf['months_seen'] >= 3
check 'subscription price increase found (399 -> 499 = +25.1%)', nf && nf['price_change_pct'] == 25.1

month = Time.at(now - 2 * DAY).strftime('%Y-%m')
fin['budgets']['Продукты'] = 1000.0
sum = Lab::Finance.summary(fin, rates, month)
check 'own transfers excluded from spending', sum['by_category'].none? { |c| c['category'] == 'Между своими счетами' }
check 'budget progress computed', (b = sum['budgets'].find { |x| x['category'] == 'Продукты' }) && b['spent'] == 845.5 && b['pct'] == 84.6

# ---------------------------------------------------------------- statement import: CSV (cp1251, ';', debit/credit)
csv = "Виписка по картці\n\nДата операції;Опис операції;Списання;Зарахування;Валюта\n" \
      "01.11.2026 10:15;АТБ-Маркет;245,50;;UAH\n" \
      "02.11.2026 18:40;Uklon;189,00;;UAH\n" \
      "03.11.2026 09:00;Переказ від Іван І.;;1 500,00;UAH\n" \
      "Разом;;434,50;1 500,00;\n"
rows = Lab::Importer.parse('sense.csv', Base64.strict_encode64(csv.encode('Windows-1251')))
hdr = Lab::Importer.guess_header(rows)
check 'CSV: Windows-1251 decoded, header row found', rows[hdr][1] == 'Опис операції'
map = { 'header_row' => hdr, 'date' => 0, 'description' => 1, 'debit' => 2, 'credit' => 3, 'currency' => 4,
        'bank' => 'Sense Bank', 'account' => 'Sense карта', 'account_currency' => 'UAH' }
imp, skipped = Lab::Importer.build_transactions(rows, map)
check 'CSV: 3 operations parsed, total row skipped', imp.size == 3 && skipped == 1
check 'CSV: debit negative, credit positive, "1 500,00" parsed', imp[0]['amount'] == -245.5 && imp[2]['amount'] == 1500.0
check 'CSV: date with time parsed', Time.at(imp[1]['time']).strftime('%d.%m.%Y %H:%M') == '02.11.2026 18:40'
added1 = store.with { |s| Lab::Finance.add_transactions(s['finance'], imp) }
added2 = store.with { |s| Lab::Finance.add_transactions(s['finance'], Lab::Importer.build_transactions(rows, map)[0]) }
check 'CSV: re-import creates no duplicates', added1 == 3 && added2 == 0

# ---------------------------------------------------------------- statement import: XLSX (built in-test, stored zip)
def zip(files)
  out = ''.b
  central = ''.b
  files.each do |name, data|
    data = data.b
    off = out.bytesize
    crc = Zlib.crc32(data)
    out << [0x04034b50, 20, 0, 0, 0, 0, crc, data.bytesize, data.bytesize, name.bytesize, 0].pack('VvvvvvVVVvv') << name.b << data
    central << [0x02014b50, 20, 20, 0, 0, 0, 0, crc, data.bytesize, data.bytesize, name.bytesize, 0, 0, 0, 0, 0, off].pack('VvvvvvvVVVvvvvvVV') << name.b
  end
  cd = out.bytesize
  out << central << [0x06054b50, 0, 0, files.size, files.size, central.bytesize, cd, 0].pack('VvvvvVVv')
end
shared = %w[Дата Опис Сума Сільпо Нова\ пошта].map { |s| "<si><t>#{s}</t></si>" }.join
sheet = '<sheetData>' \
        '<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c></row>' \
        '<row r="2"><c r="A2"><v>46327.5</v></c><c r="B2" t="s"><v>3</v></c><c r="C2"><v>-312.4</v></c></row>' \
        '<row r="3"><c r="A3" t="inlineStr"><is><t>05.11.2026</t></is></c><c r="B3" t="s"><v>4</v></c><c r="C3"><v>-85</v></c></row>' \
        '</sheetData>'
xlsx = zip('xl/sharedStrings.xml' => "<sst>#{shared}</sst>", 'xl/worksheets/sheet1.xml' => "<worksheet>#{sheet}</worksheet>")
xrows = Lab::Importer.parse('sense.xlsx', Base64.strict_encode64(xlsx))
check 'XLSX: rows read with shared and inline strings', xrows[1][1] == 'Сільпо' && xrows[2][0] == '05.11.2026'
ximp, = Lab::Importer.build_transactions(xrows, 'header_row' => 0, 'date' => 0, 'description' => 1, 'amount' => 2,
                                                'bank' => 'Sense Bank', 'account' => 'Sense карта', 'account_currency' => 'UAH')
check 'XLSX: Excel serial date converted (46327.5 = 2026-11-01 12:00)', Time.at(ximp[0]['time']).strftime('%Y-%m-%d %H:%M') == '2026-11-01 12:00'
check 'XLSX: amounts parsed', ximp.map { |t| t['amount'] } == [-312.4, -85.0]
check 'PDF rejected with a clear message', begin
  Lab::Importer.parse('x.pdf', Base64.strict_encode64('%PDF-1.4 ...'))
  false
rescue RuntimeError => e
  e.message.include?('PDF')
end

check 'amount formats', [['1 234,56', 1234.56], ['-1,234.56', -1234.56], ['−85,00 ₴', -85.0], ['12.5', 12.5]].all? { |s, v| Lab::Importer.parse_amount(s) == v }

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)
