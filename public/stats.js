'use strict';
// Statistics tab: profit by day / week / month / year, like a step-counter app.
// Uses helpers from app.js: $, esc, eur, cls, kpi, table.
(function () {
  let range = 'W', offset = 0, data = null, selectedBar = null;
  try { range = localStorage.getItem('newslab-st-range') || 'W'; } catch {}

  const DAY = 86400000;
  const startOfDay = d => new Date(d.getFullYear(), d.getMonth(), d.getDate());
  const startOfWeek = d => { const s = startOfDay(d); const wd = (s.getDay() + 6) % 7; return new Date(s - wd * DAY); };
  const addDays = (d, n) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
  const isWeekday = d => d.getDay() !== 0 && d.getDay() !== 6;
  const fmtD = (d, o) => d.toLocaleDateString(LOCALE, o);
  const dayKey = d => `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
  const signed = v => eur(v, true);

  function trades() { return data.trades.map(([at, pnl, ticker, ret]) => ({ at: new Date(at), pnl, ticker, ret })); }

  // Period [start, end) for the current range and offset
  function period() {
    const now = new Date();
    if (range === 'D') { const s = addDays(startOfDay(now), -offset); return { start: s, end: addDays(s, 1) }; }
    if (range === 'W') { const s = addDays(startOfWeek(now), -7 * offset); return { start: s, end: addDays(s, 7) }; }
    if (range === 'M') { const s = new Date(now.getFullYear(), now.getMonth() - offset, 1); return { start: s, end: new Date(s.getFullYear(), s.getMonth() + 1, 1) }; }
    const s = new Date(now.getFullYear() - offset, 0, 1); return { start: s, end: new Date(s.getFullYear() + 1, 0, 1) };
  }
  function previousPeriod(p) {
    if (range === 'D') return { start: addDays(p.start, -1), end: p.start };
    if (range === 'W') return { start: addDays(p.start, -7), end: p.start };
    if (range === 'M') return { start: new Date(p.start.getFullYear(), p.start.getMonth() - 1, 1), end: p.start };
    return { start: new Date(p.start.getFullYear() - 1, 0, 1), end: p.start };
  }

  // Buckets (bars) inside a period
  function buckets(p) {
    const out = [];
    if (range === 'D') for (let h = 0; h < 24; h++) out.push({ start: new Date(+p.start + h * 3600000), end: new Date(+p.start + (h + 1) * 3600000), label: h % 3 ? '' : String(h).padStart(2, '0'), name: `${String(h).padStart(2, '0')}:00–${String(h + 1).padStart(2, '0')}:00` });
    else if (range === 'Y') for (let m = 0; m < 12; m++) { const s = new Date(p.start.getFullYear(), m, 1); out.push({ start: s, end: new Date(s.getFullYear(), m + 1, 1), label: fmtD(s, { month: 'narrow' }), name: fmtD(s, { month: 'long', year: 'numeric' }) }); }
    else for (let d = new Date(p.start); d < p.end; d = addDays(d, 1)) out.push({ start: d, end: addDays(d, 1), label: range === 'W' ? fmtD(d, { weekday: 'short' }) : (d.getDate() % 5 === 1 ? String(d.getDate()) : ''), name: fmtD(d, { weekday: 'long', day: 'numeric', month: 'long' }), weekend: !isWeekday(d) });
    return out;
  }

  const sumIn = (ts, s, e) => ts.filter(t => t.at >= s && t.at < e);

  // How many "units" the average is over: trading days (D/W/M ranges) or months (Y range), only elapsed ones
  function averageBase(p) {
    const now = new Date(), started = startOfDay(new Date(data.account_started));
    if (range === 'Y') {
      let n = 0;
      for (let m = 0; m < 12; m++) { const s = new Date(p.start.getFullYear(), m, 1), e = new Date(s.getFullYear(), m + 1, 1); if (s <= now && e > started) n++; }
      return { n, unit: 'В среднем за месяц' };
    }
    let n = 0;
    for (let d = new Date(p.start); d < p.end; d = addDays(d, 1)) if (d <= now && d >= started && isWeekday(d)) n++;
    return { n, unit: 'В среднем за торговый день' };
  }

  async function load() {
    data = await api('/api/stats');
    render();
  }

  function render() {
    document.querySelectorAll('#stRange button').forEach(b => b.classList.toggle('active', b.dataset.r === range));
    const all = trades(), p = period(), inP = sumIn(all, p.start, p.end);
    const total = inP.reduce((a, t) => a + t.pnl, 0);
    const prevP = previousPeriod(p), prevTotal = sumIn(all, prevP.start, prevP.end).reduce((a, t) => a + t.pnl, 0);
    const base = averageBase(p);
    const avg = base.n ? total / base.n : null;
    const wins = inP.filter(t => t.pnl > 0).length;
    const names = { D: 'Прибыль за день', W: 'Прибыль за неделю', M: 'Прибыль за месяц', Y: 'Прибыль за год' };
    const prevNames = { D: 'Чем вчера', W: 'К прошлой неделе', M: 'К прошлому месяцу', Y: 'К прошлому году' };

    $('#stLabel').textContent = T(names[range]);
    $('#stTotal').innerHTML = `<span class="${cls(total)}">${signed(total)}</span>`;
    $('#stPeriod').textContent = range === 'D' ? fmtD(p.start, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' })
      : range === 'Y' ? String(p.start.getFullYear())
      : range === 'M' ? fmtD(p.start, { month: 'long', year: 'numeric' })
      : `${fmtD(p.start, { day: 'numeric', month: 'short' })} – ${fmtD(addDays(p.end, -1), { day: 'numeric', month: 'short', year: 'numeric' })}`;
    $('#stNext').disabled = offset === 0;
    const diff = total - prevTotal;
    $('#stMini').innerHTML = [
      range !== 'D' ? `<div><span class="muted">${T(base.unit)}</span><b class="${cls(avg)}">${avg == null ? '—' : signed(avg)}</b></div>` : '',
      `<div><span class="muted">Сделок</span><b>${inP.length}</b></div>`,
      `<div><span class="muted">Прибыльных</span><b>${inP.length ? Math.round(wins / inP.length * 100) + '%' : '—'}</b></div>`,
      `<div><span class="muted">${T(prevNames[range])}</span><b class="${cls(diff)}">${signed(diff)}</b></div>`,
      range === 'M' ? `<div><span class="muted">Цель месяца</span><b>${T('{p}% от {t}', { p: Math.round(total / data.target * 100), t: eur(data.target) })}</b></div>` : ''
    ].join('');

    const bs = buckets(p).map(b => { const ts = sumIn(inP, b.start, b.end); return { ...b, trades: ts, pnl: ts.reduce((a, t) => a + t.pnl, 0) }; });
    drawChart(bs, range === 'D' ? null : avg);
    if (selectedBar != null && bs[selectedBar]) showBar(bs[selectedBar]); else $('#stSel').textContent = inP.length ? 'Нажмите на столбик, чтобы увидеть подробности.' : 'За этот период виртуальных сделок не было.';
    renderCards(all);
    renderRecords(all);
    renderMonths(all);
  }

  function drawChart(bs, avg) {
    const W = Math.max(300, $('#stChart').clientWidth || 800), H = 260, P = { l: 52, r: 8, t: 14, b: 26 };
    const vals = bs.map(b => b.pnl).concat(avg != null ? [avg] : []);
    let max = Math.max(0, ...vals), min = Math.min(0, ...vals);
    if (max === min) { max = 10; min = -10; }
    const pad = (max - min) * 0.08; max += max > 0 ? pad : 0; min -= min < 0 ? pad : 0;
    const y = v => P.t + (max - v) / (max - min) * (H - P.t - P.b);
    const bw = (W - P.l - P.r) / bs.length, gap = Math.min(6, bw * 0.25);
    const ticks = [max, (max + min) / 2, min].filter((v, i, a) => a.indexOf(v) === i);
    $('#stChart').innerHTML = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="${T('Прибыль по периодам')}">
      ${ticks.map(v => `<line x1="${P.l}" x2="${W - P.r}" y1="${y(v)}" y2="${y(v)}" stroke="var(--line)"/><text x="${P.l - 6}" y="${y(v) + 4}" font-size="11" text-anchor="end" fill="var(--muted)">${Math.round(v)} €</text>`).join('')}
      ${bs.map((b, i) => b.weekend ? `<rect x="${P.l + i * bw}" y="${P.t}" width="${bw}" height="${H - P.t - P.b}" fill="var(--soft)" opacity=".6"/>` : '').join('')}
      <line x1="${P.l}" x2="${W - P.r}" y1="${y(0)}" y2="${y(0)}" stroke="var(--muted)" opacity=".7"/>
      ${bs.map((b, i) => {
        const x = P.l + i * bw + gap / 2, h = Math.abs(y(b.pnl) - y(0));
        const top = b.pnl >= 0 ? y(b.pnl) : y(0);
        const color = b.pnl > 0 ? 'var(--pos)' : b.pnl < 0 ? 'var(--neg)' : 'var(--line)';
        return `<rect class="bar-r" data-i="${i}" x="${x}" y="${b.trades.length ? top : y(0) - 1}" width="${bw - gap}" height="${b.trades.length ? Math.max(h, 2) : 2}" rx="3" fill="${color}" opacity="${selectedBar === i || selectedBar == null ? 1 : .45}"><title>${esc(b.name)}: ${signed(b.pnl)}</title></rect>
          <rect class="bar-r" data-i="${i}" x="${P.l + i * bw}" y="${P.t}" width="${bw}" height="${H - P.t - P.b}" fill="transparent"/>
          ${b.label ? `<text x="${P.l + i * bw + bw / 2}" y="${H - 8}" font-size="11" text-anchor="middle" fill="var(--muted)">${esc(b.label)}</text>` : ''}`;
      }).join('')}
      ${avg != null ? `<line x1="${P.l}" x2="${W - P.r}" y1="${y(avg)}" y2="${y(avg)}" stroke="var(--accent)" stroke-dasharray="6 4" stroke-width="1.5"/>
        <text x="${W - P.r - 4}" y="${y(avg) - 5}" font-size="11" text-anchor="end" fill="var(--accent)">${T('в среднем {v}', { v: signed(avg) })}</text>` : ''}
    </svg>`;
    $('#stChart svg').onclick = e => {
      const i = e.target.dataset && e.target.dataset.i;
      if (i == null) return;
      selectedBar = selectedBar === +i ? null : +i;
      render();
    };
  }

  function showBar(b) {
    if (!b.trades.length) { $('#stSel').innerHTML = T('{name} — сделок не было.', { name: `<b>${esc(b.name)}</b>` }); return; }
    const best = b.trades.reduce((a, t) => t.pnl > a.pnl ? t : a), worst = b.trades.reduce((a, t) => t.pnl < a.pnl ? t : a);
    const w = b.trades.filter(t => t.pnl > 0).length;
    $('#stSel').innerHTML = `<b>${esc(b.name)}</b>: <b class="${cls(b.pnl)}">${signed(b.pnl)}</b> · ${T('{n} сделок, прибыльных {w}% · лучшая {b} · худшая {x}', { n: b.trades.length, w: Math.round(w / b.trades.length * 100),
      b: `${tk(best.ticker)} <span class="pos">${signed(best.pnl)}</span>`, x: `${tk(worst.ticker)} <span class="neg">${signed(worst.pnl)}</span>` })}`;
  }

  function renderCards(all) {
    const now = new Date();
    const total = (s, e) => sumIn(all, s, e).reduce((a, t) => a + t.pnl, 0);
    const today = total(startOfDay(now), addDays(startOfDay(now), 1));
    const week = total(startOfWeek(now), addDays(startOfWeek(now), 7));
    const ms = new Date(now.getFullYear(), now.getMonth(), 1), month = total(ms, new Date(now.getFullYear(), now.getMonth() + 1, 1));
    const year = total(new Date(now.getFullYear(), 0, 1), new Date(now.getFullYear() + 1, 0, 1));
    const ever = all.reduce((a, t) => a + t.pnl, 0);
    let tradingDays = 0;
    for (let d = startOfDay(new Date(data.account_started)); d <= now; d = addDays(d, 1)) if (isWeekday(d)) tradingDays++;
    $('#stCards').innerHTML = [
      kpi('Сегодня', `<span class="${cls(today)}">${signed(today)}</span>`, ''),
      kpi('Эта неделя', `<span class="${cls(week)}">${signed(week)}</span>`, ''),
      kpi('Этот месяц', `<span class="${cls(month)}">${signed(month)}</span>`, T('цель {a}–{b}', { a: eur(data.target), b: eur(data.stretch) })),
      kpi('Этот год', `<span class="${cls(year)}">${signed(year)}</span>`, ''),
      kpi('За всё время', `<span class="${cls(ever)}">${signed(ever)}</span>`, T('{n} сделок · {p}% от капитала', { n: all.length, p: (ever / data.start_capital * 100).toFixed(2) })),
      kpi('В среднем за торговый день', tradingDays ? `<span class="${cls(ever)}">${signed(ever / tradingDays)}</span>` : '—', T('{n} торговых дней с начала', { n: tradingDays }))
    ].join('');
  }

  function renderRecords(all) {
    if (!all.length) { $('#stRecords').innerHTML = '<div class="empty">Рекорды появятся после первых сделок.</div>'; return; }
    const byDay = {}, byWeek = {}, byMonth = {};
    all.forEach(t => {
      const d = startOfDay(t.at), w = startOfWeek(t.at), m = new Date(t.at.getFullYear(), t.at.getMonth(), 1);
      (byDay[+d] ||= { d, pnl: 0 }).pnl += t.pnl;
      (byWeek[+w] ||= { d: w, pnl: 0 }).pnl += t.pnl;
      (byMonth[+m] ||= { d: m, pnl: 0 }).pnl += t.pnl;
    });
    const days = Object.values(byDay).sort((a, b) => a.d - b.d);
    const best = (o) => Object.values(o).reduce((a, x) => x.pnl > a.pnl ? x : a);
    const worstDay = days.reduce((a, x) => x.pnl < a.pnl ? x : a);
    // streaks over days that had trades
    let cur = 0, longest = 0, run = 0;
    days.forEach(x => { run = x.pnl > 0 ? run + 1 : 0; longest = Math.max(longest, run); });
    for (let i = days.length - 1; i >= 0 && days[i].pnl > 0; i--) cur++;
    const winDays = days.filter(x => x.pnl > 0).length;
    const bd = best(byDay), bw = best(byWeek), bm = best(byMonth);
    $('#stRecords').innerHTML = table(['', ''], [
      ['🏆 Лучший день', `<b class="${cls(bd.pnl)}">${signed(bd.pnl)}</b> <span class="muted small">${fmtD(bd.d, { day: 'numeric', month: 'long', year: 'numeric' })}</span>`],
      ['Худший день', `<b class="${cls(worstDay.pnl)}">${signed(worstDay.pnl)}</b> <span class="muted small">${fmtD(worstDay.d, { day: 'numeric', month: 'long', year: 'numeric' })}</span>`],
      ['🏆 Лучшая неделя', `<b class="${cls(bw.pnl)}">${signed(bw.pnl)}</b> <span class="muted small">${T('с {d}', { d: fmtD(bw.d, { day: 'numeric', month: 'long' }) })}</span>`],
      ['🏆 Лучший месяц', `<b class="${cls(bm.pnl)}">${signed(bm.pnl)}</b> <span class="muted small">${fmtD(bm.d, { month: 'long', year: 'numeric' })}</span>`],
      ['🔥 Текущая серия прибыльных дней', `<b>${T('{n} дн.', { n: cur })}</b>`],
      ['Самая длинная серия', `<b>${T('{n} дн.', { n: longest })}</b>`],
      ['Прибыльных дней', `<b>${Math.round(winDays / days.length * 100)}%</b> <span class="muted small">${T('{w} из {d} дней с торговлей', { w: winDays, d: days.length })}</span>`]
    ], [1]);
  }

  function renderMonths(all) {
    const by = {};
    all.forEach(t => { const k = `${t.at.getFullYear()}-${String(t.at.getMonth() + 1).padStart(2, '0')}`; (by[k] ||= []).push(t); });
    const rows = Object.keys(by).sort().reverse().slice(0, 12).map(k => {
      const ts = by[k], s = ts.reduce((a, t) => a + t.pnl, 0), w = ts.filter(t => t.pnl > 0).length;
      const [y, m] = k.split('-');
      return [fmtD(new Date(+y, +m - 1, 1), { month: 'long', year: 'numeric' }), `<b class="${cls(s)}">${signed(s)}</b>`, ts.length, Math.round(w / ts.length * 100) + '%',
        s >= data.stretch ? '<span class="tag ok">желаемая цель ✓</span>' : s >= data.target ? '<span class="tag ok">цель ✓</span>' : `<span class="muted small">${T('{p}% цели', { p: Math.round(s / data.target * 100) })}</span>`];
    });
    $('#stMonths').innerHTML = rows.length ? table(['Месяц', 'Прибыль', 'Сделок', 'Прибыльных', 'Цель'], rows, [1, 2, 3]) : '<div class="empty">Нет данных.</div>';
  }

  $('#stRange').addEventListener('click', e => {
    if (!e.target.dataset.r) return;
    range = e.target.dataset.r; offset = 0; selectedBar = null;
    try { localStorage.setItem('newslab-st-range', range); } catch {}
    render();
  });
  $('#stPrev').addEventListener('click', () => { offset++; selectedBar = null; render(); });
  $('#stNext').addEventListener('click', () => { if (offset > 0) { offset--; selectedBar = null; render(); } });

  let resizeTimer;
  window.addEventListener('resize', () => { clearTimeout(resizeTimer); resizeTimer = setTimeout(() => { if (data && $('#tab-stats').classList.contains('active')) render(); }, 150); });

  window.StatsTab = { load };
})();
