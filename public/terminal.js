'use strict';
// Trading terminal: market overview, mood, world sessions, economic and earnings calendars,
// own alerts and a position-size calculator. Also the risk panel (Overview) and professional statistics (Statistics).
// Uses helpers from app.js: $, esc, eur, usd, pct, cls, time, tk, kpi, table, api, T.
(function () {
  const GROUP_RU = { indices: 'Индексы', sectors: 'Секторы', commodities: 'Сырьё', bonds: 'Облигации', world: 'Мир', crypto: 'Крипто', fear: 'Страх' };
  const REGIME = {
    calm: ['Спокойный рынок', 'ok', 'Индикатор страха падает, рынок растёт.'],
    normal: ['Обычный рынок', '', 'Без сильного страха или эйфории.'],
    stress: ['Паника на рынке', 'bad', 'Индикатор страха резко вырос или S&P 500 упал на 2%+. Приложение открывает сделки вдвое меньше.'],
    unknown: ['Нет данных', 'wait', 'Нужны цены (ключ Finnhub).']
  };
  const WEEKDAYS = ['Вс', 'Пн', 'Вт', 'Ср', 'Чт', 'Пт', 'Сб'];
  let econFilter = 'high';
  let data = null;
  try { econFilter = localStorage.getItem('newslab-econ') || 'high'; } catch {}

  const until = iso => {
    const m = Math.round((new Date(iso) - Date.now()) / 60000);
    if (m < 0) return ago(iso);
    if (m < 60) return T('через {m} мин', { m });
    if (m < 1440) return T('через {h} ч {m} мин', { h: Math.floor(m / 60), m: m % 60 });
    return T('через {d} дн', { d: Math.floor(m / 1440) });
  };
  const impactTag = i => `<span class="tag ${i === 'high' ? 'bad' : i === 'medium' ? 'wait' : ''}">${i === 'high' ? T('высокая') : i === 'medium' ? T('средняя') : T('низкая')}</span>`;

  async function load() {
    data = await api('/api/terminal');
    renderHead();
    renderOverview();
    renderEconomic();
    renderEarnings();
    loadAlerts();
  }

  function renderHead() {
    const r = REGIME[data.regime] || REGIME.unknown;
    const st = data.status || {};
    const ev = data.next_big_event;
    $('#tmHead').innerHTML = [
      kpi('Настроение рынка', `<span class="tag ${r[1]}" style="font-size:15px">${T(r[0])}</span>`, T(r[2])),
      kpi('Биржа США', st.isOpen ? `<span class="pos">${T('открыта')}</span>` : `<span class="muted">${T('закрыта')}</span>`,
        st.holiday ? T('праздник: {h}', { h: esc(st.holiday) }) : st.session ? T('сессия: {s}', { s: esc(st.session) }) : ''),
      kpi('Ближайшая важная публикация', ev ? esc(ev.title) : '—', ev ? `${esc(ev.country)} · ${time(ev.time)} · ${until(ev.time)}` : T('на этой неделе больше нет')),
      kpi('Отчёты компаний за 7 дней', String(data.earnings_count || 0), T('из них ваших и отслеживаемых: {n}', { n: (data.earnings_mine || []).length }))
    ].join('');
    $('#tmSessions').innerHTML = data.sessions.map(s => `<div class="sess ${s.open ? 'open' : ''}">
      <div class="sess-n">${esc(s.name)}</div>
      <div class="sess-t">${esc(s.local_time)}</div>
      <div class="small muted">${s.open ? T('открыта · закроется через {m} мин', { m: s.minutes_to_change }) : s.minutes_to_change != null ? T('откроется через {m} мин', { m: s.minutes_to_change }) : T('закрыта')}</div>
      <div class="small muted">${esc(s.opens_at)}–${esc(s.closes_at)}</div></div>`).join('');
  }

  function tile(t) {
    const q = data.overview[t];
    const ch = q && q.change_pct;
    const strength = ch == null ? 0 : Math.min(Math.abs(ch) / 3, 1);
    const bg = ch == null ? '' : `background:color-mix(in srgb,var(${ch >= 0 ? '--pos' : '--neg'}) ${Math.round(6 + strength * 30)}%,var(--panel))`;
    return `<div class="tile" style="${bg}" data-ticker="${esc(t)}" title="${T('Открыть график и ссылки')}">
      <div class="tile-t">${esc(t)}</div><div class="tile-n">${esc(data.names[t] || '')}</div>
      <div class="tile-v">${q ? usd(q.price) : '—'}</div><div class="tile-c ${cls(ch)}">${pct(ch)}</div></div>`;
  }

  function renderOverview() {
    $('#tmOverview').innerHTML = Object.entries(data.groups).map(([g, list]) =>
      `<div class="tm-group"><div class="st-label">${T(GROUP_RU[g] || g)}</div><div class="tiles">${list.map(tile).join('')}</div></div>`).join('');
    const rows = Object.entries(data.overview).filter(([, q]) => q && q.change_pct != null).sort((a, b) => b[1].change_pct - a[1].change_pct);
    const line = ([t, q]) => [tk(t), esc(data.names[t] || ''), `<span class="${cls(q.change_pct)}">${pct(q.change_pct)}</span>`];
    $('#tmMovers').innerHTML = rows.length ? `<div class="grid2 even">
      <div><div class="st-label">Лидеры роста</div>${table(['Тикер', 'Что это', 'Сегодня'], rows.slice(0, 5).map(line), [2])}</div>
      <div><div class="st-label">Лидеры падения</div>${table(['Тикер', 'Что это', 'Сегодня'], rows.slice(-5).reverse().map(line), [2])}</div></div>`
      : `<div class="empty">${T('Нет цен — добавьте ключ Finnhub в «Настройках».')}</div>`;
  }

  function renderEconomic() {
    document.querySelectorAll('#tmEconSeg button').forEach(b => b.classList.toggle('active', b.dataset.f === econFilter));
    let ev = data.economic || [];
    if (econFilter === 'high') ev = ev.filter(e => e.impact === 'high');
    if (econFilter === 'usdeur') ev = ev.filter(e => ['USD', 'EUR'].includes(e.country) && e.impact !== 'low');
    const now = Date.now();
    ev = ev.filter(e => now - new Date(e.time) < 6 * 3600000); // past releases: only the last 6 hours
    $('#tmEcon').innerHTML = ev.length ? table(['Когда', 'Страна', 'Событие', 'Важность', 'Прогноз', 'Было'],
      ev.map(e => {
        const past = new Date(e.time) < now;
        return [`<span class="nowrap ${past ? 'muted' : ''}">${time(e.time)}<br><span class="small">${until(e.time)}</span></span>`, esc(e.country),
          `<span class="${past ? 'muted' : ''}">${esc(e.title)}</span>`, impactTag(e.impact), esc(e.forecast || '—'), esc(e.previous || '—')];
      })) : `<div class="empty">${T('Календарь пока не загружен (источник ограничивает частоту запросов — повторим в течение часа).')}</div>`;
  }

  function renderEarnings() {
    const list = data.earnings_mine || [];
    const hour = h => h === 'bmo' ? T('до открытия') : h === 'amc' ? T('после закрытия') : '—';
    $('#tmEarn').innerHTML = list.length ? table(['Дата', 'Компания', 'Когда', 'Прогноз прибыли на акцию', 'Прогноз выручки'],
      list.map(e => [esc(e.date), tk(e.ticker), hour(e.hour), e.eps_estimate == null ? '—' : usd(e.eps_estimate),
        e.revenue_estimate == null ? '—' : '$' + (e.revenue_estimate / 1e9).toFixed(2) + T(' млрд')]), [3, 4])
      : `<div class="empty">${T('На этой неделе у ваших компаний отчётов нет.')}</div>`;
  }

  // ------------------------------------------------------------ own alerts
  async function loadAlerts() {
    const list = await api('/api/alerts');
    $('#tmAlerts').innerHTML = list.length ? table(['Условие', 'Заметка', 'Статус', ''], list.map(a => [
      a.type === 'price' ? `${tk(a.ticker)} ${a.op === 'above' ? T('выше') : T('ниже')} ${usd(a.value)}` : `🔎 «${esc(a.words)}»`,
      esc(a.note || ''),
      a.active ? `<span class="tag ok">${T('ждёт')}</span>` : `<span class="tag">${T('сработало {t}', { t: time(a.fired_at) })}</span>`,
      `<button class="btn small-btn" data-del="${esc(a.id)}">${T('Удалить')}</button>`]))
      : `<div class="empty">${T('Оповещений нет. Например: «AAPL выше 250 $» или слово «ФРС» в важных новостях.')}</div>`;
  }

  $('#tmAlertType').addEventListener('change', e => {
    const price = e.target.value === 'price';
    document.querySelectorAll('.al-price').forEach(x => { x.hidden = !price; });
    document.querySelectorAll('.al-word').forEach(x => { x.hidden = price; });
  });
  $('#tmAlertForm').addEventListener('submit', async e => {
    e.preventDefault();
    const f = new FormData(e.target);
    try {
      await api('/api/alerts', { method: 'POST', body: JSON.stringify(Object.fromEntries(f)) });
      e.target.reset();
      $('#tmAlertType').dispatchEvent(new Event('change'));
      $('#tmAlertMsg').textContent = T('Сохранено — придёт в ваши каналы уведомлений.');
      loadAlerts();
    } catch (err) { $('#tmAlertMsg').textContent = err.message; }
  });
  $('#tmAlerts').addEventListener('click', async e => {
    const id = e.target.dataset.del;
    if (!id) return;
    await api('/api/alerts/delete', { method: 'POST', body: JSON.stringify({ id }) });
    loadAlerts();
  });

  // ------------------------------------------------------------ position-size calculator (fixed-fraction risk)
  function calc() {
    const v = n => parseFloat(($('#pc_' + n).value || '').replace(',', '.'));
    const cap = v('cap'), risk = v('risk'), entry = v('entry'), stop = v('stop'), target = v('target');
    const out = $('#pcOut');
    if (!(cap > 0 && risk > 0 && entry > 0 && stop > 0) || entry === stop) { out.innerHTML = `<div class="muted small">${T('Заполните капитал, риск, вход и стоп.')}</div>`; return; }
    const perShare = Math.abs(entry - stop);
    const riskEur = cap * risk / 100;
    let shares = Math.floor(riskEur / perShare);
    const maxShares = Math.floor(cap / entry);
    const capped = shares > maxShares;
    if (capped) shares = maxShares;
    const rr = target > 0 ? Math.abs(target - entry) / perShare : null;
    const winNeeded = rr ? 100 / (1 + rr) : null;
    out.innerHTML = `<div class="kpis small-kpis">${[
      kpi('Количество', String(shares), capped ? T('ограничено капиталом') : ''),
      kpi('Размер позиции', eur(shares * entry), T('{p}% капитала', { p: (shares * entry / cap * 100).toFixed(1) })),
      kpi('Риск при стопе', `<span class="neg">${eur(shares ? -shares * perShare : 0)}</span>`, T('стоп на {p}% от входа', { p: (perShare / entry * 100).toFixed(2) })),
      kpi('Прибыль / риск', rr ? rr.toFixed(2) + ' : 1' : '—', rr ? T('нужно угадывать больше {w}% сделок', { w: winNeeded.toFixed(0) }) : T('укажите цель'))
    ].join('')}</div>`;
  }
  document.querySelectorAll('#pcForm input').forEach(i => i.addEventListener('input', calc));
  $('#tmEconSeg').addEventListener('click', e => {
    if (!e.target.dataset.f) return;
    econFilter = e.target.dataset.f;
    try { localStorage.setItem('newslab-econ', econFilter); } catch {}
    renderEconomic();
  });
  $('#tab-terminal').addEventListener('click', e => {
    const el = e.target.closest('.tile');
    if (el && window.openTicker) window.openTicker(el.dataset.ticker);
  });

  // ------------------------------------------------------------ risk panel (Overview) and professional statistics
  let analytics = null;
  async function loadAnalytics() { analytics = await api('/api/analytics'); return analytics; }

  async function renderRisk() {
    const a = await loadAnalytics();
    const r = a.risk;
    const reg = REGIME[r.regime] || REGIME.unknown;
    const lossUsed = r.day_pnl_eur < 0 ? Math.min(-r.day_pnl_eur / r.daily_loss_limit_eur * 100, 100) : 0;
    const bar = (p, bad) => `<div class="bar"><div style="width:${p}%;background:var(${bad ? '--neg' : '--accent'})"></div></div>`;
    $('#riskPanel').innerHTML = `<div class="kpis small-kpis">${[
      kpi('В позициях', eur(r.exposure_eur), T('{p}% капитала', { p: (r.exposure_eur / r.capital_eur * 100).toFixed(1) })),
      kpi('Под риском (до стопов)', `<span class="neg">${eur(r.open_risk_eur ? -r.open_risk_eur : 0)}</span>`, T('стоп-лосс {s}% · тейк-профит {t}%', { s: r.stop_loss_pct, t: r.take_profit_pct })),
      kpi('Сегодня', `<span class="${cls(r.day_pnl_eur)}">${eur(r.day_pnl_eur, true)}</span>`,
        T('лимит убытка {l}', { l: eur(r.daily_loss_limit_eur) }) + bar(lossUsed, lossUsed >= 70)),
      kpi('Сделок сегодня', `${r.trades_today} / ${r.max_trades_per_day}`, bar(r.trades_today / r.max_trades_per_day * 100, r.trades_today >= r.max_trades_per_day)),
      kpi('Настроение рынка', `<span class="tag ${reg[1]}">${T(reg[0])}</span>`, r.regime === 'stress' ? T('размер сделок уменьшен вдвое') : ''),
      kpi('Пауза перед публикацией', r.next_big_event ? esc(r.next_big_event.title) : '—', r.next_big_event ? `${esc(r.next_big_event.country)} · ${until(r.next_big_event.time)}` : T('нет важных публикаций'))
    ].join('')}</div>`;
  }

  async function renderPro() {
    const a = await loadAnalytics();
    const num = (v, d = 2) => v == null ? '—' : v.toFixed(d);
    $('#proKpis').innerHTML = [
      kpi('Коэффициент Шарпа', num(a.sharpe), T('доходность к колебаниям, годовой · >1 хорошо')),
      kpi('Коэффициент Сортино', num(a.sortino), T('учитывает только падения · >1 хорошо')),
      kpi('Ожидание на сделку', a.expectancy_eur == null ? '—' : `<span class="${cls(a.expectancy_eur)}">${eur(a.expectancy_eur, true)}</span>`, T('средний результат одной сделки')),
      kpi('Макс. просадка', a.max_drawdown_pct ? `<span class="neg">−${a.max_drawdown_pct.toFixed(2)}%</span>` : '0%', T('худшее падение от пика счёта')),
      kpi('Среднее время в сделке', a.avg_hold_min == null ? '—' : T('{m} мин', { m: Math.round(a.avg_hold_min) }), T('{n} сделок за {d} дн', { n: a.trades, d: a.days })),
      kpi('Лучшая / худшая', a.best_trade ? `<span class="pos">${eur(a.best_trade.pnl_eur, true)}</span> / <span class="neg">${eur(a.worst_trade.pnl_eur, true)}</span>` : '—',
        a.best_trade ? `${esc(a.best_trade.ticker)} / ${esc(a.worst_trade.ticker)}` : '')
    ].join('');
    const rows = (list, name) => list.length ? table([name, 'Сделок', 'Прибыльных', 'Итог'],
      list.map(x => [x.label || esc(x.name), x.trades, x.win_rate + '%', `<span class="${cls(x.pnl_eur)}">${eur(x.pnl_eur, true)}</span>`]), [1, 2, 3])
      : `<div class="empty">${T('Пока нет сделок.')}</div>`;
    $('#proHour').innerHTML = rows(a.by_hour.map(x => ({ ...x, label: String(x.name).padStart(2, '0') + ':00' })), 'Час');
    $('#proDay').innerHTML = rows(a.by_weekday.map(x => ({ ...x, label: T(WEEKDAYS[+x.name]) })), 'День');
    $('#proTicker').innerHTML = rows(a.by_ticker.map(x => ({ ...x, label: tk(x.name) })), 'Инструмент');
    $('#proSource').innerHTML = rows(a.by_source, 'Источник');
  }

  window.TerminalTab = { load };
  window.ProStats = { renderRisk, renderPro };
  // This script loads after app.js has already drawn the first tab - fill in our parts of it now.
  if (tab === 'terminal') load().catch(() => {});
  if (tab === 'overview') renderRisk().catch(() => {});
  if (tab === 'stats') renderPro().catch(() => {});
})();
