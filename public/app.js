'use strict';
const $ = s => document.querySelector(s);
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
// a link from outside (feeds, brokers, settings): only http(s), so a javascript: link can never run in the app
const safeUrl = u => (/^https?:\/\//i.test(String(u ?? '').trim()) ? esc(u) : '#');
const eur = (v, sign) => v == null ? '—' : (sign && v > 0 ? '+' : '') + new Intl.NumberFormat(LOCALE, { style: 'currency', currency: 'EUR', maximumFractionDigits: 2 }).format(v);
const usd = v => v == null ? '—' : new Intl.NumberFormat(LOCALE, { style: 'currency', currency: 'USD', maximumFractionDigits: 2 }).format(v);
const pct = (v, d = 2) => v == null ? '—' : (v > 0 ? '+' : '') + v.toFixed(d) + '%';
const cls = v => v == null ? '' : v > 0 ? 'pos' : v < 0 ? 'neg' : '';
const time = iso => iso ? new Date(iso).toLocaleString(LOCALE, { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' }) : '—';
const ago = iso => { const m = Math.round((Date.now() - new Date(iso)) / 60000); return m < 1 ? T('только что') : m < 60 ? T('{m} мин назад', { m }) : m < 1440 ? T('{h} ч назад', { h: Math.round(m / 60) }) : T('{d} дн назад', { d: Math.round(m / 1440) }); };
const tk = t => `<a class="tk" href="#" data-ticker="${esc(t)}" title="${T('Открыть график и ссылки')}">${esc(t)}</a>`;
const dirTag = d => `<span class="tag ${d}">${d === 'long' ? T('▲ рост') : T('▼ падение')}</span>`;

const EVENT_RU = {
  armed_conflict: 'Вооружённый конфликт', peace_ceasefire: 'Перемирие / мир', natural_disaster: 'Стихийное бедствие',
  energy_supply: 'Нефть и энергия', central_bank: 'Центробанк', inflation_jobs_data: 'Инфляция / занятость',
  trade_tariffs: 'Пошлины / торговля', sanctions: 'Санкции', health_outbreak: 'Эпидемия', company_earnings: 'Отчёт компании',
  company_news: 'Новость компании', regulation_legal: 'Регулирование / суд', technology_ai: 'Технологии / ИИ',
  crypto: 'Криптовалюты', politics_elections: 'Политика / выборы', other: 'Другое'
};
const CONTENT_RU = {
  official_statement: 'официальное заявление', confirmed_fact: 'подтверждённый факт', developing_report: 'развивающееся сообщение',
  opinion: 'мнение', analysis: 'аналитика', rumor_unconfirmed: 'слух / не подтверждено', speculation: 'предположение',
  old_news: 'старая новость', not_market_related: 'не про рынок'
};
const STATUS_TAG = { verified_official: 'ok', corroborated: 'ok', single_source: 'wait', rejected: 'bad' };

async function api(path, opts = {}) {
  const r = await fetch(path, { headers: { 'Content-Type': 'application/json' }, ...opts });
  const j = await r.json().catch(() => ({}));
  if (r.status === 401 && j.login) { location.href = '/login?next=/'; throw new Error(j.error); } // phone session ended
  if (!r.ok) throw new Error(j.error || T('Ошибка запроса'));
  return j;
}

// ------------------------------------------------------------ tabs
let tab = 'overview';
try { tab = localStorage.getItem('newslab-tab') || 'overview'; } catch {}
{ // links from /trade such as /#tab=news
  const h = location.hash.match(/^#tab=(\w+)/);
  if (h && document.getElementById('tab-' + h[1])) { tab = h[1]; history.replaceState(null, '', location.pathname); }
}
function showTab(t) {
  tab = t;
  try { localStorage.setItem('newslab-tab', t); } catch {}
  document.querySelectorAll('nav button').forEach(b => b.classList.toggle('active', b.dataset.tab === t));
  document.querySelectorAll('.tab').forEach(s => s.classList.toggle('active', s.id === 'tab-' + t));
  refresh();
}
$('#tabs').addEventListener('click', e => { if (e.target.dataset.tab) showTab(e.target.dataset.tab); });

// ------------------------------------------------------------ overview
let dash = null;
async function loadDashboard() {
  dash = await api('/api/dashboard');
  const d = dash;
  const setup = [];
  if (!d.setup.finnhub && !d.setup.demo) setup.push('<b>Нет цен.</b> Добавьте бесплатный ключ Finnhub в «Настройках» — без него виртуальные сделки не открываются (или включите демо-цены для проверки).');
  if (d.setup.ai === 'rules') setup.push('<b>Анализ по простым правилам.</b> Выберите локальную модель (бесплатно) или Claude API в «Настройках» для полноценного анализа новостей и проверки достоверности.');
  else if (d.setup.ai === 'claude' && !d.setup.claude) setup.push('<b>Анализ по простым правилам.</b> Добавьте ключ Claude API в «Настройках» для полноценного анализа новостей и проверки достоверности.');
  else if (d.setup.ai === 'local' && !d.setup.ai_ok) setup.push(`<b>${T('Локальная модель недоступна.')}</b> ${esc(d.setup.ai_error || '')} ${T('Пока новости разбираются простыми правилами.')}`);
  if (d.setup.demo) setup.push('<b>Включены демо-цены.</b> Цены случайные — результаты сделок ничего не значат. Только для проверки работы.');
  $('#setup').hidden = !setup.length || tab === 'finance';
  $('#setup').innerHTML = setup.join('<br>');
  $('#liveText').textContent = T('{n} новостей · {v} подтверждено за 24 ч', { n: d.news_count, v: d.verified_today });

  const ret = (d.equity / d.start_capital - 1) * 100;
  const bench = d.benchmark != null ? (d.benchmark / d.start_capital - 1) * 100 : null;
  $('#kpis').innerHTML = [
    kpi('Виртуальный счёт', eur(d.equity), T('{ret} с начала · {d} дн', { ret: `<span class="${cls(ret)}">${pct(ret)}</span>`, d: d.days_running })),
    kpi('Прибыль за месяц', `<span class="${cls(d.month_pnl)}">${eur(d.month_pnl, true)}</span>`, T('{n} сделок · цель {target}', { n: d.month_trades, target: eur(d.target) })),
    kpi('Темп в месяц', d.per_month_pace == null ? '—' : `<span class="${cls(d.per_month_pace)}">${eur(d.per_month_pace, true)}</span>`, d.per_month_pace == null ? 'нужно минимум 3 дня данных' : 'по фактическим результатам'),
    kpi('Прибыльных сделок', d.win_rate == null ? '—' : d.win_rate + '%', T('{n} сделок всего', { n: d.trades })),
    kpi('Средняя прибыль / убыток', `<span class="pos">${eur(d.avg_win)}</span> / <span class="neg">${eur(d.avg_loss)}</span>`, T('профит-фактор {pf}', { pf: d.profit_factor ?? '—' })),
    kpi('Если бы просто купил S&P 500', bench == null ? '—' : `<span class="${cls(bench)}">${pct(bench)}</span>`, bench == null ? 'появится, когда откроется биржа' : T('с {t}', { t: time(d.benchmark_since) })),
    kpi('Комиссии и спред', eur(d.fees_paid), T('макс. просадка {dd}', { dd: eur(d.max_drawdown) })),
    kpi('Стоимость анализа Claude', '$' + (d.claude_usage.cost_usd || 0).toFixed(2), T('{n} вызовов', { n: d.claude_usage.calls }))
  ].join('');

  renderChart(d);
  renderGoal(d);
  $('#posCount').textContent = d.positions.length ? T('{n} открыто · {pnl}', { n: d.positions.length, pnl: eur(d.unrealized, true) }) : '';
  $('#positions').innerHTML = d.positions.length ? table(
    ['Инструмент', 'Направление', 'Размер', 'Вход', 'Сейчас', 'Результат', 'Закроется', 'Почему'],
    d.positions.map(p => [
      tk(p.ticker), dirTag(p.direction), eur(p.size_eur), usd(p.entry_price), usd(p.last_price),
      `<span class="${cls(p.unrealized_pct)}">${pct(p.unrealized_pct)} · ${eur(p.unrealized_eur, true)}</span>`,
      time(p.exit_due), `<div class="small">${esc(p.headline)}</div><div class="muted small">${esc(p.reason || '')}</div>`
    ]), [2, 3, 4, 5]) : '<div class="empty">Нет открытых позиций. Они появятся, когда подтверждённая новость даст сигнал во время работы биржи (15:30–22:00 по CET).</div>';
  $('#recent').innerHTML = d.recent_trades.length ? table(['', 'Результат', 'Новость'], d.recent_trades.map(t => [
    `${tk(t.ticker)} ${dirTag(t.direction)}`,
    `<span class="${cls(t.pnl_eur)}">${eur(t.pnl_eur, true)}</span><div class="muted small">${esc(t.exit_reason)}</div>`,
    `<div class="small">${esc(t.headline)}</div><div class="muted small">${time(t.closed_at)}</div>`
  ]), [1]) : '<div class="empty">Сделок пока нет.</div>';
  $('#log').textContent = d.log.slice().reverse().join('\n') || '—';
}
const kpi = (l, v, s) => `<div class="kpi"><div class="l">${l}</div><div class="v">${v}</div><div class="s">${s || ''}</div></div>`;

function renderChart(d) {
  const pts = d.equity_log;
  const el = $('#chart');
  if (pts.length < 2) { el.innerHTML = '<div class="empty">График появится после первых минут работы.</div>'; $('#chartNote').textContent = ''; return; }
  const W = 800, H = 260, P = { l: 56, r: 10, t: 10, b: 24 };
  const vals = pts.flatMap(p => [p.equity, p.benchmark].filter(v => v != null)).concat([d.start_capital]);
  let min = Math.min(...vals), max = Math.max(...vals);
  const pad = Math.max((max - min) * 0.1, 5); min -= pad; max += pad;
  const t0 = new Date(pts[0].at), t1 = new Date(pts[pts.length - 1].at);
  const x = t => P.l + (new Date(t) - t0) / Math.max(t1 - t0, 1) * (W - P.l - P.r);
  const y = v => P.t + (1 - (v - min) / (max - min)) * (H - P.t - P.b);
  const line = key => pts.filter(p => p[key] != null).map((p, i) => `${i ? 'L' : 'M'}${x(p.at).toFixed(1)},${y(p[key]).toFixed(1)}`).join('');
  const ticks = [min + (max - min) * 0.1, (min + max) / 2, max - (max - min) * 0.1];
  el.innerHTML = `<svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="none" role="img" aria-label="${T('График виртуального счёта')}">
    ${ticks.map(v => `<line x1="${P.l}" x2="${W - P.r}" y1="${y(v)}" y2="${y(v)}" stroke="var(--line)"/><text x="${P.l - 6}" y="${y(v) + 4}" text-anchor="end" font-size="11" fill="var(--muted)">${Math.round(v).toLocaleString(LOCALE)}</text>`).join('')}
    <line x1="${P.l}" x2="${W - P.r}" y1="${y(d.start_capital)}" y2="${y(d.start_capital)}" stroke="var(--muted)" stroke-dasharray="4 4" opacity=".6"/>
    <path d="${line('benchmark')}" fill="none" stroke="var(--chart-b)" stroke-width="1.5" vector-effect="non-scaling-stroke"/>
    <path d="${line('equity')}" fill="none" stroke="var(--chart-a)" stroke-width="2.2" vector-effect="non-scaling-stroke"/>
    <text x="${P.l}" y="${H - 6}" font-size="11" fill="var(--muted)">${time(pts[0].at)}</text>
    <text x="${W - P.r}" y="${H - 6}" font-size="11" fill="var(--muted)" text-anchor="end">${time(pts[pts.length - 1].at)}</text>
  </svg><div class="legend"><span><i style="background:var(--chart-a)"></i>Виртуальный счёт</span><span><i style="background:var(--chart-b)"></i>S&amp;P 500 (тот же капитал)</span><span><i style="background:var(--muted);height:1px"></i>Старт</span></div>`;
  $('#chartNote').textContent = T('{n} точек', { n: pts.length });
}

function renderGoal(d) {
  const pctOf = Math.max(0, Math.min(100, d.month_pnl / d.stretch * 100));
  const now = new Date(), dim = new Date(now.getFullYear(), now.getMonth() + 1, 0).getDate();
  $('#goal').innerHTML = `
    <div class="kpi" style="border:0;padding:0">
      <div class="l">Заработано в этом месяце</div>
      <div class="v ${cls(d.month_pnl)}">${eur(d.month_pnl, true)}</div>
    </div>
    <div class="bar"><div style="width:${pctOf}%"></div><span class="tick" style="left:${d.target / d.stretch * 100}%"></span></div>
    <div class="small muted" style="display:flex;justify-content:space-between"><span>0 €</span><span>${T('цель {t}', { t: eur(d.target) })}</span><span>${eur(d.stretch)}</span></div>
    <p class="small" style="margin-top:14px">${goalText(d, now.getDate(), dim)}</p>
    <p class="small muted">${T('Цель {a}–{b} в месяц на {c} — это {p1}–{p2}% в месяц (≈{y1}–{y2}% в год). Для сравнения: рынок акций в среднем даёт около 7–10% в год. Только реальная статистика за 1–2 месяца покажет, достижимо ли это.', {
      a: eur(d.target), b: eur(d.stretch), c: eur(d.start_capital), p1: (d.target / d.start_capital * 100).toFixed(0), p2: (d.stretch / d.start_capital * 100).toFixed(0),
      y1: Math.round((Math.pow(1 + d.target / d.start_capital, 12) - 1) * 100), y2: Math.round((Math.pow(1 + d.stretch / d.start_capital, 12) - 1) * 100) })}</p>`;
}
function goalText(d, day, dim) {
  if (d.per_month_pace == null) return 'Пока мало данных для прогноза. Нужно минимум 3 дня работы.';
  if (d.per_month_pace >= d.stretch) return T('Текущий темп ({p}/мес) выше желаемой цели. Нужно больше сделок, чтобы убедиться, что это не случайность.', { p: eur(d.per_month_pace) });
  if (d.per_month_pace >= d.target) return T('Текущий темп ({p}/мес) достигает цели.', { p: eur(d.per_month_pace) });
  return T('Текущий темп {p}/мес — ниже цели.', { p: eur(d.per_month_pace) });
}

function table(head, rows, numCols = []) {
  return `<div class="table-wrap"><table><thead><tr>${head.map((h, i) => `<th class="${numCols.includes(i) ? 'num' : ''}">${h}</th>`).join('')}</tr></thead>
    <tbody>${rows.map(r => `<tr>${r.map((c, i) => `<td class="${numCols.includes(i) ? 'num' : ''}">${c}</td>`).join('')}</tr>`).join('')}</tbody></table></div>`;
}

// ------------------------------------------------------------ news
let newsData = null;
async function loadNews() { newsData = await api('/api/news'); renderNews(); if (window.NewsFeed) NewsFeed.render(newsData); }
function renderNews() {
  if (!newsData) return;
  const f = $('#newsFilter').value, q = $('#newsSearch').value.trim().toLowerCase();
  let list = newsData.stories;
  if (f === 'tradable') list = list.filter(s => s.status === 'verified_official' || s.status === 'corroborated');
  if (f === 'signals') list = list.filter(s => (s.signals || []).length);
  if (f === 'rejected') list = list.filter(s => s.status === 'rejected');
  if (q) list = list.filter(s => JSON.stringify(s).toLowerCase().includes(q));
  const feeds = newsData.feeds || {};
  const bad = Object.entries(feeds).filter(([, v]) => v !== 'ok');
  $('#newsMeta').innerHTML = `${T('Источников: {n}', { n: Object.keys(feeds).length || '…' })}${bad.length ? ` · <span class="warn">${T('недоступно: {list}', { list: bad.map(b => esc(b[0])).join(', ') })}</span>` : ''} · ${T('ожидают анализа: {n}', { n: newsData.pending })}`;
  $('#stories').innerHTML = list.length ? list.slice(0, 80).map(storyHtml).join('') : '<div class="empty">Нет событий под этот фильтр.</div>';
}
function storyHtml(s) {
  const first = (s.items[0] || {}).analysis || {};
  return `<div class="story">
    <div class="story-h">
      <div><div class="story-title">${esc(first.summary_ru || s.headline || s.description)}</div>
        <div class="meta">${T('{ev} · {ago} · {n} публ. · независимых: {ind}', { ev: esc(T(EVENT_RU[s.event_type] || s.event_type || '')), ago: ago(s.first_seen), n: s.items.length, ind: s.independent_owners ?? 0 })}</div></div>
      <span class="tag ${STATUS_TAG[s.status] || ''}">${esc(s.status_ru || 'анализируется')}</span>
    </div>
    <ul class="items">${s.items.map(n => `<li><span class="tag">${n.tier === 1 ? 'офиц.' : 'СМИ'}</span><b>${esc(n.source)}</b>
      <a href="${safeUrl(n.url)}" target="_blank" rel="noopener">${esc(n.title)}</a>
      ${n.analysis ? `<span class="muted small">${T('{type} · достоверность {c}%', { type: esc(T(CONTENT_RU[n.analysis.content_type] || '')), c: Math.round((n.analysis.credibility || 0) * 100) })}${n.analysis.engine === 'rules' ? T(' · правила') : ''}</span>` : ''}</li>`).join('')}</ul>
    ${s.items.map(n => n.analysis && n.analysis.credibility_notes_ru).filter(Boolean).slice(0, 2).map(t => `<div class="notes">⚠ ${esc(t)}</div>`).join('')}
    ${(s.signals || []).length ? `<div class="sig">${s.signals.map(g => `<span class="tag ${g.direction}">${tk(g.ticker)} ${g.direction === 'long' ? '▲' : '▼'} ${Math.round(g.confidence * 100)}%</span>`).join('')}</div>
      <div class="muted small" style="margin-top:4px">${esc((s.signals[0] || {}).reason_ru || '')}</div>` : ''}
    ${(s.decisions || []).length ? `<div class="dec">${s.decisions.map(esc).join('<br>')}</div>` : ''}
  </div>`;
}
$('#newsFilter').addEventListener('change', renderNews);
$('#newsSearch').addEventListener('input', renderNews);

// ------------------------------------------------------------ trades & learning
async function loadLearning() {
  const d = await api('/api/learning');
  $('#tradeCount').textContent = T('{n} сделок', { n: d.trades.length });
  $('#tradesTable').innerHTML = d.trades.length ? table(
    ['Закрыта', 'Инструмент', 'Размер', 'Вход → выход', 'Результат', 'Выход', 'Новость и проверка'],
    d.trades.map(t => [
      time(t.closed_at), `${tk(t.ticker)} ${dirTag(t.direction)}`, eur(t.size_eur),
      `${usd(t.entry_price)} → ${usd(t.exit_price)}<div class="muted small">${T('{n} мин', { n: t.minutes_held })}</div>`,
      `<span class="${cls(t.pnl_eur)}">${eur(t.pnl_eur, true)}</span><div class="muted small">${T('{p} после комиссий', { p: pct(t.net_return_pct) })}</div>`,
      esc(t.exit_reason),
      `<div class="small">${esc(t.headline)}</div><div class="muted small">${esc(T(t.verification || ''))} · ${esc((t.sources || []).join(', '))}</div>`
    ]), [2, 3, 4]) : '<div class="empty">Сделок пока нет.</div>';
  const grp = (rows, nameMap) => rows.length ? table(['', 'Сделок', 'Прибыльных', 'Итог'], rows.map(r => [
    esc((nameMap && nameMap[r.name]) || r.name || '—'), r.trades, r.win_rate + '%', `<span class="${cls(r.pnl_eur)}">${eur(r.pnl_eur, true)}</span>`
  ]), [1, 2, 3]) : '<div class="empty">Нет данных</div>';
  $('#byEvent').innerHTML = grp(d.by_event, EVENT_RU);
  $('#byVerification').innerHTML = grp(d.by_verification);
  $('#byExit').innerHTML = grp(d.by_exit);
  $('#rules').innerHTML = d.rules.length ? table(['Событие', 'Инструмент', 'Сделок', 'Прибыльных', 'Средн. результат', 'Итог', 'Вес', 'Статус'],
    d.rules.map(r => [esc(EVENT_RU[r.event_type] || r.event_type), `${tk(r.ticker)} ${dirTag(r.direction)}`, r.trades, r.win_rate + '%',
      `<span class="${cls(r.avg_return_pct)}">${pct(r.avg_return_pct, 3)}</span>`, `<span class="${cls(r.pnl_eur)}">${eur(r.pnl_eur, true)}</span>`,
      r.weight + '×', `<span class="tag ${r.weight === 0 ? 'bad' : r.weight > 1 ? 'ok' : r.weight < 1 ? 'wait' : ''}">${esc(r.status)}</span>`]),
    [2, 3, 4, 5, 6]) : '<div class="empty">Правила появятся после первых закрытых сделок.</div>';
  renderLearningResearch(d);
}

// Shadow tests + research reader (Learning tab)
const VARIANT_RU = { verified: 'Подтверждённые', single: 'Один источник', late: 'Поздние (старше 45 мин)' };
const EVIDENCE_RU = { strong: 'сильные данные', medium: 'одно исследование', weak: 'мало данных', opinion: 'мнение' };
function renderLearningResearch(d) {
  const sh = d.shadow, ev = sh.evidence;
  const cell = a => a && a.n ? `<span class="${cls(a.avg)}">${pct(a.avg, 2)}</span><div class="muted small">${T('{n} шт · {w}% в плюсе', { n: a.n, w: a.win_rate })}</div>` : '<span class="muted">—</span>';
  $('#lrMode').textContent = d.learning_mode ? T('учебный режим включён') : T('учебный режим выключен');
  $('#shadowKpis').innerHTML = [
    kpi('Теневых тестов завершено', String(ev.samples), T('ещё идут: {n}', { n: ev.pending })),
    kpi('Пропущено (биржа закрыта)', String(ev.dropped), T('без цены тест нечестный')),
    kpi('Прочитано статей', `${d.research.counts.analysed} / ${d.research.counts.total}`, T('{n} источников', { n: d.research.counts.sources.length }))
  ].join('');
  $('#shadowGrid').innerHTML = table(['', '5 мин', '15 мин', '60 мин'],
    ['verified', 'single', 'late'].map(v => [T(VARIANT_RU[v]), cell(ev.by_variant[v]['5']), cell(ev.by_variant[v]['15']), cell(ev.by_variant[v]['60'])]), [1, 2, 3]);
  const holds = Object.entries(sh.hold);
  $('#shadowHold').innerHTML = (holds.length ? table(['Тип события', 'Держать'], holds.map(([e, m]) => [esc(T(EVENT_RU[e] || e)), T('{m} мин', { m })]), [1])
    : `<div class="empty">${T('Пока мало теневых тестов — используется время из Настроек: {m} мин.', { m: sh.default_hold })}</div>`);
  const VERDICT = { yes: ['ok', 'подтверждается'], no: ['bad', 'не подтверждается'] };
  $('#questions').innerHTML = table(['Вопрос', 'Статей', 'Данные приложения'], d.questions.map(q => {
    const v = VERDICT[q.verdict];
    const app = !q.checked ? `<span class="muted">${T('не проверяется автоматически')}</span>`
      : v ? `<span class="tag ${v[0]}">${T(v[1])}</span><div class="muted small">${esc(q.detail)}</div>`
        : `<span class="tag wait">${T('мало данных')}</span>`;
    return [esc(T(q.text)), q.articles, app];
  }), [1]);
  const c = d.research.counts;
  $('#researchMeta').textContent = c.fetched_at ? T('обновлено {t}', { t: time(c.fetched_at) }) : '';
  $('#research').innerHTML = d.research.items.length ? d.research.items.map(x => `
    <div class="rs-item"><div class="small muted">${esc(x.source)} · ${time(x.published_at)} · <span class="tag">${esc(T(EVIDENCE_RU[x.evidence] || x.evidence))}</span></div>
      <div><b>${esc((LANG === 'en' ? x.finding_en : x.finding_ru) || x.finding_en || '')}</b></div>
      <a class="small" href="${safeUrl(x.url)}" target="_blank" rel="noopener noreferrer">${esc(x.title)}</a></div>`).join('')
    : `<div class="empty">${T('Статьи появятся, когда ИИ разберёт новости — исследования читаются в свободное время.')}</div>`;
  $('#shadowRules').innerHTML = sh.rules.length ? table(['Событие', 'Инструмент', '5 мин', '15 мин', '60 мин'],
    sh.rules.map(r => [esc(T(EVENT_RU[r.event_type] || r.event_type)), `${tk(r.ticker)} ${dirTag(r.direction)}`, cell(r.h5), cell(r.h15), cell(r.h60)]), [2, 3, 4])
    : `<div class="empty">${T('Первые результаты появятся через 5–60 минут после новостей с сигналами, пока открыта биржа (крипта — круглосуточно).')}</div>`;
}

// ------------------------------------------------------------ portfolio
async function loadPortfolio() {
  const d = await api('/api/portfolio');
  const h = d.holdings;
  const tot = h.reduce((a, r) => ({ cost: a.cost + r.cost_usd, value: a.value + (r.value_usd ?? r.cost_usd), eur: a.eur + (r.value_eur ?? 0), pnl: a.pnl + (r.pnl_eur ?? 0) }), { cost: 0, value: 0, eur: 0, pnl: 0 });
  const totPct = tot.cost ? (tot.value / tot.cost - 1) * 100 : null;
  $('#pfTotals').innerHTML = h.length ? [
    kpi('Стоимость', eur(tot.eur), usd(tot.value)),
    kpi('Прибыль / убыток', `<span class="${cls(tot.pnl)}">${eur(tot.pnl, true)}</span>`, `<span class="${cls(totPct)}">${pct(totPct)}</span>`),
    kpi('Вложено', usd(tot.cost), T('курс USD→EUR {r}', { r: d.usd_eur }))
  ].join('') : '';
  $('#pfTable').innerHTML = h.length ? table(['Тикер', 'Кол-во', 'Покупка', 'Сейчас', 'За день', 'Стоимость', 'Прибыль', ''],
    h.map(r => [`${tk(r.ticker)}${r.note ? `<div class="muted small">${esc(r.note)}</div>` : ''}`, r.qty,
      `${usd(r.buy_price)}<div class="muted small">${esc(r.buy_date || '')}</div>`, usd(r.price),
      `<span class="${cls(r.day_change_pct)}">${pct(r.day_change_pct)}</span>`,
      `${eur(r.value_eur)}<div class="muted small">${usd(r.value_usd)}</div>`,
      `<span class="${cls(r.pnl_eur)}">${eur(r.pnl_eur, true)}</span><div class="small ${cls(r.pnl_pct)}">${pct(r.pnl_pct)}</div>`,
      `<button class="icon" data-del="${r.id}" title="${T('Удалить')}">✕</button>`]), [1, 2, 3, 4, 5, 6])
    : `<div class="empty">${T('Добавьте акции, которые у вас есть, чтобы следить за их стоимостью.')}${d.prices_available ? '' : T(' Для цен нужен ключ Finnhub.')}</div>`;
}
$('#pfForm').addEventListener('submit', async e => {
  e.preventDefault();
  $('#pfErr').textContent = '';
  try {
    await api('/api/portfolio', { method: 'POST', body: JSON.stringify(Object.fromEntries(new FormData(e.target))) });
    e.target.reset(); loadPortfolio();
  } catch (err) { $('#pfErr').textContent = err.message; }
});
$('#pfTable').addEventListener('click', async e => {
  const id = e.target.dataset.del; if (!id) return;
  if (!confirm(T('Удалить эту позицию из списка?'))) return;
  await api('/api/portfolio', { method: 'DELETE', body: JSON.stringify({ id }) });
  loadPortfolio();
});

// ------------------------------------------------------------ settings
async function loadSettings() {
  const s = await api('/api/settings');
  const f = $('#settingsForm');
  for (const [k, v] of Object.entries(s)) {
    const el = f.elements[k]; if (!el) continue;
    if (el.type === 'checkbox') el.checked = !!v; else el.value = v;
  }
  loadNotifyLog();
}
function collectSettings() {
  const body = {};
  for (const el of $('#settingsForm').elements) {
    if (!el.name) continue;
    body[el.name] = el.type === 'checkbox' ? el.checked : el.type === 'number' ? Number(el.value) : el.value;
  }
  if (body.min_independent_sources < 2) body.min_independent_sources = 2;
  return body;
}

// ------------------------------------------------------------ phone alerts
const KIND_RU = { news: 'Новость', trades: 'Сделки', morning: 'Утренняя сводка', daily: 'Итог дня', weekly: 'Итог недели', monthly: 'Итог месяца', test: 'Тест' };
async function loadNotifyLog() {
  const d = await api('/api/notify');
  $('#ntChannels').textContent = d.channels.length ? T('Включено: {list}', { list: d.channels.map(c => ({ telegram: 'Telegram', imessage: 'iMessage', whatsapp: 'WhatsApp' })[c]).join(', ') }) : T('Ни один канал не настроен');
  $('#ntLog').innerHTML = d.log.length ? table(['Когда', 'Тип', 'Текст', 'Доставка'], d.log.map(l => [
    time(l.at), T(KIND_RU[l.kind] || l.kind), `<div class="small" style="white-space:pre-wrap;max-width:520px">${esc(l.text)}</div>`,
    Object.entries(l.results).map(([c, r]) => `<div class="small"><b>${c}</b> ${r === 'ok' ? '<span class="pos">✓</span>' : `<span class="neg">${esc(r)}</span>`}</div>`).join('')
  ])) : '<div class="empty">Уведомлений пока не было.</div>';
}
$('#settingsForm').addEventListener('click', async e => {
  const ch = e.target.dataset.test;
  if (!ch && e.target.id !== 'ntFindChat') return;
  $('#ntErr').textContent = '';
  try {
    const body = collectSettings();
    if (dash) body.demo_prices = dash.setup.demo; // switching price mode needs the confirmation of the main Save button
    await api('/api/settings', { method: 'POST', body: JSON.stringify(body) }); // save what was typed first
    if (e.target.id === 'ntFindChat') {
      const r = await api('/api/notify/telegram-chat', { method: 'POST', body: '{}' });
      $('#settingsForm').elements.notify_telegram_chat.value = r.chat_id;
      $('#ntErr').innerHTML = `<span class="pos">${T('Найден чат: {name}. Сохранено.', { name: esc(r.name || r.chat_id) })}</span>`;
    } else {
      e.target.disabled = true;
      const r = await api('/api/notify/test', { method: 'POST', body: JSON.stringify({ channel: ch }) });
      $('#ntErr').innerHTML = r.result === 'ok' ? `<span class="pos">${T('Отправлено — проверьте телефон.')}</span>` : esc(r.result);
    }
  } catch (err) { $('#ntErr').textContent = err.message; }
  e.target.disabled = false;
  loadNotifyLog();
});

$('#settingsForm').addEventListener('submit', async e => {
  e.preventDefault();
  const body = collectSettings();
  const demoChanged = dash && body.demo_prices !== dash.setup.demo;
  if (demoChanged && !confirm(T('Смена режима цен сбросит виртуальный счёт и статистику обучения, чтобы не смешивать демо и реальные данные. Продолжить?'))) return;
  try {
    const r = await api('/api/settings', { method: 'POST', body: JSON.stringify(body) });
    $('#saved').textContent = (r.ignored || []).length ? T('Сохранено ✓ (часть настроек меняется только на Mac)') : T('Сохранено ✓');
    loadSettings();
  }
  catch (err) { $('#saved').textContent = err.message; }
  setTimeout(() => $('#saved').textContent = '', 3000);
});
$('#resetBtn').addEventListener('click', async () => {
  if (!confirm(T('Сбросить виртуальный счёт? Все виртуальные сделки и статистика обучения будут удалены. Новости и ваш портфель останутся.'))) return;
  try { await api('/api/reset', { method: 'POST', body: '{}' }); showTab('overview'); }
  catch (err) { alert(err.message); } // from the phone: "only on the Mac itself"
});

// ------------------------------------------------------------ refresh loop
async function refresh() {
  try {
    if (tab === 'overview') { await loadDashboard(); if (window.ProStats) await ProStats.renderRisk(); }
    else if (!dash) await loadDashboard().catch(() => {});
    if (tab === 'finance' && window.FinanceTab && !['import', 'ask'].includes(window.FinanceTab.current())) await window.FinanceTab.load();
    if (tab === 'market' && window.MarketTab) await window.MarketTab.load();
    if (tab === 'terminal' && window.TerminalTab) await TerminalTab.load();
    if (tab === 'books' && window.BooksTab) await BooksTab.load();
    if (tab === 'strategies' && window.StrategiesTab) await StrategiesTab.load();
    if (tab === 'portfolio' && window.StrategiesTab) await StrategiesTab.loadManual();
    if (tab === 'stats' && window.StatsTab) { await window.StatsTab.load(); if (window.ProStats) await ProStats.renderPro(); }
    if (tab === 'news') await loadNews();
    if (tab === 'trades' || tab === 'learning') await loadLearning();
    if (tab === 'portfolio') await loadPortfolio();
    if (tab === 'settings' && !refresh.settingsLoaded) { await loadSettings(); refresh.settingsLoaded = true; }
    $('.pulse').style.background = '';
  } catch (err) {
    $('#liveText').textContent = T('Нет связи с сервером');
    $('.pulse').style.background = 'var(--neg)';
  }
}
document.querySelectorAll('nav button').forEach(b => b.addEventListener('click', () => { if (b.dataset.tab !== 'settings') refresh.settingsLoaded = false; }));
showTab(tab);
setInterval(() => { if (tab !== 'settings') refresh(); }, 15000);
