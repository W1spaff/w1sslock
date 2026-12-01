# Accounting for the two VIRTUAL accounts, built from the recorded trades (one source of truth, so the books
# always agree with the trade history):
#   auto - the automatic news trader (EUR): every closed trade = result before costs + fees and spread
#   demo - the manual demo terminal /trade (USD): every closed position = realised profit/loss (no fees in demo)
# Gives a journal of operations with a running balance, a profit-and-loss statement per day/week/month/year,
# a balance sheet (capital, realised and unrealised result, money in positions), results per instrument,
# and CSV exports for Excel/Numbers.
require 'csv'
require 'date'

module Lab
  class Ledger
    def initialize(store)
      @store = store
    end

    ACCOUNTS = %w[auto demo].freeze

    # => [{ 'at', 'type', 'instrument', 'description', 'amount', 'balance', 'ref' }] oldest first
    def journal(account)
      entries = account == 'demo' ? demo_entries : auto_entries
      balance = 0.0
      entries.sort_by { |e| [e['at'], e['order'] || 0] }.map do |e|
        balance += e['amount']
        e.merge('balance' => balance.round(2)).tap { |x| x.delete('order') }
      end
    end

    def currency(account)
      account == 'demo' ? 'USD' : 'EUR'
    end

    # Profit-and-loss statement per period (day | week | month | year)
    def statement(account, period = 'month')
      deals = closed(account)
      key = lambda do |iso|
        t = Lab.parse_time(iso).getlocal
        case period
        when 'day' then t.strftime('%Y-%m-%d')
        when 'week' then (t.to_date - (t.wday + 6) % 7).strftime('%Y-%m-%d')
        when 'year' then t.strftime('%Y')
        else t.strftime('%Y-%m')
        end
      end
      deals.group_by { |d| key.call(d['closed_at']) }.sort.map do |k, ds|
        gross = ds.map { |d| d['gross'] }
        { 'period' => k, 'trades' => ds.size, 'wins' => ds.count { |d| d['net'] > 0 },
          'gross_profit' => gross.select(&:positive?).sum.round(2), 'gross_loss' => gross.select(&:negative?).sum.round(2),
          'fees' => -ds.sum { |d| d['fees'] }.round(2), 'net' => ds.sum { |d| d['net'] }.round(2),
          'win_rate' => (ds.count { |d| d['net'] > 0 } * 100.0 / ds.size).round(1) }
      end.reverse
    end

    # Balance sheet: where the money is now
    def balance_sheet(account)
      deals = closed(account)
      if account == 'demo'
        mt = @store.read { |s| (s['mt'] || {}).dup }
        acc = mt['account'] || {}
        open_pos = (mt['positions'] || [])
        start = acc['deposit'].to_f
        in_positions = open_pos.sum { |p| p['margin'].to_f }
        unrealized = nil # the terminal values open positions live (Trade screen)
      else
        cfg = @store.config
        start = cfg['start_capital_eur'].to_f
        open_pos = @store.read { |s| s['positions'].map(&:dup) }
        in_positions = open_pos.sum { |p| p['size_eur'].to_f }
        unrealized = open_pos.sum { |p| p['unrealized_eur'].to_f }.round(2)
      end
      realized = deals.sum { |d| d['net'] }.round(2)
      cash = (start + realized).round(2)
      { 'currency' => currency(account), 'start_capital' => start.round(2), 'realized' => realized,
        'gross_profit' => deals.map { |d| d['gross'] }.select(&:positive?).sum.round(2),
        'gross_loss' => deals.map { |d| d['gross'] }.select(&:negative?).sum.round(2),
        'fees' => -deals.sum { |d| d['fees'] }.round(2), 'cash' => cash, 'in_positions' => in_positions.round(2),
        'free_cash' => (cash - in_positions).round(2),
        'unrealized' => unrealized, 'equity' => unrealized ? (cash + unrealized).round(2) : nil,
        'open_positions' => open_pos.size, 'trades' => deals.size,
        'return_pct' => start.positive? ? (realized / start * 100).round(3) : nil }
    end

    def by_instrument(account)
      closed(account).group_by { |d| d['instrument'] }.map do |k, ds|
        { 'instrument' => k, 'trades' => ds.size, 'net' => ds.sum { |d| d['net'] }.round(2), 'fees' => -ds.sum { |d| d['fees'] }.round(2),
          'win_rate' => (ds.count { |d| d['net'] > 0 } * 100.0 / ds.size).round(1) }
      end.sort_by { |x| x['net'] }
    end

    def csv(account)
      cur = currency(account)
      "﻿" + CSV.generate do |c|
        c << ['date', 'type', 'instrument', 'description', "amount_#{cur}", "balance_#{cur}", 'ref']
        journal(account).each { |e| c << [e['at'], e['type'], e['instrument'], e['description'], e['amount'], e['balance'], e['ref']] }
      end
    end

    private

    # Normalised closed deals: instrument, closed_at, gross result, fees, net result
    def closed(account)
      if account == 'demo'
        @store.read { |s| ((s['mt'] || {})['deals'] || []).map(&:dup) }.map do |d|
          { 'instrument' => d['symbol'], 'closed_at' => d['close_time'], 'gross' => d['profit'].to_f, 'fees' => 0.0, 'net' => d['profit'].to_f }
        end
      else
        @store.read { |s| s['trades'].map(&:dup) }.map do |t|
          gross = (t['size_eur'].to_f * t['gross_return_pct'].to_f / 100).round(2)
          net = t['pnl_eur'].to_f
          { 'instrument' => t['ticker'], 'closed_at' => t['closed_at'], 'gross' => gross, 'fees' => (gross - net).round(2), 'net' => net }
        end
      end
    end

    def auto_entries
      cfg = @store.config
      started = @store.read { |s| s['account_started'] }
      list = [{ 'at' => started, 'type' => 'deposit', 'instrument' => '', 'amount' => cfg['start_capital_eur'].to_f,
                'description' => Lab.t('Стартовый виртуальный капитал'), 'ref' => '', 'order' => 0 }]
      @store.read { |s| s['trades'].map(&:dup) }.each do |t|
        gross = (t['size_eur'].to_f * t['gross_return_pct'].to_f / 100).round(2)
        fee = (gross - t['pnl_eur'].to_f).round(2)
        what = "#{t['direction'] == 'long' ? Lab.t('рост') : Lab.t('падение')} #{format('%.0f', t['size_eur'].to_f)} € · #{t['entry_price']} → #{t['exit_price']} · #{Lab.t(t['exit_reason'].to_s)}"
        list << { 'at' => t['closed_at'], 'type' => 'trade_result', 'instrument' => t['ticker'], 'amount' => gross,
                  'description' => Lab.t('Результат сделки до комиссий: {w}', w: what), 'ref' => t['id'].to_s, 'order' => 1 }
        list << { 'at' => t['closed_at'], 'type' => 'fees', 'instrument' => t['ticker'], 'amount' => -fee,
                  'description' => Lab.t('Комиссия и спред ({p}% за сторону)', p: t['fee_pct'] || cfg['fee_pct_per_side']), 'ref' => t['id'].to_s, 'order' => 2 }
      end
      list
    end

    def demo_entries
      mt = @store.read { |s| (s['mt'] || {}).dup }
      acc = mt['account'] || {}
      list = [{ 'at' => acc['created_at'].to_s, 'type' => 'deposit', 'instrument' => '', 'amount' => acc['deposit'].to_f,
                'description' => Lab.t('Демо-счёт открыт'), 'ref' => '', 'order' => 0 }]
      (mt['deals'] || []).each do |d|
        why = { 'manual' => 'закрыта вручную', 'sl' => 'стоп-лосс', 'tp' => 'тейк-профит', 'so' => 'стоп-аут' }[d['reason']] || d['reason']
        list << { 'at' => d['close_time'], 'type' => 'trade_result', 'instrument' => d['symbol'], 'amount' => d['profit'].to_f,
                  'description' => "#{d['side']} #{d['volume']} · #{d['open_price']} → #{d['close_price']} · #{Lab.t(why.to_s)}",
                  'ref' => "##{d['id']}", 'order' => 1 }
      end
      list
    end
  end
end
