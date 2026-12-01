'use strict';
// Personal finance tab. Uses helpers from app.js: $, esc, api, table, kpi, cls, pct.
(function () {
  const uah = (v, sign) => v == null ? '—' : (sign && v > 0 ? '+' : '') + new Intl.NumberFormat(LOCALE, { style: 'currency', currency: 'UAH', maximumFractionDigits: 0 }).format(v);
  const money = (v, cur) => { try { return new Intl.NumberFormat(LOCALE, { style: 'currency', currency: cur || 'UAH', maximumFractionDigits: 2 }).format(v); } catch { return v.toFixed(2) + ' ' + cur; } };
  const monthName = m => { const [y, mo] = m.split('-'); return new Date(+y, +mo - 1, 1).toLocaleDateString(LOCALE, { month: 'long', year: 'numeric' }); };

  let sub = 'summary', data = null, month = new Date().toISOString().slice(0, 7), loadedMonthOptions = false;
  try { sub = localStorage.getItem('newslab-fin-sub') || 'summary'; } catch {}

  function showSub(s) {
    sub = s;
    try { localStorage.setItem('newslab-fin-sub', s); } catch {}
    document.querySelectorAll('#finNav button').forEach(b => b.classList.toggle('active', b.dataset.sub === s));
    document.querySelectorAll('#tab-finance .sub').forEach(x => x.classList.toggle('active', x.id === 'sub-' + s));
    load();
  }
  $('#finNav').addEventListener('click', e => { if (e.target.dataset.sub) showSub(e.target.dataset.sub); });
  $('#finMonth').addEventListener('change', e => { month = e.target.value; load(); });

  async function load() {
    data = await api('/api/finance?month=' + month);
    renderSetup();
    fillSelects();
    if (sub === 'summary') renderSummary();
    if (sub === 'tx') loadTx();
    if (sub === 'subs') renderSubs();
    if (sub === 'budgets') renderBudgets();
  }

  function renderSetup() {
    const m = data.monobank, msgs = [];
    if (!m.configured) msgs.push('<b>monobank не подключён.</b> Откройте api.monobank.ua, войдите через приложение monobank (QR-код) и скопируйте токен в «Настройки». Токен даёт доступ только на чтение.');
    else if (m.status && m.status.error) msgs.push(`<span class="neg">${esc(m.status.error)}</span>`);
    else if (m.progress != null && m.progress < 100) msgs.push(T('Загружаю историю monobank{c}: {p}%. monobank разрешает 1 запрос в минуту, поэтому год истории грузится около 10–15 минут на каждую карту.', { c: m.client ? ' (' + esc(m.client) + ')' : '', p: m.progress }));
    if (!data.accounts.some(a => a.bank !== 'monobank')) msgs.push('<b>Sense Bank:</b> у банка нет личного API — загрузите выписку в разделе «Импорт выписки».');
    if (!data.claude) msgs.push('Без ИИ операции распределяются по категориям только по коду продавца (MCC), а ассистент недоступен. Выберите ИИ в «Настройках».');
    $('#finSetup').hidden = !msgs.length;
    $('#finSetup').innerHTML = msgs.join('<br>');
  }

  function fillSelects() {
    if (!loadedMonthOptions || data.summary.months.length !== $('#finMonth').options.length) {
      const months = data.summary.months.map(m => m.month);
      if (!months.includes(month)) months.push(month);
      $('#finMonth').innerHTML = months.sort().reverse().map(m => `<option value="${m}" ${m === month ? 'selected' : ''}>${monthName(m)}</option>`).join('');
      loadedMonthOptions = true;
    }
    if ($('#txCat').options.length <= 1) {
      $('#txCat').innerHTML = '<option value="">Все категории</option>' + data.categories.map(c => `<option value="${esc(c)}">${esc(c)}</option>`).join('');
      $('#budgetCat').innerHTML = data.categories.filter(c => c !== 'Доход' && c !== 'Между своими счетами').map(c => `<option value="${esc(c)}">${esc(c)}</option>`).join('');
    }
    const accOpts = '<option value="">Все счета</option>' + data.accounts.filter(a => a.kind !== 'jar').map(a => `<option value="${esc(a.id)}">${esc(a.name)}</option>`).join('');
    if ($('#txAcc').innerHTML !== accOpts) { const v = $('#txAcc').value; $('#txAcc').innerHTML = accOpts; $('#txAcc').value = v; }
  }

  // ---------------------------------------------------------------- summary
  function renderSummary() {
    const s = data.summary, nw = data.net_worth;
    const prev = s.months.filter(m => m.month < s.month).slice(-3);
    let avgSpend = prev.length ? prev.reduce((a, m) => a + m.spending, 0) / prev.length : null;
    // For the current month compare with what is normally spent by this day of the month.
    const today = new Date(), isCurrent = s.month === today.toISOString().slice(0, 7);
    if (avgSpend && isCurrent) avgSpend *= today.getDate() / new Date(today.getFullYear(), today.getMonth() + 1, 0).getDate();
    const diff = avgSpend && (!isCurrent || today.getDate() >= 5) ? (s.spending / avgSpend - 1) * 100 : null;
    $('#finKpis').innerHTML = [
      kpi(T('Расходы за {m}', { m: monthName(s.month) }), uah(s.spending), diff == null ? (avgSpend ? T('обычно к этому дню ≈ {v}', { v: uah(avgSpend) }) : '') : `<span class="${cls(-diff)}">${pct(diff, 0)}</span> ${isCurrent ? T('к обычному темпу') : T('к среднему за 3 мес')}`),
      kpi('Доходы', `<span class="pos">${uah(s.income)}</span>`, ''),
      kpi('Отложено', `<span class="${cls(s.saved)}">${uah(s.saved, true)}</span>`, s.income > 0 ? T('{p}% от дохода', { p: Math.round(s.saved / s.income * 100) }) : ''),
      kpi('Всего денег', uah(nw.total_uah), `${nw.total_eur ? '≈ ' + money(nw.total_eur, 'EUR') + ' · ' : ''}${T('инвестиции {v}', { v: uah(nw.investments_uah) })}`),
      kpi('Без категории', s.uncategorized, s.uncategorized ? 'можно разобрать в «Операциях»' : 'всё разобрано')
    ].join('');
    $('#finCatNote').textContent = data.rates_date ? T('курс НБУ на {d}: $ {usd}, € {eur}', { d: data.rates_date, usd: data.rates.USD?.toFixed(2), eur: data.rates.EUR?.toFixed(2) }) : '';
    const max = Math.max(1, ...s.by_category.map(c => Math.max(c.amount, c.budget || 0)));
    $('#finCats').innerHTML = s.by_category.length ? s.by_category.map(c => {
      const over = c.budget && c.amount > c.budget, warn = c.budget && c.amount > c.budget * 0.8;
      const vs = c.avg_3m ? `<span class="muted small"> · ${T('обычно {v}', { v: uah(c.avg_3m) })}</span>` : '';
      return `<div class="catrow"><a href="#" data-cat="${esc(c.category)}">${esc(c.category)}</a>
        <div class="bar ${over ? 'over' : warn ? 'warn' : ''}"><div style="width:${c.amount / max * 100}%"></div>${c.budget ? `<span class="tick" style="left:${c.budget / max * 100}%"></span>` : ''}</div>
        <div class="amt"><b>${uah(c.amount)}</b>${vs}</div></div>`;
    }).join('') : '<div class="empty">Нет расходов за этот месяц.</div>';
    $('#finAccounts').innerHTML = data.accounts.length ? table(['Счёт', 'Баланс', ''], data.accounts.map(a => [
      `${esc(a.name)}<div class="muted small">${esc(a.bank)}${a.manual ? T(' · баланс вводится вручную') : ''}${a.goal ? ' · ' + T('цель {v}', { v: money(a.goal, a.currency) }) : ''}</div>`,
      `<b>${money(a.balance, a.currency)}</b>${a.currency !== 'UAH' ? `<div class="muted small">${uah(a.balance_uah)}</div>` : ''}`,
      a.manual ? `<button class="icon" data-editacc="${esc(a.id)}" title="${T('Изменить баланс')}">✎</button>` : ''
    ]), [1]) : '<div class="empty">Счета появятся после подключения monobank или импорта выписки.</div>';
    renderMonthsChart(s.months);
    $('#finMerchants').innerHTML = s.top_merchants.length ? table(['', 'Раз', 'Сумма'], s.top_merchants.map(m => [esc(m.name), m.count, uah(m.amount)]), [1, 2]) : '<div class="empty">—</div>';
  }

  function renderMonthsChart(months) {
    const el = $('#finMonths');
    if (!months.length) { el.innerHTML = '<div class="empty">Нет данных</div>'; return; }
    const W = 640, H = 240, P = { l: 56, r: 8, t: 10, b: 28 };
    const max = Math.max(1, ...months.flatMap(m => [m.spending, m.income]));
    const bw = (W - P.l - P.r) / months.length, y = v => P.t + (1 - v / max) * (H - P.t - P.b);
    const ticks = [0, max / 2, max];
    el.innerHTML = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="${T('Доходы и расходы по месяцам')}">
      ${ticks.map(v => `<line x1="${P.l}" x2="${W - P.r}" y1="${y(v)}" y2="${y(v)}" stroke="var(--line)"/><text x="${P.l - 6}" y="${y(v) + 4}" font-size="11" text-anchor="end" fill="var(--muted)">${Math.round(v / 1000)}k</text>`).join('')}
      ${months.map((m, i) => { const x = P.l + i * bw; return `
        <rect x="${x + bw * 0.14}" y="${y(m.income)}" width="${bw * 0.34}" height="${H - P.b - y(m.income)}" fill="var(--pos)" rx="2"><title>${monthName(m.month)}: ${T('Доход')} ${uah(m.income)}</title></rect>
        <rect x="${x + bw * 0.52}" y="${y(m.spending)}" width="${bw * 0.34}" height="${H - P.b - y(m.spending)}" fill="var(--accent)" rx="2"><title>${monthName(m.month)}: ${T('Расходы')} ${uah(m.spending)}</title></rect>
        <text x="${x + bw / 2}" y="${H - 10}" font-size="11" text-anchor="middle" fill="var(--muted)">${m.month.slice(5)}.${m.month.slice(2, 4)}</text>`; }).join('')}
    </svg><div class="legend"><span><i style="background:var(--pos)"></i>Доход</span><span><i style="background:var(--accent)"></i>Расходы</span></div>`;
  }

  $('#tab-finance').addEventListener('click', async e => {
    const c = e.target.dataset.cat;
    if (c) { e.preventDefault(); $('#txCat').value = c; showSub('tx'); return; }
    const acc = e.target.dataset.editacc;
    if (acc) {
      const a = data.accounts.find(x => x.id === acc);
      const v = prompt(T('Текущий баланс «{n}» ({c}):', { n: a.name, c: a.currency }), a.balance);
      if (v == null) return;
      await api('/api/finance/account', { method: 'POST', body: JSON.stringify({ id: acc, balance: parseFloat(String(v).replace(',', '.')) }) });
      load();
    }
  });

  // ---------------------------------------------------------------- transactions
  let txTimer;
  async function loadTx() {
    const q = new URLSearchParams({ month, category: $('#txCat').value, account: $('#txAcc').value, q: $('#txSearch').value });
    const d = await api('/api/finance/transactions?' + q);
    const sum = d.transactions.reduce((a, t) => a + (t.currency === 'UAH' ? t.amount : 0), 0);
    $('#txMeta').textContent = T('{n} операций', { n: d.total }) + (d.total > 500 ? T(' (показаны первые 500)') : '') + T(' · итого в гривне: {v}', { v: uah(sum, true) });
    $('#txTable').innerHTML = d.transactions.length ? table(['Дата', 'Описание', 'Счёт', 'Сумма', 'Категория'], d.transactions.map(t => [
      new Date(t.time * 1000).toLocaleString(LOCALE, { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' }),
      `${esc(t.description)}${t.comment ? `<div class="muted small">${esc(t.comment)}</div>` : ''}${t.hold ? ` <span class="tag wait">${T('в обработке')}</span>` : ''}`,
      `<span class="small muted">${esc(t.account_name)}</span>`,
      `<b class="${cls(t.amount)}">${money(t.amount, t.currency)}</b>${t.cashback ? `<div class="pos small">${T('кешбэк {v}', { v: money(t.cashback, 'UAH') })}</div>` : ''}`,
      `<select class="cat-select" data-tx="${esc(t.id)}">${data.categories.map(c => `<option value="${esc(c)}" ${c === t.category ? 'selected' : ''}>${esc(c)}</option>`).join('')}</select>
       <div class="muted small">${T({ mcc: 'по коду продавца', claude: 'Claude', rule: 'ваше правило', manual: 'вручную', auto: 'авто', none: '', 'claude-tried': '' }[t.category_source] || '')}</div>`
    ]), [3]) : '<div class="empty">Нет операций.</div>';
  }
  $('#txCat').addEventListener('change', loadTx);
  $('#txAcc').addEventListener('change', loadTx);
  $('#txSearch').addEventListener('input', () => { clearTimeout(txTimer); txTimer = setTimeout(loadTx, 250); });
  $('#txTable').addEventListener('change', async e => {
    const id = e.target.dataset.tx; if (!id) return;
    const all = confirm(T('Применить эту категорию ко всем операциям с таким же описанием (и к будущим)?\n\nОК — ко всем, Отмена — только к этой.'));
    await api('/api/finance/category', { method: 'POST', body: JSON.stringify({ id, category: e.target.value, apply_all: all }) });
    loadTx();
  });

  // ---------------------------------------------------------------- subscriptions & budgets
  function renderSubs() {
    const s = data.subscriptions;
    $('#subsTotal').textContent = s.length ? T('≈ {v} в год', { v: uah(s.reduce((a, x) => a + x.yearly_cost, 0)) }) : '';
    $('#subsTable').innerHTML = s.length ? table(['Получатель', 'Категория', 'Последний платёж', 'Изменение', 'Следующий', 'В год'], s.map(x => [
      `<b>${esc(x.name)}</b><div class="muted small">${T('{n} мес подряд', { n: x.months_seen })}</div>`, esc(x.category),
      `${uah(x.last_amount)}<div class="muted small">${x.last_date}</div>`,
      x.price_change_pct ? `<span class="${x.price_change_pct > 0 ? 'neg' : 'pos'}">${pct(x.price_change_pct, 1)}</span><div class="muted small">${T('было {v}', { v: uah(x.previous_amount) })}</div>` : '—',
      x.next_expected, uah(x.yearly_cost)
    ]), [2, 3, 5]) : '<div class="empty">Подписки появятся, когда загрузится история хотя бы за 2–3 месяца.</div>';
  }
  function renderBudgets() {
    const b = data.summary.budgets;
    $('#budgetList').innerHTML = b.length ? b.map(x => `<div class="catrow"><span>${esc(x.category)}</span>
      <div class="bar ${x.pct > 100 ? 'over' : x.pct > 80 ? 'warn' : ''}"><div style="width:${Math.min(100, x.pct || 0)}%"></div></div>
      <div class="amt"><b>${uah(x.spent)}</b> <span class="muted small">${T('из {v}', { v: uah(x.limit) })}</span>
      <button class="icon" data-delbudget="${esc(x.category)}" title="${T('Удалить')}">✕</button></div></div>`).join('') : '<div class="empty">Бюджетов пока нет.</div>';
  }
  $('#budgetForm').addEventListener('submit', async e => {
    e.preventDefault();
    await api('/api/finance/budget', { method: 'POST', body: JSON.stringify(Object.fromEntries(new FormData(e.target))) });
    e.target.reset(); load();
  });
  $('#budgetList').addEventListener('click', async e => {
    const c = e.target.dataset.delbudget; if (!c) return;
    await api('/api/finance/budget', { method: 'POST', body: JSON.stringify({ category: c, limit: 0 }) });
    load();
  });

  // ---------------------------------------------------------------- import
  let imp = null;
  const FIELDS = [['date', 'Дата *'], ['description', 'Описание'], ['amount', 'Сумма (±)'], ['debit', 'Списание'], ['credit', 'Зачисление'], ['currency', 'Валюта'], ['mcc', 'MCC']];
  const GUESS = { date: /дата|date/i, description: /опис|призначення|назнач|деталі|description|merchant/i, amount: /сума.*(валют[іи] (карт|рахун)|операц)|^сума$|сумма|amount/i,
    debit: /списан|витрат|дебет|debit/i, credit: /зарахув|надходж|кредит|credit/i, currency: /^\s*(валюта|currency)\b/i, mcc: /mcc/i };
  $('#impFile').addEventListener('change', async e => {
    const f = e.target.files[0]; if (!f) return;
    $('#impErr').textContent = ''; $('#impResult').textContent = ''; $('#impMap').hidden = true;
    const b64 = await new Promise((res, rej) => { const r = new FileReader(); r.onload = () => res(r.result.split(',')[1]); r.onerror = rej; r.readAsDataURL(f); });
    try {
      imp = await api('/api/finance/import/preview', { method: 'POST', body: JSON.stringify({ filename: f.name, data: b64 }) });
      renderImport();
    } catch (err) { $('#impErr').textContent = err.message; }
  });
  function renderImport() {
    const header = imp.rows[imp.header_row] || [];
    const saved = (data.import_mappings || {})[$('#impBank').value] || {};
    const opts = sel => '<option value="">—</option>' + header.map((h, i) => `<option value="${i}" ${String(sel) === String(i) ? 'selected' : ''}>${esc(h || T('колонка {n}', { n: i + 1 }))}</option>`).join('');
    $('#impSelects').innerHTML = `<label>Строка заголовков<input type="number" id="impHeader" min="1" value="${imp.header_row + 1}"></label>` + FIELDS.map(([k, l]) => {
      let sel = saved[k] != null && header[saved[k]] != null ? saved[k] : header.findIndex(h => GUESS[k].test(h || ''));
      if (k === 'amount' && sel >= 0 && GUESS.debit.test(header[sel] || '')) sel = -1;
      return `<label>${l}<select data-map="${k}">${opts(sel >= 0 ? sel : '')}</select></label>`;
    }).join('');
    $('#impPositive').checked = !!saved.expenses_positive;
    $('#impPreview').innerHTML = table(header.map(h => esc(h)), imp.rows.slice(imp.header_row + 1, imp.header_row + 9).map(r => header.map((_, i) => esc(r[i] || ''))));
    $('#impMap').hidden = false;
  }
  $('#impSelects').addEventListener('change', e => {
    if (e.target.id === 'impHeader') { imp.header_row = Math.max(0, e.target.value - 1); renderImport(); }
  });
  $('#impGo').addEventListener('click', async () => {
    const mapping = { header_row: imp.header_row, bank: $('#impBank').value, account: $('#impAccount').value || `${$('#impBank').value} ${$('#impCurrency').value}`,
      account_currency: $('#impCurrency').value, expenses_positive: $('#impPositive').checked };
    document.querySelectorAll('[data-map]').forEach(s => mapping[s.dataset.map] = s.value);
    try {
      const r = await api('/api/finance/import/commit', { method: 'POST', body: JSON.stringify({ token: imp.token, mapping }) });
      $('#impResult').innerHTML = `<span class="pos">${T('Добавлено {a} операций.', { a: r.added })}</span> ${T('Дубликатов: {d}. Пропущено строк: {s}.', { d: r.duplicates, s: r.skipped })}`;
      $('#impErr').textContent = ''; $('#impFile').value = '';
      loadedMonthOptions = false; load();
    } catch (err) { $('#impErr').textContent = err.message; }
  });

  // ---------------------------------------------------------------- assistant
  $('#askForm').addEventListener('submit', async e => {
    e.preventDefault();
    const box = $('#askAnswer');
    box.hidden = false; box.textContent = T('Думаю…');
    try { const r = await api('/api/finance/ask', { method: 'POST', body: JSON.stringify({ question: $('#askInput').value }) }); box.textContent = r.answer; }
    catch (err) { box.innerHTML = `<span class="neg">${esc(err.message)}</span>`; }
  });

  window.FinanceTab = { load, showSub: s => showSub(s), current: () => sub };
  document.querySelectorAll('#finNav button').forEach(b => b.classList.toggle('active', b.dataset.sub === sub));
  document.querySelectorAll('#tab-finance .sub').forEach(x => x.classList.toggle('active', x.id === 'sub-' + sub));
})();
