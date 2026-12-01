'use strict';
// Demo trading terminal (/trade). Every order and every close goes through a confirmation sheet:
// the server returns a one-time ticket from /api/mt/preview and only /api/mt/execute with that ticket trades.
(function () {
  const $ = s => document.querySelector(s);
  const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const store = { get(k, d) { try { return localStorage.getItem('mt-' + k) ?? d; } catch { return d; } }, set(k, v) { try { localStorage.setItem('mt-' + k, v); } catch {} } };
  const TF = ['M1', 'M5', 'M15', 'M30', 'H1', 'H4', 'D1', 'W1'];
  const TF_SEC = { M1: 60, M5: 300, M15: 900, M30: 1800, H1: 3600, H4: 14400, D1: 86400, W1: 604800 };
  const TITLES = { quotes: 'Котировки', chart: 'Графики', trade: 'Торговля', history: 'История', messages: 'Сообщения', journal: 'Журнал' };
  const REASON = { manual: 'закрыта вручную', sl: 'стоп-лосс', tp: 'тейк-профит', so: 'стоп-аут' };
  const TYPE_NAME = { market: 'по рынку', limit: 'Limit', stop: 'Stop' };
  const wide = () => window.matchMedia('(min-width:1000px)').matches;

  let screen = store.get('screen', 'trade');
  let chartSym = store.get('sym', 'BTCUSD');
  let tf = store.get('tf', 'M15');
  let sortBy = store.get('sort', 'time');
  let specs = {}, order = [], quotes = {}, prevQ = {}, acc = null, status = null;
  let openRows = new Set();
  let busy = false;
  const chart = new MTChart($('#chart'));

  async function api(path, opts = {}) {
    const r = await fetch(path, { headers: { 'Content-Type': 'application/json' }, ...opts });
    const j = await r.json().catch(() => ({}));
    if (r.status === 401 && j.login) { location.href = '/login?next=/trade'; throw new Error(j.error); } // session ended
    if (!r.ok) throw new Error(j.error || T('Ошибка запроса'));
    return j;
  }
  const post = (path, body) => api(path, { method: 'POST', body: JSON.stringify(body) });
  // on the phone (not this Mac) show "Log out"
  fetch('/api/auth/state').then(r => r.json()).then(s => { if (!s.local) $('#logoutBtn').hidden = false; }).catch(() => {});
  $('#logoutBtn').onclick = async () => { await fetch('/api/logout', { method: 'POST' }); location.href = '/login?next=/trade'; };

  // ------------------------------------------------------------ formatting (MetaTrader style: 4 033.230)
  function fx(v, d = 2) {
    if (v == null || isNaN(v)) return '—';
    const [i, f] = Math.abs(v).toFixed(d).split('.');
    return (v < 0 ? '-' : '') + i.replace(/\B(?=(\d{3})+(?!\d))/g, ' ') + (f ? '.' + f : '');
  }
  const px = (sym, v) => fx(v, specs[sym] ? specs[sym].digits : 2);
  const money = (v, sign) => v == null ? '—' : (sign && v > 0 ? '+' : '') + fx(v, 2);
  const plClass = v => v > 0 ? 'pos' : v < 0 ? 'neg' : '';
  const ts = iso => { if (!iso) return '—'; const d = new Date(iso), z = n => String(n).padStart(2, '0'); return `${d.getFullYear()}.${z(d.getMonth() + 1)}.${z(d.getDate())} ${z(d.getHours())}:${z(d.getMinutes())}:${z(d.getSeconds())}`; };
  const hm = iso => { const d = new Date(iso), z = n => String(n).padStart(2, '0'); return `${z(d.getHours())}:${z(d.getMinutes())}:${z(d.getSeconds())}`; };
  const sideName = (side, type) => side + (type && type !== 'market' ? ' ' + type : '');

  function toast(text) {
    const t = $('#toast');
    t.textContent = text; t.hidden = false;
    clearTimeout(toast.t); toast.t = setTimeout(() => { t.hidden = true; }, 3500);
  }

  // ------------------------------------------------------------ screens
  function show(s) {
    if (s === 'chart' && wide()) s = screen === 'chart' ? 'trade' : screen;
    screen = s; store.set('screen', s);
    document.querySelectorAll('.scr').forEach(x => x.classList.toggle('on', x.id === 's-' + s || (x.id === 's-chart' && wide())));
    document.querySelectorAll('#bottom button').forEach(b => b.classList.toggle('on', b.dataset.s === s));
    $('#scrTitle').textContent = T(TITLES[s]);
    topActions();
    if (s === 'history') loadHistory();
    if (s === 'messages') loadMessages();
    if (s === 'journal') loadJournal();
    if (s === 'chart' || wide()) { loadCandles(); setTimeout(() => chart.draw(), 0); }
    refresh();
  }

  function topActions() {
    const icons = {
      add: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>',
      sort: '<svg viewBox="0 0 24 24"><path d="M7 4v16M7 20l-3-3M17 4v16M17 4l3 3"/></svg>',
      read: '<svg viewBox="0 0 24 24"><path d="M4 12l5 5L20 6"/></svg>'
    };
    const btn = (id, ic, label) => `<button class="icon" id="${id}" aria-label="${T(label)}" title="${T(label)}">${icons[ic]}</button>`;
    let h = '';
    if (screen === 'trade') h = btn('tSort', 'sort', 'Сортировка') + btn('tAdd', 'add', 'Новый ордер');
    if (screen === 'quotes') h = btn('tAdd', 'add', 'Новый ордер');
    if (screen === 'messages') h = btn('tRead', 'read', 'Отметить прочитанными');
    $('#topActions').innerHTML = h;
    $('#tAdd') && ($('#tAdd').onclick = () => orderSheet({ symbol: chartSym }));
    $('#tSort') && ($('#tSort').onclick = sortSheet);
    $('#tRead') && ($('#tRead').onclick = () => loadMessages(true));
  }

  // ------------------------------------------------------------ data loop (every 2 s)
  async function refresh() {
    if (busy) return;
    busy = true;
    try {
      const posSyms = acc ? [...acc.positions, ...acc.orders].map(p => p.symbol) : [];
      const listAll = screen === 'quotes' || $('#sheet').dataset.kind === 'symbols';
      const want = listAll ? order : [...new Set([chartSym, ...posSyms, ...(sheetSym ? [sheetSym] : [])])];
      const focus = [...new Set([chartSym, ...posSyms, ...(sheetSym ? [sheetSym] : [])])];
      const [q, a] = await Promise.all([
        api('/api/mt/quotes?symbols=' + encodeURIComponent(want.join(',')) + '&focus=' + encodeURIComponent(focus.join(','))),
        api('/api/mt/account')
      ]);
      for (const k in q) { if (quotes[k]) prevQ[k] = quotes[k]; quotes[k] = q[k]; }
      acc = a;
      renderAccount();
      if (screen === 'quotes') renderQuotes();
      if (screen === 'trade') renderPositions();
      renderChartLive();
      updateSheetLive();
    } catch (e) {
      $('#scrSub').textContent = e.message;
    } finally { busy = false; }
  }

  // ------------------------------------------------------------ quotes
  function renderQuotes() {
    $('#quoteList').innerHTML = order.map(sym => {
      const q = quotes[sym] || {}, sp = specs[sym];
      if (q.bid == null) {
        return `<div class="q off" data-sym="${sym}"><div><div class="sym">${sym}</div><div class="meta">${esc(T(sp.name))}</div></div>
          <div class="px" style="grid-column:span 2">${esc(T(q.note || 'загрузка…'))}</div></div>`;
      }
      const p = prevQ[sym] || {};
      const dir = (a, b) => b == null || a === b ? '' : a > b ? 'up' : 'dn';
      const spread = Math.round((q.ask - q.bid) * Math.pow(10, sp.digits));
      const chg = q.change_pct == null ? '' : `<span class="${q.change_pct >= 0 ? 'pos' : 'neg'}">${q.change_pct > 0 ? '+' : ''}${q.change_pct.toFixed(2)}%</span>`;
      return `<div class="q" data-sym="${sym}">
        <div><div class="sym">${sym}${q.spread_real ? '' : '<span class="approx" title="' + T('Спред расчётный') + '">≈</span>'}</div>
          <div class="meta">${hm(q.time || new Date().toISOString())} · ${chg} · ${T('спред {n}', { n: spread })}${q.tradable ? '' : ' · ' + esc(T(q.note || 'закрыто'))}</div></div>
        <div class="px ${dir(q.bid, p.bid)}">${px(sym, q.bid)}<small>${q.low != null ? 'L ' + px(sym, q.low) : ''}</small></div>
        <div class="px ${dir(q.ask, p.ask)}">${px(sym, q.ask)}<small>${q.high != null ? 'H ' + px(sym, q.high) : ''}</small></div></div>`;
    }).join('');
    $('#quoteNote').innerHTML = T('≈ — спред расчётный: бесплатные источники не дают цен покупки и продажи для акций, золота и валют. Крипта — настоящие цены Binance.') +
      (status && !status.twelvedata.key ? '<br>' + T('Золото, серебро и валюты: добавьте бесплатный ключ Twelve Data в Настройках W1ssLock.') : '');
  }
  $('#quoteList').addEventListener('click', e => {
    const row = e.target.closest('.q');
    if (row) symbolActions(row.dataset.sym);
  });

  function symbolActions(sym) {
    openSheet('actions', `<h3>${sym} · ${esc(T(specs[sym].name))}</h3>
      <div class="btns" style="flex-direction:column">
        <button class="buyb" data-a="order">${T('Новый ордер')}</button>
        <button class="neutral" data-a="chart">${T('График')}</button>
        <button class="neutral" data-a="spec">${T('Спецификация')}</button>
      </div>`, sym);
    $('#sheet').onclick = e => {
      const a = e.target.dataset.a;
      if (a === 'order') orderSheet({ symbol: sym });
      if (a === 'chart') { closeSheet(); setChartSymbol(sym); show('chart'); }
      if (a === 'spec') specSheet(sym);
    };
  }

  function specSheet(sym) {
    const sp = specs[sym], q = quotes[sym] || {};
    const m = q.ask ? 0.01 * sp.contract * q.ask / sp.leverage : null;
    const src = { binance: 'Binance — настоящие цены покупки/продажи', finnhub: 'Finnhub — последняя цена, спред расчётный', twelvedata: 'Twelve Data — цена, спред расчётный' }[sp.src];
    openSheet('spec', `<h3>${sym} — ${T('спецификация')}</h3><div class="sum">
      ${row('Описание', esc(T(sp.name)))}${row('Размер контракта', `${fx(sp.contract, 0)} ${T('ед. на 1 лот')}`)}
      ${row('Плечо', '1:' + sp.leverage)}${row('Объём', '0.01 – 50 ' + T('лотов, шаг 0.01'))}
      ${row('Знаков после запятой', sp.digits)}${row('Маржа за 0.01 лота', m ? money(m) + ' USD' : '—')}
      ${row('Источник цен', T(src))}${row('Свопы и комиссии', T('не начисляются (демо)'))}</div>
      <div class="btns"><button class="neutral" data-close>${T('Закрыть')}</button></div>`, sym);
  }

  // ------------------------------------------------------------ account + positions
  function renderAccount() {
    if (!acc) return;
    const lvl = acc.margin_level;
    const cls = lvl == null ? '' : lvl < 100 ? 'bad' : lvl < 200 ? 'warn' : '';
    const has = acc.positions.length > 0;
    $('#accBox').innerHTML = [
      ['Баланс:', fx(acc.balance)], ['Средства:', fx(acc.equity)],
      ...(has ? [['Маржа:', fx(acc.margin)]] : []), ['Свободная маржа:', fx(acc.free_margin)],
      ...(has ? [['Уровень маржи (%):', lvl == null ? '—' : fx(lvl, 2), cls]] : [])
    ].map(([k, v, c]) => `<div class="r ${c || ''}"><span>${T(k)}</span><span>${v}</span></div>`).join('');
    const sub = has ? `<span class="${plClass(acc.profit)}">${money(acc.profit, true)} ${acc.currency}</span>` : `<span class="muted">${fx(acc.balance)} ${acc.currency}</span>`;
    if (screen === 'trade') $('#scrSub').innerHTML = sub; else $('#scrSub').innerHTML = '';
    $('#navTradeLabel').innerHTML = has ? `<b class="${plClass(acc.profit)}">${money(acc.profit, true)}</b>` : T('Торговля');
    $('#msgBadge').hidden = !acc.unread; $('#msgBadge').textContent = acc.unread;
    $('#drAcct').textContent = `${T('Баланс')}: ${fx(acc.balance)} ${acc.currency} · ${T('плечо до 1:30')}`;
  }

  function sorted(list) {
    const by = { symbol: (a, b) => a.symbol.localeCompare(b.symbol), time: (a, b) => (b.open_time || b.time).localeCompare(a.open_time || a.time), profit: (a, b) => (b.profit || 0) - (a.profit || 0) }[sortBy];
    return list.slice().sort(by);
  }

  function renderPositions() {
    if (!acc) return;
    $('#posSortLabel').textContent = T({ symbol: 'по символу', time: 'по времени открытия', profit: 'по прибыли' }[sortBy]);
    $('#posList').innerHTML = acc.positions.length ? sorted(acc.positions).map(p => `
      <div class="p ${openRows.has(p.id) ? 'open' : ''}" data-id="${p.id}">
        <div class="l1"><div><span class="s">${p.symbol},</span> <span class="d ${p.side}">${p.side} ${p.volume.toFixed(2)}</span></div>
          <div class="pl ${plClass(p.profit)}">${money(p.profit)}</div></div>
        <div class="l2"><span>${px(p.symbol, p.open_price)} → ${p.price == null ? '—' : px(p.symbol, p.price)}</span>${p.tradable ? '' : `<span>${T('рынок закрыт')}</span>`}</div>
        <div class="det"><div class="g">
          <div>${T('Открыта')}: <b>${ts(p.open_time)}</b></div><div>#<b>${p.id}</b></div>
          <div>S/L: <b>${p.sl ? px(p.symbol, p.sl) : '—'}</b></div><div>T/P: <b>${p.tp ? px(p.symbol, p.tp) : '—'}</b></div>
          <div>${T('Маржа')}: <b>${fx(p.margin)}</b></div><div>${T('Своп')}: <b>0.00</b></div></div>
          <div class="acts"><button class="close" data-act="close">${T('Закрыть')}</button><button data-act="modify">${T('Изменить')}</button><button data-act="chart">${T('График')}</button></div>
        </div></div>`).join('') : `<div class="empty">${T('Нет открытых позиций. Нажмите + или BUY/SELL на графике.')}</div>`;
    $('#ordHead').hidden = !acc.orders.length;
    $('#ordList').innerHTML = sorted(acc.orders).map(o => `
      <div class="p ${openRows.has(o.id) ? 'open' : ''}" data-id="${o.id}" data-order="1">
        <div class="l1"><div><span class="s">${o.symbol},</span> <span class="d ${o.side}">${sideName(o.side, o.type)} ${o.volume.toFixed(2)}</span></div>
          <div class="muted">${T('по цене')} ${px(o.symbol, o.price)}</div></div>
        <div class="l2"><span>${T('сейчас')} ${quotes[o.symbol] && quotes[o.symbol].bid != null ? px(o.symbol, o.side === 'buy' ? quotes[o.symbol].ask : quotes[o.symbol].bid) : '—'}</span><span>#${o.id}</span></div>
        <div class="det"><div class="g"><div>${T('Создан')}: <b>${ts(o.time)}</b></div><div>#<b>${o.id}</b></div>
          <div>S/L: <b>${o.sl ? px(o.symbol, o.sl) : '—'}</b></div><div>T/P: <b>${o.tp ? px(o.symbol, o.tp) : '—'}</b></div></div>
          <div class="acts"><button class="close" data-act="cancel">${T('Удалить')}</button><button data-act="modify">${T('Изменить')}</button><button data-act="chart">${T('График')}</button></div>
        </div></div>`).join('');
  }

  ['#posList', '#ordList'].forEach(sel => $(sel).addEventListener('click', e => {
    const row = e.target.closest('.p');
    if (!row) return;
    const id = +row.dataset.id;
    const item = [...acc.positions, ...acc.orders].find(x => x.id === id);
    const act = e.target.dataset.act;
    if (!act) { openRows.has(id) ? openRows.delete(id) : openRows.add(id); renderPositions(); return; }
    if (act === 'close') confirmClose(item);
    if (act === 'modify') modifySheet(item);
    if (act === 'cancel') confirmCancel(item);
    if (act === 'chart') { setChartSymbol(item.symbol); show('chart'); }
  }));

  function sortSheet() {
    openSheet('sort', `<h3>${T('Сортировка')}</h3><div class="symlist">
      ${[['symbol', 'Символ'], ['time', 'Время открытия'], ['profit', 'Прибыль']].map(([k, l]) => `<button data-sort="${k}"><span>${T(l)}</span><span>${sortBy === k ? '✓' : ''}</span></button>`).join('')}</div>`);
    $('#sheet').onclick = e => { const b = e.target.closest('[data-sort]'); if (b) { sortBy = b.dataset.sort; store.set('sort', sortBy); closeSheet(); renderPositions(); } };
  }

  // ------------------------------------------------------------ bottom sheets
  let sheetSym = null;
  function openSheet(kind, html, sym) {
    sheetSym = sym || null;
    const s = $('#sheet');
    s.dataset.kind = kind;
    s.innerHTML = '<div class="grab"></div>' + html;
    s.onclick = null;
    s.hidden = false; $('#sheetBg').hidden = false;
  }
  function closeSheet() { $('#sheet').hidden = true; $('#sheetBg').hidden = true; $('#sheet').dataset.kind = ''; sheetSym = null; clearInterval(closeSheet.timer); }
  $('#sheetBg').onclick = closeSheet;
  document.addEventListener('click', e => { if (e.target.matches('[data-close]')) closeSheet(); });
  document.addEventListener('keydown', e => { if (e.key === 'Escape') { closeSheet(); closeDrawer(); } });
  const row = (k, v, cls) => `<div class="r"><span>${T(k)}</span><span class="${cls || ''}">${v}</span></div>`;

  // ------------------------------------------------------------ new order
  function orderSheet(o) {
    const sym = o.symbol && specs[o.symbol] ? o.symbol : chartSym;
    const vol = o.volume || store.get('vol', '0.01');
    openSheet('order', `<h3>${T('Новый ордер')}</h3>
      <label class="f">${T('Инструмент')}<select id="oSym">${order.map(s => `<option value="${s}" ${s === sym ? 'selected' : ''}>${s} — ${esc(T(specs[s].name))}</option>`).join('')}</select></label>
      <label class="f">${T('Тип')}<select id="oType">
        <option value="market">${T('Рыночное исполнение')}</option><option value="buy-limit">Buy Limit</option><option value="sell-limit">Sell Limit</option>
        <option value="buy-stop">Buy Stop</option><option value="sell-stop">Sell Stop</option></select></label>
      <label class="f">${T('Объём, лоты')}<div class="stepper"><button data-step="vol:-1">−</button><input id="oVol" value="${vol}" inputmode="decimal"><button data-step="vol:1">+</button></div></label>
      <div class="chips">${['0.01', '0.05', '0.10', '0.50', '1.00'].map(v => `<button data-vol="${v}">${v}</button>`).join('')}</div>
      <label class="f" id="oPriceF" hidden>${T('Цена ордера')}<div class="stepper"><button data-step="price:-1">−</button><input id="oPrice" inputmode="decimal"><button data-step="price:1">+</button></div></label>
      <div class="two">
        <label class="f">${T('Стоп-лосс')}<div class="stepper"><button data-step="sl:-1">−</button><input id="oSL" inputmode="decimal" placeholder="—"><button data-step="sl:1">+</button></div></label>
        <label class="f">${T('Тейк-профит')}<div class="stepper"><button data-step="tp:-1">−</button><input id="oTP" inputmode="decimal" placeholder="—"><button data-step="tp:1">+</button></div></label>
      </div>
      <div class="live"><div><small>Bid</small><b class="sell" id="oBid">—</b></div><div><small>Ask</small><b class="buy" id="oAsk">—</b></div></div>
      <div class="muted small" id="oInfo" style="margin-bottom:10px"></div>
      <div class="btns" id="oMarketBtns"><button class="sellb" data-send="sell">${T('Sell по рынку')}</button><button class="buyb" data-send="buy">${T('Buy по рынку')}</button></div>
      <div class="btns" id="oPendingBtns" hidden><button class="buyb" data-send="pending">${T('Разместить ордер')}</button></div>`, sym);
    const s = $('#sheet');
    const curSym = () => $('#oSym').value;
    const pointStep = () => { const q = quotes[curSym()] || {}, p = q.bid || 1; const d = specs[curSym()].digits; return Math.max(Math.pow(10, -d), +(p * 0.001).toPrecision(1)); };
    const typeSync = () => {
      const pending = $('#oType').value !== 'market';
      $('#oPriceF').hidden = !pending; $('#oMarketBtns').hidden = pending; $('#oPendingBtns').hidden = !pending;
      if (pending && !$('#oPrice').value) { const q = quotes[curSym()] || {}; if (q.bid) $('#oPrice').value = q.bid.toFixed(specs[curSym()].digits); }
      updateSheetLive();
    };
    s.onchange = e => { if (e.target.id === 'oSym') { sheetSym = curSym(); $('#oPrice').value = ''; $('#oSL').value = ''; $('#oTP').value = ''; refresh(); } typeSync(); };
    s.oninput = () => updateSheetLive();
    s.onclick = e => {
      const t = e.target;
      if (t.dataset.vol) { $('#oVol').value = t.dataset.vol; updateSheetLive(); }
      if (t.dataset.step) {
        const [f, dir] = t.dataset.step.split(':');
        const el = { vol: $('#oVol'), price: $('#oPrice'), sl: $('#oSL'), tp: $('#oTP') }[f];
        const d = f === 'vol' ? 2 : specs[curSym()].digits;
        const q = quotes[curSym()] || {};
        let v = parseFloat((el.value || '').replace(',', '.'));
        if (isNaN(v)) v = f === 'vol' ? 0.01 : (q.bid || 0);
        v += (+dir) * (f === 'vol' ? 0.01 : pointStep());
        el.value = Math.max(f === 'vol' ? 0.01 : 0, v).toFixed(d);
        updateSheetLive();
      }
      if (t.dataset.send) {
        const [side, type] = t.dataset.send === 'pending' ? $('#oType').value.split('-') : [t.dataset.send, 'market'];
        store.set('vol', $('#oVol').value);
        previewOpen({ symbol: curSym(), side, type, volume: $('#oVol').value, price: $('#oPrice').value, sl: $('#oSL').value, tp: $('#oTP').value });
      }
    };
    typeSync();
  }

  function updateSheetLive() {
    const kind = $('#sheet').dataset.kind;
    if (kind !== 'order' || !sheetSym) return;
    const q = quotes[sheetSym] || {}, sp = specs[sheetSym];
    $('#oBid').textContent = q.bid != null ? px(sheetSym, q.bid) : '—';
    $('#oAsk').textContent = q.ask != null ? px(sheetSym, q.ask) : '—';
    const vol = parseFloat(($('#oVol').value || '').replace(',', '.')) || 0;
    const m = q.ask ? vol * sp.contract * q.ask / sp.leverage : null;
    $('#oInfo').innerHTML = q.bid == null ? esc(T(q.note || 'нет данных')) :
      T('Маржа ≈ {m} USD · плечо 1:{l} · свободно {f} USD', { m: fx(m), l: sp.leverage, f: acc ? fx(acc.free_margin) : '—' }) + (q.tradable ? '' : ' · <b class="neg">' + esc(T(q.note || 'торговля недоступна')) + '</b>');
    document.querySelectorAll('#oMarketBtns button').forEach(b => { b.disabled = !q.tradable; });
  }

  // ------------------------------------------------------------ confirmation (step 1 = preview, step 2 = execute ticket)
  async function previewOpen(params) {
    let pv;
    try { pv = await post('/api/mt/preview', { op: 'open', ...params }); } catch (e) { return toast(e.message); }
    const s = pv.summary || {};
    const sym = s.symbol || params.symbol;
    const typeLabel = s.type === 'market' ? `${s.side} ${T('по рынку')}` : sideName(s.side, s.type);
    const body = s.symbol ? `<div class="sum">
        ${row('Инструмент', `${sym} · ${esc(T(s.name))}`)}
        ${row('Операция', `<b class="${s.side}">${typeLabel}</b>`)}
        ${row('Объём', `${s.volume.toFixed(2)} ${T('лота')} (${fx(s.units, s.units < 1 ? 4 : 2)} ${T('ед.')})`)}
        ${row(s.type === 'market' ? 'Цена исполнения ≈' : 'Цена ордера', px(sym, s.price))}
        ${row('Стоп-лосс', s.sl ? px(sym, s.sl) : '—')}${row('Тейк-профит', s.tp ? px(sym, s.tp) : '—')}
        ${row('Маржа', `${money(s.margin)} USD (1:${s.leverage})`)}
        ${row('Объём позиции', money(s.notional) + ' USD')}
        ${s.type === 'market' ? row('Свободная маржа после', money(s.free_margin_after) + ' USD', s.free_margin_after < 0 ? 'neg' : '') + row('Уровень маржи после', s.margin_level_after == null ? '—' : fx(s.margin_level_after, 1) + '%') : ''}
        ${row('Убыток при стоп-лоссе', s.loss_at_sl == null ? T('не ограничен') : money(s.loss_at_sl) + ' USD', 'neg')}
        ${row('Прибыль при тейк-профите', s.profit_at_tp == null ? '—' : money(s.profit_at_tp, true) + ' USD', 'pos')}
        ${row('Спред (стоимость)', `${money(s.spread_cost)} USD${s.spread_real ? '' : ' ≈'}`)}
        ${row('Источник цены', esc(s.source))}</div>` : '';
    confirmSheet(T('Подтвердите ордер'), body, pv, s.type === 'market' ? (s.side === 'buy' ? 'buyb' : 'sellb') : 'buyb', T('Подтвердить'), sym);
  }

  async function confirmClose(p) {
    let pv;
    try { pv = await post('/api/mt/preview', { op: 'close', position_id: p.id }); } catch (e) { return toast(e.message); }
    const s = pv.summary || {};
    const body = s.symbol ? `<div class="sum">${row('Позиция', `#${s.id} ${s.symbol}, <b class="${s.side}">${s.side} ${s.volume.toFixed(2)}</b>`)}
      ${row('Цена открытия', px(s.symbol, s.open_price))}${row('Цена закрытия ≈', px(s.symbol, s.price))}
      ${row('Результат', money(s.profit, true) + ' USD', plClass(s.profit))}</div>` : '';
    confirmSheet(T('Закрыть позицию?'), body, pv, 'sellb', T('Закрыть позицию'), p.symbol);
  }

  function confirmSheet(title, body, pv, cls, label, sym) {
    const list = [...(pv.errors || []).map(e => `<li class="err">${esc(e)}</li>`), ...(pv.warnings || []).map(w => `<li>${esc(w)}</li>`)].join('');
    openSheet('confirm', `<h3>${title}</h3>${body}${list ? `<ul class="warns">${list}</ul>` : ''}
      <div class="muted small" id="cTimer" style="margin-bottom:8px"></div>
      <div class="btns"><button class="neutral" data-close>${T('Отмена')}</button>
      <button class="${cls}" id="cGo" ${pv.ticket ? '' : 'disabled'}>${label}</button></div>`, sym);
    if (!pv.ticket) return;
    let left = pv.expires_in;
    const tick = () => { left--; $('#cTimer') && ($('#cTimer').textContent = left > 0 ? T('Подтверждение действует ещё {s} с', { s: left }) : T('Подтверждение устарело — откройте заново')); if (left <= 0) { $('#cGo').disabled = true; clearInterval(closeSheet.timer); } };
    tick(); closeSheet.timer = setInterval(tick, 1000);
    $('#cGo').onclick = async () => {
      const b = $('#cGo');
      if (b.disabled) return;
      b.disabled = true; b.textContent = T('Отправляю…'); // one click = one order
      try {
        const r = await post('/api/mt/execute', { ticket: pv.ticket });
        closeSheet();
        toast(r.order ? T('Отложенный ордер #{id} размещён', { id: r.order.id }) : r.position ? T('Позиция #{id} открыта', { id: r.position.id }) : T('Позиция закрыта: {p} USD', { p: money(r.deal.profit, true) }));
        refresh();
      } catch (e) { b.textContent = label; toast(e.message); }
    };
  }

  function modifySheet(item) {
    const isOrder = item.kind === 'order';
    openSheet('modify', `<h3>${T('Изменить')} #${item.id} ${item.symbol}</h3>
      ${isOrder ? `<label class="f">${T('Цена ордера')}<input id="mPrice" value="${item.price}" inputmode="decimal"></label>` : ''}
      <div class="two"><label class="f">${T('Стоп-лосс')}<input id="mSL" value="${item.sl || ''}" inputmode="decimal" placeholder="—"></label>
      <label class="f">${T('Тейк-профит')}<input id="mTP" value="${item.tp || ''}" inputmode="decimal" placeholder="—"></label></div>
      <div class="muted small" style="margin-bottom:10px">${T('Пустое поле — без уровня.')} ${T('Сейчас')}: ${quotes[item.symbol] && quotes[item.symbol].bid != null ? px(item.symbol, quotes[item.symbol].bid) + ' / ' + px(item.symbol, quotes[item.symbol].ask) : '—'}</div>
      <div class="btns"><button class="neutral" data-close>${T('Отмена')}</button><button class="buyb" id="mGo">${T('Сохранить')}</button></div>`, item.symbol);
    $('#mGo').onclick = async () => {
      try {
        await post('/api/mt/modify', { id: item.id, sl: $('#mSL').value, tp: $('#mTP').value, price: isOrder ? $('#mPrice').value : null });
        closeSheet(); toast(T('Изменено')); refresh();
      } catch (e) { toast(e.message); }
    };
  }

  function confirmCancel(o) {
    openSheet('cancel', `<h3>${T('Удалить ордер #{id}?', { id: o.id })}</h3><p class="muted">${o.symbol} ${sideName(o.side, o.type)} ${o.volume.toFixed(2)} @ ${px(o.symbol, o.price)}</p>
      <div class="btns"><button class="neutral" data-close>${T('Отмена')}</button><button class="sellb" id="xGo">${T('Удалить')}</button></div>`);
    $('#xGo').onclick = async () => { try { await post('/api/mt/cancel', { id: o.id }); closeSheet(); toast(T('Ордер удалён')); refresh(); } catch (e) { toast(e.message); } };
  }

  // ------------------------------------------------------------ chart
  $('#tfs').innerHTML = TF.map(t => `<button data-tf="${t}">${t}</button>`).join('');
  $('#tfs').onclick = e => { if (e.target.dataset.tf) { tf = e.target.dataset.tf; store.set('tf', tf); loadCandles(); } };
  $('#chSymbol').onclick = () => {
    openSheet('symbols', `<h3>${T('Инструмент')}</h3><div class="symlist">${order.map(s => `<button data-sym="${s}"><span><b>${s}</b> <span class="muted small">${esc(T(specs[s].name))}</span></span><span class="muted">${quotes[s] && quotes[s].bid != null ? px(s, quotes[s].bid) : ''}</span></button>`).join('')}</div>`);
    $('#sheet').onclick = e => { const b = e.target.closest('[data-sym]'); if (b) { closeSheet(); setChartSymbol(b.dataset.sym); } };
  };
  function setChartSymbol(sym) { chartSym = sym; store.set('sym', sym); loadCandles(); refresh(); }

  let candleReq = 0;
  async function loadCandles() {
    const my = ++candleReq;
    $('#chSymbol').textContent = chartSym;
    document.querySelectorAll('#tfs button').forEach(b => b.classList.toggle('on', b.dataset.tf === tf));
    $('#chartMsg').textContent = T('загрузка…');
    try {
      const d = await api(`/api/mt/candles?symbol=${chartSym}&tf=${tf}`);
      if (my !== candleReq) return;
      chart.setData(d.bars, specs[chartSym].digits, TF_SEC[tf]);
      $('#chartMsg').textContent = d.bars.length ? '' : T(d.note || 'Нет данных');
      $('#chSource').textContent = `${chartSym} · ${tf} · ${d.source}` + (d.note && d.bars.length ? ' · ' + T('свечи из собственных замеров') : '');
      $('#chSource').title = d.note ? T(d.note) : '';
      renderChartLive();
    } catch (e) { if (my === candleReq) $('#chartMsg').textContent = e.message; }
  }
  setInterval(() => { if (screen === 'chart' || wide()) loadCandles(); }, 60000);

  function renderChartLive() {
    const q = quotes[chartSym] || {};
    $('#ocBid').textContent = q.bid != null ? px(chartSym, q.bid) : '—';
    $('#ocAsk').textContent = q.ask != null ? px(chartSym, q.ask) : '—';
    $('#ocBuy').disabled = $('#ocSell').disabled = !q.tradable;
    chart.setQuote(q.bid ?? null, q.ask ?? null);
    if (!acc) return;
    const lines = [];
    acc.positions.filter(p => p.symbol === chartSym).forEach(p => {
      lines.push({ price: p.open_price, color: p.side === 'buy' ? '#3b82f6' : '#ef4444', dash: [6, 4], label: `#${p.id} ${p.side} ${p.volume.toFixed(2)}  ${money(p.profit, true)}` });
      if (p.sl) lines.push({ price: p.sl, color: '#ef4444', dash: [2, 3], label: `SL #${p.id}` });
      if (p.tp) lines.push({ price: p.tp, color: '#22c55e', dash: [2, 3], label: `TP #${p.id}` });
    });
    acc.orders.filter(o => o.symbol === chartSym).forEach(o => {
      lines.push({ price: o.price, color: '#f59e0b', dash: [8, 4], label: `#${o.id} ${sideName(o.side, o.type)} ${o.volume.toFixed(2)}` });
      if (o.sl) lines.push({ price: o.sl, color: '#ef4444', dash: [2, 3], label: `SL #${o.id}` });
      if (o.tp) lines.push({ price: o.tp, color: '#22c55e', dash: [2, 3], label: `TP #${o.id}` });
    });
    chart.setLines(lines);
  }

  const ocVol = $('#ocVol');
  ocVol.value = store.get('vol', '0.01');
  const stepVol = d => { const v = Math.max(0.01, (parseFloat(ocVol.value.replace(',', '.')) || 0.01) + d); ocVol.value = v.toFixed(2); store.set('vol', ocVol.value); };
  $('#ocMinus').onclick = () => stepVol(-0.01);
  $('#ocPlus').onclick = () => stepVol(0.01);
  ocVol.onchange = () => stepVol(0);
  // one-click buttons still go through the confirmation sheet
  $('#ocBuy').onclick = () => previewOpen({ symbol: chartSym, side: 'buy', type: 'market', volume: ocVol.value });
  $('#ocSell').onclick = () => previewOpen({ symbol: chartSym, side: 'sell', type: 'market', volume: ocVol.value });
  $('#chOrder').onclick = () => orderSheet({ symbol: chartSym, volume: ocVol.value });

  // ------------------------------------------------------------ history
  function historyQuery() {
    const p = $('#hPeriod').value;
    const q = new URLSearchParams();
    if (p === 'custom') { if ($('#hFrom').value) q.set('from', $('#hFrom').value); if ($('#hTo').value) q.set('to', $('#hTo').value); }
    else if (p !== 'all') { const d = new Date(); d.setHours(0, 0, 0, 0); d.setDate(d.getDate() - (+p - 1)); q.set('from', d.toISOString()); }
    if ($('#hSymbol').value) q.set('symbol', $('#hSymbol').value);
    if ($('#hSide').value) q.set('side', $('#hSide').value);
    return q.toString();
  }
  async function loadHistory() {
    $('#hCustom').hidden = $('#hPeriod').value !== 'custom';
    const h = await api('/api/mt/history?' + historyQuery());
    const cur = $('#hSymbol').value;
    $('#hSymbol').innerHTML = `<option value="">${T('Все символы')}</option>` + h.symbols.map(s => `<option ${s === cur ? 'selected' : ''}>${s}</option>`).join('');
    const sm = h.summary;
    $('#hSummary').innerHTML = [
      ['Прибыль:', money(sm.profit), 'pos'], ['Убыток:', money(sm.loss), 'neg'], ['Итог:', money(sm.net, true), plClass(sm.net)],
      ['Сделок:', sm.count], ['Прибыльных:', sm.win_rate == null ? '—' : sm.win_rate + '%'],
      ['Средняя прибыльная:', money(sm.avg_win)], ['Средняя убыточная:', money(sm.avg_loss)], ['Объём, лоты:', fx(sm.volume)]
    ].map(([k, v, c]) => `<div class="r"><span>${T(k)}</span><span class="${c || ''}">${v}</span></div>`).join('');
    $('#hList').innerHTML = h.deals.length ? h.deals.map(d => `
      <div class="p" data-id="${d.id}">
        <div class="l1"><div><span class="s">${d.symbol},</span> <span class="d ${d.side}">${d.side} ${d.volume.toFixed(2)}</span></div><div class="pl ${plClass(d.profit)}">${money(d.profit)}</div></div>
        <div class="l2"><span>${px(d.symbol, d.open_price)} → ${px(d.symbol, d.close_price)}</span><span>${ts(d.close_time)}</span></div>
        <div class="det"><div class="g"><div>${T('Открыта')}: <b>${ts(d.open_time)}</b></div><div>#<b>${d.id}</b></div>
          <div>${T('Закрыта')}: <b>${ts(d.close_time)}</b></div><div>${T('Причина')}: <b>${T(REASON[d.reason] || d.reason)}</b></div>
          <div>S/L: <b>${d.sl ? px(d.symbol, d.sl) : '—'}</b></div><div>T/P: <b>${d.tp ? px(d.symbol, d.tp) : '—'}</b></div></div></div></div>`).join('')
      : `<div class="empty">${T('За этот период сделок нет.')}</div>`;
  }
  ['#hPeriod', '#hSymbol', '#hSide', '#hFrom', '#hTo'].forEach(s => $(s).addEventListener('change', loadHistory));
  $('#hList').addEventListener('click', e => { const r = e.target.closest('.p'); if (r) r.classList.toggle('open'); });

  // ------------------------------------------------------------ messages / journal
  async function loadMessages(markRead) {
    const list = await api('/api/mt/messages' + (markRead || screen === 'messages' ? '?read=1' : ''));
    $('#msgList').innerHTML = list.length ? list.map(m => `<div class="m k-${m.kind} ${m.read ? '' : 'unread'}"><div class="dot"></div><div><div class="txt">${esc(m.text)}</div><div class="t">${ts(m.at)}</div></div></div>`).join('')
      : `<div class="empty">${T('Сообщений пока нет: здесь будут исполнения ордеров, стоп-лоссы, тейк-профиты и предупреждения о марже.')}</div>`;
    if (acc) { acc.unread = 0; renderAccount(); }
  }
  async function loadJournal() {
    const d = await api('/api/dashboard');
    $('#journal').textContent = (d.log || []).slice().reverse().join('\n') || '—';
  }

  // ------------------------------------------------------------ side menu
  function openDrawer() { $('#drawer').hidden = false; $('#drawerBg').hidden = false; }
  function closeDrawer() { $('#drawer').hidden = true; $('#drawerBg').hidden = true; }
  $('#menuBtn').onclick = openDrawer;
  $('#drawerBg').onclick = closeDrawer;
  $('#drawer').addEventListener('click', e => {
    const b = e.target.closest('button');
    if (!b) return;
    if (b.dataset.go) { closeDrawer(); show(b.dataset.go); }
    if (b.dataset.info) { closeDrawer(); infoSheet(b.dataset.info); }
  });

  function infoSheet(kind) {
    const pages = {
      community: [T('Сообщество трейдеров'), T('В личном приложении нет общего чата. Telegram-каналы трейдеров в вашей сети заблокированы, а исследования показывают, что «успешные сделки» в популярных каналах часто выборочные или связаны со схемами накачки цены. Поэтому приложение их не копирует. Проверенные новости — в разделе «Новости».')],
      guide: [T('Руководство'), [
        T('<b>Котировки</b> — цены Bid (продажа) и Ask (покупка). Нажмите на строку: новый ордер, график, спецификация.'),
        T('<b>Графики</b> — колесо мыши или два пальца: масштаб; перетаскивание: прокрутка; двойной щелчок: сброс. Линии: синяя/красная — вход, красная пунктирная — SL, зелёная — TP, жёлтая — отложенный ордер.'),
        T('<b>Торговля</b> — баланс, средства (баланс + плавающий результат), маржа, свободная маржа и уровень маржи. При уровне ниже 100% — маржин-колл, ниже 50% — позиции закрываются принудительно.'),
        T('<b>Лот</b>: золото 1 лот = 100 унций, валюты 1 лот = 100 000, акции 1 лот = 100 штук, крипта 1 лот = 1 монета. Минимум 0.01.'),
        T('<b>Каждый ордер</b> показывает маржу, объём позиции и убыток при стоп-лоссе и требует подтверждения. Одно подтверждение — один ордер.'),
        T('<b>Правило профессионалов</b>: риск 0,5–2% счёта на сделку и всегда стоп-лосс.')
      ].map(p => `<p>${p}</p>`).join('')],
      about: [T('О программе'), [
        T('W1ssLock Trade — учебный терминал в стиле мобильного торгового терминала. <b>Только виртуальные деньги</b>: подключения к реальному брокеру нет, реальные ордера не отправляются.'),
        T('Цены: Binance (крипта, настоящие Bid/Ask и свечи), Finnhub (акции США, спред расчётный, свечи из собственных замеров), Twelve Data (золото, серебро и валюты по бесплатному ключу).'),
        T('Демо-счёт отдельный от автоматического новостного трейдера W1ssLock, чтобы ручные сделки не влияли на его обучение.')
      ].map(p => `<p>${p}</p>`).join('')]
    };
    if (kind === 'reset') {
      openSheet('reset', `<h3>${T('Сбросить демо-счёт?')}</h3><p class="muted">${T('Все позиции, ордера и история демо-счёта будут удалены, баланс снова станет 10 000 USD. Это нельзя отменить.')}</p>
        <div class="btns"><button class="neutral" data-close>${T('Отмена')}</button><button class="sellb" id="rGo">${T('Сбросить')}</button></div>`);
      $('#rGo').onclick = async () => { try { await post('/api/mt/reset', { confirm: 'RESET' }); closeSheet(); toast(T('Демо-счёт сброшен')); refresh(); } catch (e) { toast(e.message); } };
      return;
    }
    const [title, text] = pages[kind];
    openSheet('info', `<h3>${title}</h3><div class="info">${kind === 'community' ? `<p>${text}</p>` : text}</div><div class="btns"><button class="neutral" data-close>${T('Закрыть')}</button></div>`);
  }

  // ------------------------------------------------------------ start
  document.querySelectorAll('#bottom button').forEach(b => { b.onclick = () => show(b.dataset.s); });
  window.addEventListener('resize', () => show(screen));
  (async () => {
    try {
      const d = await api('/api/mt/symbols');
      status = d.status;
      d.symbols.forEach(s => { specs[s.symbol] = s; });
      order = d.symbols.map(s => s.symbol);
      if (!specs[chartSym]) chartSym = 'BTCUSD';
      show(screen);
      setInterval(refresh, 2000);
    } catch (e) { $('#scrSub').textContent = e.message; }
  })();
})();
