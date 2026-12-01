'use strict';
// Strategies tab (virtual portfolios on real prices and rates) + "Other investments" card in My portfolio.
// Uses helpers from app.js: $, esc, kpi, table, cls, pct, time, api, T, LOCALE.
(function () {
  const COLORS = ['#2563eb', '#16a34a', '#dc2626', '#d97706', '#7c3aed', '#0891b2', '#db2777', '#65a30d', '#ea580c', '#475569'];
  const eurf = (v, sign) => v == null ? '—' : (sign && v > 0 ? '+' : '') + new Intl.NumberFormat(LOCALE, { style: 'currency', currency: 'EUR', maximumFractionDigits: 2 }).format(v);
  const money = (v, cur) => v == null ? '—' : new Intl.NumberFormat(LOCALE, { style: 'currency', currency: cur, maximumFractionDigits: 2 }).format(v);

  async function load() {
    const d = await api('/api/strategies');
    $('#stgStart').textContent = d.started_at ? T('сравнение идёт с {t}', { t: time(d.started_at) }) : '';
    const list = d.strategies;
    drawChart(list);
    const ranked = list.slice().sort((a, b) => (b.return_pct ?? -1e9) - (a.return_pct ?? -1e9));
    $('#stgTable').innerHTML = table(['Стратегия', 'Риск', 'Стоимость', 'Результат', 'Макс. просадка', 'Колебания (годовые)', 'Процентный доход', 'Расходы'],
      ranked.map(s => [`<span class="dot" style="background:${COLORS[list.indexOf(s) % COLORS.length]}"></span> ${esc(T(s.name))}`,
        `<span class="small">${esc(T(s.risk))}</span>`,
        s.value == null ? `<span class="muted small">${esc(s.waiting || T('ждём первые данные'))}</span>` : eurf(s.value),
        s.return_pct == null ? '—' : `<b class="${cls(s.return_pct)}">${pct(s.return_pct, 2)}</b>`,
        s.max_drawdown_pct == null ? '—' : s.max_drawdown_pct > 0 ? `<span class="neg">−${s.max_drawdown_pct.toFixed(2)}%</span>` : '0%',
        s.volatility_pct == null ? `<span class="muted small">${T('через 5 дней')}</span>` : s.volatility_pct.toFixed(1) + '%',
        s.income_eur ? `<span class="pos">${eurf(s.income_eur, true)}</span>` : '—', s.fees_eur ? eurf(-s.fees_eur) : '—']), [2, 3, 4, 5, 6, 7]);
    const RATE_NAME = { cash_eur: 'Евро-кэш (€STR)', tbill_usd: 'Казначейские векселя США', ovdp_uah: 'ОВДП в гривне', ovdp_usd: 'Валютные ОВДП (доллар)' };
    const rates = Object.entries(d.rates);
    $('#stgRates').innerHTML = (rates.length ? table(['Инструмент', 'Ставка', 'На дату', 'Источник'],
      rates.map(([k, r]) => [esc(T(RATE_NAME[k] || k)), `<b>${r.value.toFixed(2)}%</b>`, esc(r.date), `<span class="small">${esc(r.source)}</span>`]), [1])
      : `<div class="empty">${T('Ставки загружаются…')}</div>`) +
      `<div class="muted small" style="margin-top:8px">${T('Курс НБУ: 1 USD = {u} грн, 1 EUR = {e} грн ({d})', { u: (d.fx.USD || 0).toFixed(2), e: (d.fx.EUR || 0).toFixed(2), d: esc(d.fx_date || '—') })}</div>`;
    $('#stgP2p').innerHTML = [
      'P2P-платформы обещают 8–12% годовых, но это не вклад: гарантии нет, заёмщики не платят, а платформы и выдающие займы компании закрываются (Envestio, Kuetzal, Grupeer; в 2022 году на Mintos заморозили выплаты российских кредиторов).',
      'В ЕС краудфандинговые и P2P-платформы с ноября 2023 года должны иметь лицензию по регламенту ECSPR — проверяйте её перед вложением.',
      'Бесплатных данных о доходности P2P нет, поэтому приложение не выдумывает её, а ведёт учёт ваших реальных вложений: «Мой портфель» → «Другие вложения».',
      'Депозиты и ОВДП в Украине: ставки высокие, но в евро их частично съедает падение гривны — это видно на стратегии «ОВДП в гривне». Условия гарантии вкладов проверяйте на сайте Фонда гарантирования вкладов.'
    ].map(t => `<p class="small" style="margin:0 0 8px">${T(t)}</p>`).join('') +
      `<button class="btn" type="button" id="stgGoPf">${T('Добавить свои вложения')}</button>`;
    $('#stgGoPf').onclick = () => showTab('portfolio');
    $('#stgCards').innerHTML = list.map((s, i) => `<div class="card"><div class="card-h"><h2><span class="dot" style="background:${COLORS[i % COLORS.length]}"></span> ${esc(T(s.name))}</h2>
      <span class="tag">${esc(T(s.risk))}</span></div><p class="small" style="margin:0 0 8px">${esc(T(s.about))}</p>
      ${s.weights ? `<div class="small muted">${Object.entries(s.weights).map(([a, w]) => `${esc(a.replace('BINANCE:', '').replace('USDT', ''))} ${Math.round(w * 100)}%`).join(' · ')}</div>` : ''}</div>`).join('');
  }

  // simple multi-line chart of % change from 10 000
  function drawChart(list) {
    const el = $('#stgChart');
    const W = el.clientWidth || 800, H = 280, L = 48, R = 10, Tp = 10, B = 24;
    const series = list.map((s, i) => ({ s, c: COLORS[i % COLORS.length], pts: (s.history || []).map(([t, v]) => [new Date(t).getTime(), (v / 10000 - 1) * 100]) })).filter(x => x.pts.length);
    if (!series.length) { el.innerHTML = `<div class="empty">${T('Первые точки появятся в ближайшие полчаса.')}</div>`; $('#stgLegend').innerHTML = ''; return; }
    const xs = series.flatMap(x => x.pts.map(p => p[0])), ys = series.flatMap(x => x.pts.map(p => p[1]));
    let x0 = Math.min(...xs), x1 = Math.max(...xs); if (x1 === x0) x1 = x0 + 3600000;
    let y0 = Math.min(0, ...ys), y1 = Math.max(0, ...ys); const pad = (y1 - y0 || 1) * 0.1; y0 -= pad; y1 += pad;
    const X = t => L + (t - x0) / (x1 - x0) * (W - L - R), Y = v => Tp + (y1 - v) / (y1 - y0) * (H - Tp - B);
    const ticks = [y0, (y0 + y1) / 2, y1, 0];
    let svg = `<svg width="${W}" height="${H}" viewBox="0 0 ${W} ${H}" style="display:block">`;
    ticks.forEach(v => { svg += `<line x1="${L}" x2="${W - R}" y1="${Y(v)}" y2="${Y(v)}" stroke="var(--line)" ${v === 0 ? '' : 'stroke-dasharray="3 3"'}/><text x="${L - 6}" y="${Y(v) + 4}" text-anchor="end" font-size="11" fill="var(--muted)">${v.toFixed(2)}%</text>`; });
    svg += `<text x="${L}" y="${H - 6}" font-size="11" fill="var(--muted)">${new Date(x0).toLocaleString(LOCALE, { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' })}</text>`;
    svg += `<text x="${W - R}" y="${H - 6}" font-size="11" text-anchor="end" fill="var(--muted)">${new Date(x1).toLocaleString(LOCALE, { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' })}</text>`;
    series.forEach(x => {
      svg += `<polyline fill="none" stroke="${x.c}" stroke-width="2" points="${x.pts.map(p => `${X(p[0]).toFixed(1)},${Y(p[1]).toFixed(1)}`).join(' ')}"/>`;
      const p = x.pts[x.pts.length - 1]; // latest value as a dot (also visible when there is only one point yet)
      svg += `<circle cx="${X(p[0]).toFixed(1)}" cy="${Y(p[1]).toFixed(1)}" r="3.5" fill="${x.c}"/>`;
    });
    el.innerHTML = svg + '</svg>';
    $('#stgLegend').innerHTML = series.map(x => `<span><span class="dot" style="background:${x.c}"></span>${esc(T(x.s.name))}</span>`).join('');
  }

  // ------------------------------------------------------------ My portfolio: P2P, deposits, bonds
  async function loadManual() {
    const d = await api('/api/manual-assets');
    $('#maTotals').innerHTML = [
      kpi('Всего в других вложениях', eurf(d.total_eur), T('оценка по вашим ставкам, в евро по курсу НБУ')),
      kpi('Ожидаемый доход в месяц', eurf(d.monthly_income_eur), T('если заёмщики и банки платят'))
    ].join('');
    $('#maTable').innerHTML = d.items.length ? table(['Тип', 'Где', 'Вложено', 'Ставка', 'С', 'По', 'Сейчас (оценка)', 'Заработано', 'В месяц', ''],
      d.items.map(a => [esc(T(a.type_name)), `${esc(a.name)}${a.note ? `<div class="muted small">${esc(a.note)}</div>` : ''}`, money(a.amount, a.currency), a.rate_pct + '%',
        esc(a.start_date), a.end_date ? esc(a.end_date) + (a.matured ? ` <span class="tag">${T('срок вышел')}</span>` : '') : '—',
        `${money(a.value, a.currency)}${a.currency !== 'EUR' && a.value_eur != null ? `<div class="muted small">${eurf(a.value_eur)}</div>` : ''}`,
        `<span class="pos">${money(a.earned, a.currency)}</span>`, money(a.monthly_income, a.currency),
        `<button class="btn" data-ma-del="${esc(a.id)}">${T('Удалить')}</button>`]), [2, 3, 6, 7, 8])
      : `<div class="empty">${T('Добавьте свои P2P-займы, депозиты или облигации — приложение покажет их стоимость и доход вместе с остальным.')}</div>`;
  }
  $('#maForm').addEventListener('submit', async e => {
    e.preventDefault();
    try {
      await api('/api/manual-assets', { method: 'POST', body: JSON.stringify(Object.fromEntries(new FormData(e.target))) });
      e.target.reset(); $('#maErr').textContent = ''; loadManual();
    } catch (err) { $('#maErr').textContent = err.message; }
  });
  $('#maTable').addEventListener('click', async e => {
    const id = e.target.dataset.maDel;
    if (!id || !confirm(T('Удалить это вложение из учёта?'))) return;
    await api('/api/manual-assets/delete', { method: 'POST', body: JSON.stringify({ id }) });
    loadManual();
  });

  window.StrategiesTab = { load, loadManual };
  if (typeof tab !== 'undefined' && tab === 'strategies') load().catch(() => {});
  if (typeof tab !== 'undefined' && tab === 'portfolio') loadManual().catch(() => {});
})();
