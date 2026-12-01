'use strict';
// Accounting tab: balance sheet, profit-and-loss statement, journal of operations, results per instrument.
// Uses helpers from app.js: $, esc, kpi, table, cls, pct, time, tk, api, T, LOCALE.
(function () {
  let account = 'auto', period = 'month';
  try { account = localStorage.getItem('newslab-bk-acc') || 'auto'; period = localStorage.getItem('newslab-bk-period') || 'month'; } catch {}

  const money = (v, cur, sign) => v == null ? '—' :
    (sign && v > 0 ? '+' : '') + new Intl.NumberFormat(LOCALE, { style: 'currency', currency: cur, maximumFractionDigits: 2 }).format(v);
  const TYPE_RU = { deposit: 'Пополнение', trade_result: 'Результат сделки', fees: 'Комиссии' };

  async function load() {
    document.querySelectorAll('#bkAcc button').forEach(b => b.classList.toggle('active', b.dataset.acc === account));
    document.querySelectorAll('#bkPeriod button').forEach(b => b.classList.toggle('active', b.dataset.p === period));
    $('#bkCsv').href = `/api/export/ledger-${account}.csv`;
    const d = await api(`/api/ledger?account=${account}&period=${period}`);
    const c = d.currency, b = d.balance;
    $('#bkBalance').innerHTML = [
      kpi('Стартовый капитал', money(b.start_capital, c)),
      kpi('Реализованный результат', `<span class="${cls(b.realized)}">${money(b.realized, c, true)}</span>`, b.return_pct == null ? '' : T('{p} к капиталу', { p: pct(b.return_pct, 2) })),
      kpi('Валовая прибыль / убыток', `<span class="pos">${money(b.gross_profit, c)}</span> / <span class="neg">${money(b.gross_loss, c)}</span>`, T('до комиссий')),
      kpi('Комиссии и спред', `<span class="neg">${money(b.fees, c)}</span>`, T('{n} закрытых сделок', { n: b.trades })),
      kpi('Деньги на счёте', money(b.cash, c), T('капитал + реализованный результат')),
      kpi('В открытых позициях', money(b.in_positions, c), T('{n} позиций', { n: b.open_positions }) + (b.unrealized == null ? '' : ` · ${T('плавающий')} <span class="${cls(b.unrealized)}">${money(b.unrealized, c, true)}</span>`))
    ].join('');
    $('#bkStatement').innerHTML = d.statement.length ? table(
      ['Период', 'Сделок', 'Прибыльных', 'Валовая прибыль', 'Валовой убыток', 'Комиссии', 'Итог'],
      d.statement.map(r => [esc(r.period), r.trades, r.win_rate + '%', `<span class="pos">${money(r.gross_profit, c)}</span>`,
        `<span class="neg">${money(r.gross_loss, c)}</span>`, `<span class="neg">${money(r.fees, c)}</span>`, `<b class="${cls(r.net)}">${money(r.net, c, true)}</b>`]),
      [1, 2, 3, 4, 5, 6]) : `<div class="empty">${T('Закрытых сделок пока нет.')}</div>`;
    $('#bkJournalNote').textContent = d.journal_total > d.journal.length ? T('последние {n} из {t} — всё в CSV', { n: d.journal.length, t: d.journal_total }) : T('{n} записей', { n: d.journal_total });
    $('#bkJournal').innerHTML = d.journal.length ? table(['Дата', 'Операция', 'Инструмент', 'Описание', 'Сумма', 'Баланс'],
      d.journal.map(e => [time(e.at), esc(T(TYPE_RU[e.type] || e.type)), e.instrument ? tk(e.instrument) : '', `<span class="small">${esc(e.description)}</span>`,
        `<span class="${cls(e.amount)}">${money(e.amount, c, true)}</span>`, money(e.balance, c)]), [4, 5]) : `<div class="empty">${T('Записей нет.')}</div>`;
    $('#bkByInstr').innerHTML = d.by_instrument.length ? table(['Инструмент', 'Сделок', 'Прибыльных', 'Комиссии', 'Итог'],
      d.by_instrument.map(r => [tk(r.instrument), r.trades, r.win_rate + '%', `<span class="neg">${money(r.fees, c)}</span>`, `<b class="${cls(r.net)}">${money(r.net, c, true)}</b>`]), [1, 2, 3, 4])
      : `<div class="empty">${T('Нет данных')}</div>`;
  }

  $('#bkAcc').addEventListener('click', e => { if (e.target.dataset.acc) { account = e.target.dataset.acc; try { localStorage.setItem('newslab-bk-acc', account); } catch {} load(); } });
  $('#bkPeriod').addEventListener('click', e => { if (e.target.dataset.p) { period = e.target.dataset.p; try { localStorage.setItem('newslab-bk-period', period); } catch {} load(); } });

  window.BooksTab = { load };
  if (typeof tab !== 'undefined' && tab === 'books') load().catch(() => {});
})();
