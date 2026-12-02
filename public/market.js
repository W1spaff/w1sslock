'use strict';
// Market tab: watchlist, instrument page with a TradingView chart and direct links to trading websites.
// Uses helpers from app.js: $, esc, api, table, cls, pct, usd, eur, time, ago, dirTag, EVENT_RU, STATUS_TAG.
(function () {
  let selected = null, list = null, chartFor = null;
  try { selected = localStorage.getItem('newslab-ticker'); } catch {}

  const LINKS = t => [
    ['TradingView', `https://www.tradingview.com/chart/?symbol=${encodeURIComponent(t)}`],
    ['Yahoo Finance', `https://finance.yahoo.com/quote/${encodeURIComponent(t)}`],
    ['Finviz', `https://finviz.com/quote.ashx?t=${encodeURIComponent(t)}`],
    ['Investing.com', `https://www.investing.com/search/?q=${encodeURIComponent(t)}`],
    ['Отчёты в SEC', `https://www.sec.gov/cgi-bin/browse-edgar?action=getcompany&CIK=${encodeURIComponent(t)}&owner=include&count=40`]
  ];
  const GROUP_RU = { positions: 'Открытые позиции', signals: 'Сигналы за 24 ч', portfolio: 'Мой портфель', watchlist: 'Избранное' };

  async function loadList() {
    list = await api('/api/market');
    $('#mkUniverse').innerHTML = Object.entries(list.universe).map(([t, n]) => `<option value="${t}">${esc(n)}</option>`).join('');
    const seen = new Set();
    $('#mkGroups').innerHTML = Object.entries(list.groups).map(([g, ts]) => {
      const uniq = ts.filter(t => !seen.has(t + g));
      if (!uniq.length) return '';
      return `<div class="mk-group"><h3>${GROUP_RU[g]}</h3>${uniq.map(t => {
        const q = list.quotes[t], name = list.universe[t] || '';
        return `<div class="mk-row ${t === selected ? 'active' : ''}" data-open="${esc(t)}">
          <div><b>${esc(t)}</b><div class="nm">${esc(name)}</div></div>
          <div class="px">${q ? usd(q.price) : '<span class="muted small">нет цены</span>'}${q && q.change_pct != null ? `<div class="small ${cls(q.change_pct)}">${pct(q.change_pct)}</div>` : ''}</div></div>`;
      }).join('')}</div>`;
    }).join('') + (list.prices_available ? '' : '<p class="muted small">Цены появятся после добавления ключа Finnhub в «Настройках». График TradingView работает и без него.</p>');
    if (!selected) selected = list.groups.positions[0] || list.groups.watchlist[0] || 'SPY';
  }

  async function loadTicker(t) {
    selected = t;
    try { localStorage.setItem('newslab-ticker', t); } catch {}
    document.querySelectorAll('.mk-row').forEach(r => r.classList.toggle('active', r.dataset.open === t));
    const d = await api('/api/market/ticker?t=' + encodeURIComponent(t));
    const q = d.quote, ch = q && q.prev_close ? (q.price / q.prev_close - 1) * 100 : null;
    const broker = d.broker_url_template ? d.broker_url_template.replace('{ticker}', encodeURIComponent(t)) : null;
    $('#mkHead').innerHTML = `
      <div class="card-h" style="align-items:flex-start">
        <div>
          <h2 style="font-size:20px">${esc(t)} <span class="muted" style="font-weight:400;font-size:14px">${esc(d.name || '')}</span></h2>
          ${d.profile ? `<div class="muted small">${esc(d.profile.finnhubIndustry || '')}${d.profile.exchange ? ' · ' + esc(d.profile.exchange) : ''}${d.profile.marketCapitalization ? ' · ' + T('капитализация ${v} млрд', { v: Math.round(d.profile.marketCapitalization / 1000).toLocaleString(LOCALE) }) : ''}</div>` : ''}
        </div>
        <button class="btn" id="mkWatch">${d.watched ? '★ В избранном' : '☆ В избранное'}</button>
      </div>
      ${q ? `<div class="mk-price">${usd(q.price)} <span class="${cls(ch)}" style="font-size:16px">${pct(ch)}</span></div>
        <div class="muted small">${q.fresh ? T('биржа открыта') : T('биржа закрыта — последняя цена')} · ${T('обновлено {t}', { t: time(q.time) })}</div>` : '<div class="muted">Нет цены (нужен ключ Finnhub)</div>'}
      <div class="mk-links">${broker ? `<a class="broker" href="${safeUrl(broker)}" target="_blank" rel="noopener">Открыть у брокера ↗</a>` : ''}
        ${LINKS(t).map(([n, u]) => `<a href="${esc(u)}" target="_blank" rel="noopener">${n} ↗</a>`).join('')}</div>`;
    $('#mkWatch').onclick = async () => { await api('/api/market/watch', { method: 'POST', body: JSON.stringify({ ticker: t, on: !d.watched }) }); await loadList(); loadTicker(t); };
    renderChart(t);
    renderApp(d);
    renderRecs(d.recommendations);
    $('#mkNews').innerHTML = d.company_news.length ? d.company_news.map(n => `<div style="padding:6px 0;border-top:1px solid var(--line)">
      <a href="${safeUrl(n.url)}" target="_blank" rel="noopener">${esc(n.headline)}</a><div class="muted small">${esc(n.source)} · ${ago(n.time)}</div></div>`).join('')
      : `<div class="empty">${list && list.prices_available ? 'Нет новостей от проверенных изданий за неделю (у ETF новостей компании нет).' : 'Нужен ключ Finnhub.'}</div>`;
  }

  function renderChart(t) {
    if (chartFor === t) return;
    chartFor = t;
    const dark = matchMedia('(prefers-color-scheme: dark)').matches;
    const box = $('#mkChart');
    box.innerHTML = '<div class="tradingview-widget-container" style="height:100%;width:100%"><div class="tradingview-widget-container__widget" style="height:100%;width:100%"></div></div>';
    const s = document.createElement('script');
    s.src = 'https://s3.tradingview.com/external-embedding/embed-widget-advanced-chart.js';
    s.async = true;
    s.textContent = JSON.stringify({
      autosize: true, symbol: t, interval: '5', timezone: 'Europe/Kyiv', theme: dark ? 'dark' : 'light', style: '1',
      locale: 'ru', allow_symbol_change: false, calendar: false, support_host: 'https://www.tradingview.com'
    });
    box.firstChild.appendChild(s);
  }

  function renderApp(d) {
    const parts = [];
    if (d.holding.length) parts.push(`<p class="small"><b>У вас в портфеле:</b> ${d.holding.map(h => T('{q} шт. по {p}', { q: h.qty, p: usd(h.buy_price) })).join(', ')}</p>`);
    if (d.positions.length) parts.push(table(['Открыто', 'Вход', 'Сейчас', 'Результат'], d.positions.map(p => [dirTag(p.direction), usd(p.entry_price), usd(p.last_price), `<span class="${cls(p.unrealized_pct)}">${pct(p.unrealized_pct)}</span>`]), [1, 2, 3]));
    if (d.rules.length) parts.push(table(['Правило', 'Сделок', 'Прибыльных', 'Итог'], d.rules.map(r => [`${esc(T(EVENT_RU[r.event_type] || r.event_type))} ${dirTag(r.direction)}`, r.trades, r.win_rate + '%', `<span class="${cls(r.pnl_eur)}">${eur(r.pnl_eur, true)}</span>`]), [1, 2, 3]));
    if (d.stories.length) parts.push('<h3 class="h3">Новости с сигналом по этому инструменту</h3>' + d.stories.map(st => `<div style="padding:6px 0;border-top:1px solid var(--line)">
      <div class="small">${esc(st.headline)}</div>
      <div class="muted small">${ago(st.first_seen)} · <span class="tag ${STATUS_TAG[st.status] || ''}">${esc(st.status_ru || '')}</span>
      ${st.signal ? ` · ${dirTag(st.signal.direction)} ${Math.round(st.signal.confidence * 100)}%` : ''}</div>
      ${st.signal && st.signal.reason_ru ? `<div class="muted small">${esc(st.signal.reason_ru)}</div>` : ''}</div>`).join(''));
    if (d.trades.length) parts.push('<h3 class="h3">Виртуальные сделки</h3>' + table(['Закрыта', '', 'Результат'], d.trades.map(x => [time(x.closed_at), dirTag(x.direction), `<span class="${cls(x.pnl_eur)}">${eur(x.pnl_eur, true)}</span>`]), [2]));
    $('#mkApp').innerHTML = parts.join('') || '<div class="empty">Приложение пока не торговало этим инструментом и не видело по нему новостей.</div>';
  }

  function renderRecs(recs) {
    if (!recs || !recs.length) {
      $('#mkRecs').innerHTML = `<div class="empty">${list && list.prices_available ? 'Нет данных (для ETF аналитики рекомендаций не дают).' : 'Нужен ключ Finnhub.'}</div>`;
      return;
    }
    const keys = [['strongBuy', 'Активно покупать', '#0f8a5f'], ['buy', 'Покупать', '#3ccf91'], ['hold', 'Держать', '#98a2b3'], ['sell', 'Продавать', '#ff8a7a'], ['strongSell', 'Активно продавать', '#c8372d']];
    $('#mkRecs').innerHTML = recs.map(r => {
      const total = keys.reduce((a, [k]) => a + (r[k] || 0), 0) || 1;
      return `<div class="small muted">${esc(r.period)} · ${T('{n} аналитиков', { n: total })}</div><div class="recbar">${keys.map(([k, , c]) => r[k] ? `<span style="width:${r[k] / total * 100}%;background:${c}" title="${k}">${r[k]}</span>` : '').join('')}</div>`;
    }).join('') + `<div class="legend">${keys.map(([, n, c]) => `<span><i style="background:${c}"></i>${n}</span>`).join('')}</div>
      <p class="muted small">Это консенсус аналитиков Уолл-стрит, а не рекомендация приложения.</p>`;
  }

  $('#mkGroups').addEventListener('click', e => { const r = e.target.closest('[data-open]'); if (r) loadTicker(r.dataset.open); });
  $('#mkAdd').addEventListener('submit', e => { e.preventDefault(); const t = $('#mkInput').value.trim().toUpperCase(); if (t) { $('#mkInput').value = ''; loadTicker(t); } });

  // Any ticker shown anywhere in the app opens here.
  window.openTicker = t => { selected = t; showTab('market'); };
  document.addEventListener('click', e => {
    const a = e.target.closest('a.tk');
    if (a) { e.preventDefault(); window.openTicker(a.dataset.ticker); }
  });

  window.MarketTab = {
    async load() { await loadList(); await loadTicker(selected); }
  };
})();
