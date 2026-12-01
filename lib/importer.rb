# Bank statement import (CSV or Excel .xlsx) for banks without a personal API, e.g. Sense Bank.
# The user maps columns once per bank; the mapping is remembered for the next import.
require 'csv'
require 'zlib'
require 'base64'

module Lab
  module Importer
    module_function

    # => array of rows (arrays of strings)
    def parse(filename, base64)
      bin = Base64.decode64(base64.to_s)
      raise Lab.t('Файл пустой') if bin.empty?
      if bin.start_with?("PK\x03\x04".b)
        xlsx_rows(bin)
      elsif bin.start_with?('%PDF'.b)
        raise Lab.t('PDF-выписки не поддерживаются: в приложении банка выберите формат Excel (XLSX) или CSV')
      elsif bin.start_with?("\xD0\xCF\x11\xE0".b)
        raise Lab.t('Старый формат Excel (.xls). Откройте файл и сохраните как .xlsx или .csv')
      else
        csv_rows(bin)
      end
    end

    def csv_rows(bin)
      text = bin.dup.force_encoding('UTF-8')
      text = bin.dup.force_encoding('Windows-1251').encode('UTF-8') unless text.valid_encoding?
      text = text.sub(/\A﻿/, '')
      first = text.lines.first(5).join
      sep = [';', ',', "\t"].max_by { |c| first.count(c) }
      CSV.parse(text, col_sep: sep, liberal_parsing: true).map { |r| r.map { |c| c.to_s.strip } }
    end

    # ---------------------------------------------------------------- minimal XLSX reader (stdlib only)
    def unzip(bin)
      eocd = bin.rindex("PK\x05\x06".b)
      raise Lab.t('Повреждённый файл Excel') unless eocd
      count = bin[eocd + 10, 2].unpack1('v')
      offset = bin[eocd + 16, 4].unpack1('V')
      files = {}
      count.times do
        raise Lab.t('Повреждённый файл Excel') unless bin[offset, 4] == "PK\x01\x02".b
        method, = bin[offset + 10, 2].unpack('v')
        csize, = bin[offset + 20, 4].unpack('V')
        nlen, elen, clen = bin[offset + 28, 6].unpack('vvv')
        local = bin[offset + 42, 4].unpack1('V')
        name = bin[offset + 46, nlen].force_encoding('UTF-8')
        lnlen, lelen = bin[local + 26, 4].unpack('vv')
        data = bin[local + 30 + lnlen + lelen, csize]
        files[name] = method == 8 ? Zlib::Inflate.new(-Zlib::MAX_WBITS).inflate(data) : data
        offset += 46 + nlen + elen + clen
      end
      files
    end

    def xlsx_rows(bin)
      f = unzip(bin)
      xml_text = ->(s) { CGI.unescapeHTML(s.to_s.force_encoding('UTF-8')) }
      shared = (f['xl/sharedStrings.xml'] || '').force_encoding('UTF-8').scan(%r{<si>(.*?)</si>}m).map do |(si)|
        si.scan(%r{<t[^>]*>(.*?)</t>}m).flatten.map { |t| xml_text.call(t) }.join
      end
      sheet_name = f.keys.grep(%r{\Axl/worksheets/sheet\d+\.xml\z}).min_by { |n| n[/\d+/].to_i }
      raise Lab.t('В файле Excel нет листов') unless sheet_name
      sheet = f[sheet_name].force_encoding('UTF-8')
      sheet.scan(%r{<row[^>]*>(.*?)</row>}m).map do |(row)|
        cells = []
        row.scan(%r{<c ([^>]*?)(?:/>|>(.*?)</c>)}m).each do |attrs, inner|
          ref = attrs[/r="([A-Z]+)\d+"/, 1]
          col = ref ? ref.chars.reduce(0) { |a, ch| a * 26 + ch.ord - 64 } - 1 : cells.size
          type = attrs[/t="(\w+)"/, 1]
          v = inner.to_s[%r{<v>(.*?)</v>}m, 1]
          val = case type
                when 's' then shared[v.to_i]
                when 'inlineStr' then xml_text.call(inner.to_s.scan(%r{<t[^>]*>(.*?)</t>}m).flatten.join)
                else xml_text.call(v)
                end
          cells[col] = val.to_s.strip
        end
        cells.map(&:to_s)
      end
    end

    # ---------------------------------------------------------------- mapping helpers
    def guess_header(rows)
      rows.first(30).index { |r| r.count { |c| !c.empty? } >= 3 && r.any? { |c| c =~ /дата|date|сума|сумма|amount|опис|описание/i } } || 0
    end

    def parse_amount(s)
      return nil if s.nil?
      t = s.to_s.gsub(/[\s ]/, '').gsub(/[^\d,.\-−+]/, '').tr('−', '-')
      return nil if t.empty? || t !~ /\d/
      if t.include?(',') && t.include?('.')
        t = t.rindex(',') > t.rindex('.') ? t.delete('.').tr(',', '.') : t.delete(',')
      elsif t.include?(',')
        t = t.tr(',', '.')
      end
      Float(t)
    rescue ArgumentError
      nil
    end

    def parse_date(s)
      s = s.to_s.strip
      return nil if s.empty?
      if s =~ /\A\d{5}(\.\d+)?\z/ # Excel serial date
        return (Time.utc(1899, 12, 30) + (s.to_f * 86_400).round).to_i - Time.now.utc_offset
      end
      if (m = s.match(%r{\A(\d{1,2})[./-](\d{1,2})[./-](\d{2,4})(?:[ T,]+(\d{1,2}):(\d{2})(?::(\d{2}))?)?}))
        y = m[3].to_i
        y += 2000 if y < 100
        return Time.local(y, m[2].to_i, m[1].to_i, m[4].to_i, m[5].to_i, m[6].to_i).to_i
      end
      if (m = s.match(/\A(\d{4})-(\d{2})-(\d{2})(?:[ T](\d{2}):(\d{2})(?::(\d{2}))?)?/))
        return Time.local(m[1].to_i, m[2].to_i, m[3].to_i, m[4].to_i, m[5].to_i, m[6].to_i).to_i
      end
      nil
    end

    # mapping: { header_row, date, description, amount | (debit, credit), currency?, mcc?, bank, account, account_currency }
    def build_transactions(rows, mapping)
      h = mapping['header_row'].to_i
      col = ->(r, k) { mapping[k].to_s.empty? ? nil : r[mapping[k].to_i] }
      seen = Hash.new(0)
      skipped = 0
      txs = rows[(h + 1)..-1].to_a.map do |r|
        next if r.compact.all? { |c| c.to_s.empty? }
        time = parse_date(col.call(r, 'date'))
        amount = if mapping['amount'].to_s.empty?
                   (parse_amount(col.call(r, 'credit')) || 0).abs - (parse_amount(col.call(r, 'debit')) || 0).abs
                 else
                   parse_amount(col.call(r, 'amount'))
                 end
        amount = -amount if amount && mapping['expenses_positive']
        unless time && amount && amount != 0
          skipped += 1
          next
        end
        desc = col.call(r, 'description').to_s
        base = "#{mapping['account']}|#{time}|#{amount}|#{desc}"
        seen[base] += 1
        {
          'id' => "imp:#{Lab.id_for(base + seen[base].to_s)}", 'account' => "imp:#{Lab.id_for(mapping['account'])}",
          'bank' => mapping['bank'], 'time' => time, 'amount' => amount.round(2),
          'currency' => (col.call(r, 'currency').to_s =~ /\A[A-Z]{3}\z/ ? col.call(r, 'currency') : mapping['account_currency']),
          'description' => desc, 'mcc' => (col.call(r, 'mcc').to_s =~ /\A\d{4}\z/ ? col.call(r, 'mcc').to_i : nil),
          'hold' => false
        }
      end.compact
      [txs, skipped]
    end
  end
end
