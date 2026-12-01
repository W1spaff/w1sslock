# Demo (paper) broker for the trading terminal at /trade - VIRTUAL MONEY ONLY.
#
# Works like a real CFD broker account so the numbers mean something:
#   lots and contract sizes, leverage -> margin, balance / equity / free margin / margin level,
#   market and pending orders (limit/stop), Stop Loss / Take Profit, margin call at 100 %, stop-out at 50 %.
# Every trade (open or close) is a two-step operation: preview -> one-time ticket -> execute(ticket).
# The ticket can be used once and expires after 90 s, so a double click can never place a second order.
#
# This is a separate account from the automatic news trader (lib/trader.rb), so manual practice does not
# change what the auto-trader learns. There is no connection to a real broker: nothing here sends real orders.
require 'securerandom'

module Lab
  class Broker
    START_BALANCE = 10_000.0
    CURRENCY = 'USD'
    MARGIN_CALL = 100.0  # margin level % -> warning
    STOP_OUT = 50.0      # margin level % -> biggest loser is closed
    TICKET_TTL = 90      # seconds a confirmation stays valid
    MAX_SLIPPAGE = 0.003 # 0.3 %: if the price moved more since the preview, ask again
    MIN_LOT = 0.01
    LOT_STEP = 0.01
    MAX_LOT = 50.0
    MAX_MESSAGES = 300
    MAX_DEALS = 5000

    def initialize(store, feed)
      @store = store
      @feed = feed
      @exec_lock = Mutex.new
      ensure_account
    end

    def ensure_account
      @store.with do |s|
        mt = (s['mt'] ||= {})
        mt['account'] ||= { 'currency' => CURRENCY, 'balance' => START_BALANCE, 'deposit' => START_BALANCE, 'created_at' => Lab.iso }
        mt['positions'] ||= []
        mt['orders'] ||= []
        mt['deals'] ||= []
        mt['messages'] ||= []
        mt['tickets'] ||= {}
        mt['next_id'] ||= 1_000_001
      end
    end

    def symbols_in_use
      @store.read { |s| (s['mt']['positions'] + s['mt']['orders']).map { |p| p['symbol'] }.uniq }
    end

    # ---------------------------------------------------------------- account
    # Positions with live price and profit + account figures. quotes: optional pre-fetched quotes.
    def snapshot(quotes = nil)
      quotes ||= @feed.quotes(symbols_in_use)
      @store.read do |s|
        mt = s['mt']
        positions = mt['positions'].map { |p| valued(p, quotes[p['symbol']]) }
        account_figures(mt['account'], positions).merge(
          'positions' => positions, 'orders' => mt['orders'].map(&:dup),
          'unread' => mt['messages'].count { |m| !m['read'] }
        )
      end
    end

    # ---------------------------------------------------------------- step 1: preview (no change to the account)
    # params: { op: 'open', symbol, side: buy|sell, type: market|limit|stop, volume, price, sl, tp }
    #      or { op: 'close', position_id }
    def preview(params)
      t = params['op'] == 'close' ? preview_close(params) : preview_open(params)
      return t if t['errors'].any?
      id = SecureRandom.hex(12)
      @store.with do |s|
        tk = s['mt']['tickets']
        tk.delete_if { |_, v| Time.now.to_i > v['expires'] }
        tk[id] = { 'params' => t['params'], 'price' => t['price'], 'expires' => Time.now.to_i + TICKET_TTL }
      end
      t.merge('ticket' => id, 'expires_in' => TICKET_TTL)
    end

    # ---------------------------------------------------------------- step 2: execute a confirmed ticket
    def execute(ticket_id)
      @exec_lock.synchronize do
        ticket = @store.with do |s|
          tk = s['mt']['tickets']
          v = tk.delete(ticket_id.to_s) # one use only
          v
        end
        raise Lab.t('Подтверждение не найдено или уже использовано — ордер не отправлен повторно') unless ticket
        raise Lab.t('Подтверждение устарело — проверьте цену и подтвердите заново') if Time.now.to_i > ticket['expires']
        pr = ticket['params']
        pr['op'] == 'close' ? do_close(pr, ticket['price']) : do_open(pr, ticket['price'])
      end
    end

    # ---------------------------------------------------------------- modify / cancel (no trade happens)
    def modify(params)
      id = params['id'].to_i
      sl = num(params['sl'])
      tp = num(params['tp'])
      price = num(params['price'])
      found = @store.read { |s| (s['mt']['positions'] + s['mt']['orders']).find { |p| p['id'] == id }&.dup }
      raise Lab.t('Позиция или ордер не найдены') unless found
      q = @feed.quote(found['symbol'])
      sp = @feed.spec(found['symbol'])
      ref = if found['kind'] == 'order'
              raise Lab.t('Укажите цену ордера') unless price && price > 0
              check_pending(found['side'], found['type'], price, q)&.then { |e| raise e }
              price
            else
              found['side'] == 'buy' ? q['bid'] : q['ask']
            end
      err = check_stops(found['side'], ref, sl, tp, sp)
      raise err if err
      @store.with do |s|
        x = (s['mt']['positions'] + s['mt']['orders']).find { |p| p['id'] == id }
        x['sl'] = sl
        x['tp'] = tp
        x['price'] = price.round(sp['digits']) if found['kind'] == 'order'
      end
      message('modify', Lab.t('#{id} {sym}: изменено — SL {sl}, TP {tp}', id: id, sym: found['symbol'], sl: fmt(sl, sp), tp: fmt(tp, sp)))
      true
    end

    def cancel(params)
      id = params['id'].to_i
      o = @store.with { |s| x = s['mt']['orders'].find { |p| p['id'] == id }; s['mt']['orders'].delete(x) if x; x }
      raise Lab.t('Ордер не найден') unless o
      message('order', Lab.t('#{id} {sym}: отложенный ордер удалён', id: id, sym: o['symbol']))
      true
    end

    def reset!
      @store.with do |s|
        twelve = s['mt'] && s['mt']['twelve']
        s['mt'] = { 'twelve' => twelve }
      end
      ensure_account
      message('account', Lab.t('Демо-счёт сброшен: баланс {b} {c}', b: format('%.2f', START_BALANCE), c: CURRENCY))
    end

    # ---------------------------------------------------------------- background: every few seconds
    # SL/TP hits, pending order triggers, margin call warning and stop-out.
    def tick
      syms = symbols_in_use
      return if syms.empty?
      quotes = @feed.quotes(syms)
      @exec_lock.synchronize do
        check_stops_hit(quotes)
        trigger_pending(quotes)
        check_margin(quotes)
      end
    end

    # ---------------------------------------------------------------- history and messages
    def history(f = {})
      deals = @store.read { |s| s['mt']['deals'].map(&:dup) }
      deals.select! { |d| d['close_time'] >= f['from'].to_s } if f['from'].to_s != ''
      deals.select! { |d| d['close_time'][0, 10] <= f['to'].to_s } if f['to'].to_s != ''
      deals.select! { |d| d['symbol'] == f['symbol'] } if f['symbol'].to_s != ''
      deals.select! { |d| d['side'] == f['side'] } if %w[buy sell].include?(f['side'])
      wins = deals.select { |d| d['profit'] > 0 }
      losses = deals.select { |d| d['profit'] < 0 }
      {
        'deals' => deals.reverse,
        'summary' => {
          'count' => deals.size, 'profit' => wins.sum { |d| d['profit'] }.round(2), 'loss' => losses.sum { |d| d['profit'] }.round(2),
          'net' => deals.sum { |d| d['profit'] }.round(2),
          'win_rate' => deals.empty? ? nil : (wins.size * 100.0 / deals.size).round(1),
          'avg_win' => wins.empty? ? nil : (wins.sum { |d| d['profit'] } / wins.size).round(2),
          'avg_loss' => losses.empty? ? nil : (losses.sum { |d| d['profit'] } / losses.size).round(2),
          'volume' => deals.sum { |d| d['volume'] }.round(2)
        },
        'symbols' => @store.read { |s| s['mt']['deals'].map { |d| d['symbol'] }.uniq.sort }
      }
    end

    def messages(mark_read: false)
      @store.with do |s|
        list = s['mt']['messages'].map(&:dup).reverse
        s['mt']['messages'].each { |m| m['read'] = true } if mark_read
        list
      end
    end

    def message(kind, text)
      @store.with do |s|
        m = s['mt']['messages']
        m << { 'at' => Lab.iso, 'kind' => kind, 'text' => text, 'read' => false }
        m.shift(m.size - MAX_MESSAGES) if m.size > MAX_MESSAGES
      end
      Log.info("#{Lab.t('Демо-терминал')}: #{text}")
    end

    private

    # ---------------------------------------------------------------- previews
    def preview_open(pr)
      sym = pr['symbol'].to_s
      sp = @feed.spec(sym)
      return fail_preview(Lab.t('Неизвестный инструмент')) unless sp
      side = pr['side'] == 'sell' ? 'sell' : 'buy'
      type = %w[limit stop].include?(pr['type']) ? pr['type'] : 'market'
      vol = num(pr['volume']).to_f
      sl = num(pr['sl'])
      tp = num(pr['tp'])
      errors = []
      warnings = []
      errors << Lab.t('Объём от {min} до {max} лота, шаг {step}', min: MIN_LOT, max: MAX_LOT, step: LOT_STEP) unless vol >= MIN_LOT - 1e-9 && vol <= MAX_LOT && ((vol / LOT_STEP).round - vol / LOT_STEP).abs < 1e-6
      q = @feed.quote(sym)
      return fail_preview(q['note'] || Lab.t('нет данных')) unless q && q['bid']
      if type == 'market'
        errors << (q['note'] || Lab.t('Торговля сейчас недоступна')) unless q['tradable']
        entry = side == 'buy' ? q['ask'] : q['bid']
      else
        entry = num(pr['price'])
        if entry.nil? || entry <= 0
          errors << Lab.t('Укажите цену ордера')
          entry = side == 'buy' ? q['ask'] : q['bid']
        elsif (e = check_pending(side, type, entry, q))
          errors << e
        end
      end
      e = check_stops(side, entry, sl, tp, sp)
      errors << e if e
      units = vol * sp['contract']
      notional = units * entry
      margin = notional / sp['leverage']
      acc = snapshot
      free_after = acc['free_margin'] - margin
      level_after = acc['margin'] + margin > 0 ? acc['equity'] / (acc['margin'] + margin) * 100 : nil
      loss_sl = sl ? ((side == 'buy' ? entry - sl : sl - entry) * units + (type == 'market' ? 0 : spread(q) * units)) : nil
      profit_tp = tp ? (side == 'buy' ? tp - entry : entry - tp) * units : nil
      errors << Lab.t('Недостаточно свободной маржи: нужно {m}, свободно {f}', m: money(margin), f: money(acc['free_margin'])) if type == 'market' && free_after < 0
      warnings << Lab.t('Без стоп-лосса убыток ничем не ограничен') unless sl
      warnings << Lab.t('При стопе потеря составит {p}% средств — профессионалы рискуют 0,5–2 % на сделку', p: (loss_sl / acc['equity'] * 100).round(1)) if loss_sl && acc['equity'] > 0 && loss_sl / acc['equity'] > 0.02
      warnings << Lab.t('Уровень маржи после сделки {l}% — при {so}% позиции закрываются принудительно', l: level_after.round, so: STOP_OUT.round) if level_after && level_after < 300 && type == 'market'
      warnings << Lab.t('Объём позиции {n} — в {x} раз больше средств на счёте', n: money(notional), x: (notional / acc['equity']).round(1)) if acc['equity'] > 0 && notional > acc['equity'] * 3
      warnings << Lab.t('Спред расчётный: бесплатный источник не даёт цен покупки и продажи') unless q['spread_real']
      warnings << Lab.t('Отложенный ордер: маржа проверится в момент срабатывания') if type != 'market'
      {
        'errors' => errors, 'warnings' => warnings, 'price' => entry,
        'params' => { 'op' => 'open', 'symbol' => sym, 'side' => side, 'type' => type, 'volume' => vol.round(2), 'price' => entry, 'sl' => sl, 'tp' => tp },
        'summary' => {
          'symbol' => sym, 'name' => sp['name'], 'side' => side, 'type' => type, 'volume' => vol.round(2), 'units' => units, 'price' => entry,
          'bid' => q['bid'], 'ask' => q['ask'], 'spread_cost' => (spread(q) * units).round(2), 'spread_real' => q['spread_real'],
          'notional' => notional.round(2), 'margin' => margin.round(2), 'leverage' => sp['leverage'],
          'free_margin_after' => free_after.round(2), 'margin_level_after' => level_after&.round(1),
          'loss_at_sl' => loss_sl && -loss_sl.round(2), 'profit_at_tp' => profit_tp&.round(2), 'sl' => sl, 'tp' => tp,
          'source' => q['source'], 'digits' => sp['digits']
        }
      }
    end

    def preview_close(pr)
      id = pr['position_id'].to_i
      p = @store.read { |s| s['mt']['positions'].find { |x| x['id'] == id }&.dup }
      return fail_preview(Lab.t('Позиция не найдена')) unless p
      q = @feed.quote(p['symbol'])
      return fail_preview(q && q['note'] || Lab.t('нет данных')) unless q && q['bid']
      errors = []
      errors << (q['note'] || Lab.t('Торговля сейчас недоступна')) unless q['tradable']
      v = valued(p, q)
      { 'errors' => errors, 'warnings' => [], 'price' => v['price'],
        'params' => { 'op' => 'close', 'position_id' => id },
        'summary' => v.merge('op' => 'close', 'digits' => @feed.spec(p['symbol'])['digits'], 'source' => q['source'], 'spread_real' => q['spread_real']) }
    end

    def fail_preview(msg)
      { 'errors' => [msg], 'warnings' => [], 'params' => {}, 'summary' => {} }
    end

    # ---------------------------------------------------------------- executions
    def do_open(pr, preview_price)
      sp = @feed.spec(pr['symbol'])
      q = @feed.quote(pr['symbol'])
      if pr['type'] != 'market'
        id = next_id
        o = { 'id' => id, 'kind' => 'order', 'symbol' => pr['symbol'], 'side' => pr['side'], 'type' => pr['type'], 'volume' => pr['volume'],
              'price' => pr['price'].round(sp['digits']), 'sl' => pr['sl'], 'tp' => pr['tp'], 'time' => Lab.iso }
        @store.with { |s| s['mt']['orders'] << o }
        message('order', Lab.t('#{id} {sym}: {t} {v} @ {p} — отложенный ордер размещён', id: id, sym: pr['symbol'], t: order_name(pr['side'], pr['type']), v: pr['volume'], p: fmt(o['price'], sp)))
        return { 'ok' => true, 'order' => o }
      end
      raise(q && q['note'] || Lab.t('Торговля сейчас недоступна')) unless q && q['tradable']
      price = pr['side'] == 'buy' ? q['ask'] : q['bid']
      if preview_price.to_f > 0 && ((price - preview_price) / preview_price).abs > MAX_SLIPPAGE
        raise Lab.t('Цена изменилась ({a} → {b}) — проверьте и подтвердите заново', a: fmt(preview_price, sp), b: fmt(price, sp))
      end
      err = check_stops(pr['side'], price, pr['sl'], pr['tp'], sp)
      raise err if err
      margin = pr['volume'] * sp['contract'] * price / sp['leverage']
      acc = snapshot
      raise Lab.t('Недостаточно свободной маржи: нужно {m}, свободно {f}', m: money(margin), f: money(acc['free_margin'])) if acc['free_margin'] < margin
      pos = open_position(pr['symbol'], pr['side'], pr['volume'], price, pr['sl'], pr['tp'], nil)
      { 'ok' => true, 'position' => pos }
    end

    def do_close(pr, preview_price)
      id = pr['position_id'].to_i
      p = @store.read { |s| s['mt']['positions'].find { |x| x['id'] == id }&.dup }
      raise Lab.t('Позиция уже закрыта') unless p
      q = @feed.quote(p['symbol'])
      raise(q && q['note'] || Lab.t('Торговля сейчас недоступна')) unless q && q['tradable']
      price = p['side'] == 'buy' ? q['bid'] : q['ask']
      sp = @feed.spec(p['symbol'])
      if preview_price.to_f > 0 && ((price - preview_price) / preview_price).abs > MAX_SLIPPAGE
        raise Lab.t('Цена изменилась ({a} → {b}) — проверьте и подтвердите заново', a: fmt(preview_price, sp), b: fmt(price, sp))
      end
      { 'ok' => true, 'deal' => close_position(id, price, 'manual') }
    end

    def open_position(sym, side, vol, price, sl, tp, from_order)
      sp = @feed.spec(sym)
      id = from_order || next_id
      pos = { 'id' => id, 'kind' => 'position', 'symbol' => sym, 'side' => side, 'volume' => vol, 'open_price' => price.round(sp['digits']),
              'open_time' => Lab.iso, 'sl' => sl, 'tp' => tp, 'margin' => (vol * sp['contract'] * price / sp['leverage']).round(2) }
      @store.with { |s| s['mt']['positions'] << pos }
      message('deal', Lab.t('#{id} {sym}: {side} {v} @ {p} — позиция открыта', id: id, sym: sym, side: side, v: vol, p: fmt(pos['open_price'], sp)))
      pos
    end

    # reason: manual | sl | tp | so (stop-out)
    def close_position(id, price, reason)
      sp = nil
      deal = @store.with do |s|
        p = s['mt']['positions'].find { |x| x['id'] == id }
        next nil unless p
        sp = @feed.spec(p['symbol'])
        profit = ((p['side'] == 'buy' ? price - p['open_price'] : p['open_price'] - price) * p['volume'] * sp['contract']).round(2)
        s['mt']['positions'].delete(p)
        s['mt']['account']['balance'] = (s['mt']['account']['balance'] + profit).round(2)
        d = p.reject { |k, _| %w[kind margin].include?(k) }.merge('close_price' => price.round(sp['digits']), 'close_time' => Lab.iso,
                                                                  'profit' => profit, 'reason' => reason)
        s['mt']['deals'] << d
        s['mt']['deals'].shift if s['mt']['deals'].size > MAX_DEALS
        d
      end
      return nil unless deal
      why = { 'manual' => Lab.t('закрыта'), 'sl' => Lab.t('сработал стоп-лосс'), 'tp' => Lab.t('сработал тейк-профит'),
              'so' => Lab.t('ПРИНУДИТЕЛЬНО закрыта (стоп-аут)') }[reason]
      message(reason == 'manual' ? 'deal' : reason, Lab.t('#{id} {sym}: {why} @ {p}, результат {pnl}', id: id, sym: deal['symbol'], why: why, p: fmt(deal['close_price'], sp), pnl: money(deal['profit'], true)))
      deal
    end

    # ---------------------------------------------------------------- background checks
    def check_stops_hit(quotes)
      @store.read { |s| s['mt']['positions'].map(&:dup) }.each do |p|
        q = quotes[p['symbol']]
        next unless q && q['tradable'] && q['bid']
        px = p['side'] == 'buy' ? q['bid'] : q['ask']
        if p['sl'] && (p['side'] == 'buy' ? px <= p['sl'] : px >= p['sl'])
          close_position(p['id'], px, 'sl')
        elsif p['tp'] && (p['side'] == 'buy' ? px >= p['tp'] : px <= p['tp'])
          close_position(p['id'], px, 'tp')
        end
      end
    end

    def trigger_pending(quotes)
      @store.read { |s| s['mt']['orders'].map(&:dup) }.each do |o|
        q = quotes[o['symbol']]
        next unless q && q['tradable'] && q['bid']
        px = o['side'] == 'buy' ? q['ask'] : q['bid']
        hit = case [o['side'], o['type']]
              when %w[buy limit] then px <= o['price']
              when %w[buy stop] then px >= o['price']
              when %w[sell limit] then px >= o['price']
              when %w[sell stop] then px <= o['price']
              end
        next unless hit
        sp = @feed.spec(o['symbol'])
        @store.with { |s| s['mt']['orders'].delete_if { |x| x['id'] == o['id'] } }
        margin = o['volume'] * sp['contract'] * px / sp['leverage']
        if snapshot(quotes)['free_margin'] < margin
          message('order', Lab.t('#{id} {sym}: ордер сработал, но свободной маржи не хватило — ордер отменён', id: o['id'], sym: o['symbol']))
          next
        end
        open_position(o['symbol'], o['side'], o['volume'], px, o['sl'], o['tp'], o['id'])
      end
    end

    def check_margin(quotes)
      acc = snapshot(quotes)
      level = acc['margin_level']
      if level && level < STOP_OUT
        worst = acc['positions'].select { |p| p['tradable'] }.min_by { |p| p['profit'] }
        if worst
          message('so', Lab.t('Стоп-аут: уровень маржи {l}% ниже {so}%', l: level.round(1), so: STOP_OUT.round))
          close_position(worst['id'], worst['price'], 'so')
          check_margin(@feed.quotes(symbols_in_use)) # one by one until the level is back above stop-out
        end
      elsif level && level < MARGIN_CALL
        unless @store.read { |s| s['mt']['margin_call'] }
          @store.with { |s| s['mt']['margin_call'] = true }
          message('margin', Lab.t('Маржин-колл: уровень маржи {l}%. Пополните счёт или закройте позиции — при {so}% начнётся принудительное закрытие', l: level.round(1), so: STOP_OUT.round))
        end
      else
        @store.with { |s| s['mt']['margin_call'] = false } if @store.read { |s| s['mt']['margin_call'] }
      end
    end

    # ---------------------------------------------------------------- helpers
    def valued(p, q)
      sp = @feed.spec(p['symbol'])
      v = p.dup
      if q && q['bid']
        price = p['side'] == 'buy' ? q['bid'] : q['ask']
        v['price'] = price
        v['profit'] = ((p['side'] == 'buy' ? price - p['open_price'] : p['open_price'] - price) * p['volume'] * sp['contract']).round(2)
        v['tradable'] = q['tradable']
      else
        v['price'] = nil
        v['profit'] = 0.0
        v['tradable'] = false
      end
      v['digits'] = sp['digits']
      v
    end

    def account_figures(acc, positions)
      floating = positions.sum { |p| p['profit'].to_f }
      margin = positions.sum { |p| p['margin'].to_f }
      equity = acc['balance'] + floating
      { 'currency' => acc['currency'], 'balance' => acc['balance'].round(2), 'equity' => equity.round(2), 'margin' => margin.round(2),
        'free_margin' => (equity - margin).round(2), 'margin_level' => margin > 0 ? (equity / margin * 100).round(2) : nil,
        'profit' => floating.round(2), 'deposit' => acc['deposit'], 'created_at' => acc['created_at'],
        'stop_out' => STOP_OUT, 'margin_call' => MARGIN_CALL }
    end

    def check_stops(side, ref, sl, tp, sp)
      return Lab.t('Стоп-лосс для покупки должен быть ниже цены {p}', p: fmt(ref, sp)) if sl && side == 'buy' && sl >= ref
      return Lab.t('Стоп-лосс для продажи должен быть выше цены {p}', p: fmt(ref, sp)) if sl && side == 'sell' && sl <= ref
      return Lab.t('Тейк-профит для покупки должен быть выше цены {p}', p: fmt(ref, sp)) if tp && side == 'buy' && tp <= ref
      return Lab.t('Тейк-профит для продажи должен быть ниже цены {p}', p: fmt(ref, sp)) if tp && side == 'sell' && tp >= ref
      nil
    end

    def check_pending(side, type, price, q)
      return nil unless q && q['bid']
      case [side, type]
      when %w[buy limit] then return Lab.t('Buy Limit ставится ниже текущей цены покупки') unless price < q['ask']
      when %w[buy stop] then return Lab.t('Buy Stop ставится выше текущей цены покупки') unless price > q['ask']
      when %w[sell limit] then return Lab.t('Sell Limit ставится выше текущей цены продажи') unless price > q['bid']
      when %w[sell stop] then return Lab.t('Sell Stop ставится ниже текущей цены продажи') unless price < q['bid']
      end
      nil
    end

    def spread(q)
      q['ask'].to_f - q['bid'].to_f
    end

    def next_id
      @store.with { |s| s['mt']['next_id'] += 1 }
    end

    def order_name(side, type)
      "#{side.capitalize} #{type.capitalize}"
    end

    def num(v)
      return nil if v.nil? || v.to_s.strip.empty?
      f = v.to_s.tr(',', '.').to_f
      f > 0 ? f : nil
    end

    def fmt(v, sp)
      v.nil? ? '—' : format("%.#{sp ? sp['digits'] : 2}f", v)
    end

    def money(v, sign = false)
      (sign && v > 0 ? '+' : '') + format('%.2f', v) + ' ' + CURRENCY
    end
  end
end
