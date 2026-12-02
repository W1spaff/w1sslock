'use strict';
// Learning tab parts: Experiments (exit strategies, what affects results), Library (everything read),
// Learning journal (what was learned and changed). The "Summary" part is drawn by app.js (loadLearning).
(function () {
  let part = 'sum';
  try { part = localStorage.getItem('newslab-lab') || 'sum'; } catch {}
  const EV_RU = () => (typeof EVENT_RU !== 'undefined' ? EVENT_RU : {});
  const evName = e => T(EV_RU()[e] || e);
  const pp = (v, d = 2) => v == null ? '—' : (v > 0 ? '+' : '') + v.toFixed(d) + '%';
  const strat = s => [T('держать {m} мин', { m: s.hold }), s.tp ? T('тейк-профит {p}%', { p: s.tp }) : T('без тейк-профита'), s.sl ? T('стоп-лосс {p}%', { p: s.sl }) : T('без стоп-лосса')].join(' · ');

  function setPart(p) {
    part = p;
    try { localStorage.setItem('newslab-lab', p); } catch {}
    document.querySelectorAll('#labNav button').forEach(b => b.classList.toggle('active', b.dataset.lab === p));
    document.querySelectorAll('.lab-part').forEach(x => { x.hidden = x.id !== 'lab-' + p; });
  }
  function show(p) { setPart(p); load(); }
  $('#labNav').addEventListener('click', e => { if (e.target.dataset.lab) show(e.target.dataset.lab); });
  document.addEventListener('click', e => { if (e.target.dataset && e.target.dataset.labgo) show(e.target.dataset.labgo); });

  async function load() {
    if (part === 'exp') return loadExperiments();
    if (part === 'lib') return loadLibrary();
    if (part === 'log') return loadLog();
  }

  // ------------------------------------------------------------ experiments
  async function loadExperiments() {
    const ev = $('#expEvent').value, h = $('#expHorizon').value;
    const d = await api(`/api/experiments?event=${encodeURIComponent(ev)}&horizon=${h}`);
    $('#expProvenN').textContent = d.proven_samples;
    const cur = $('#expEvent').value;
    $('#expEvent').innerHTML = `<option value="">${T('Все события')}</option>` + d.events.map(e => `<option value="${esc(e)}" ${e === cur ? 'selected' : ''}>${esc(evName(e))}</option>`).join('');
    const best = d.strategies[0];
    const curStrat = d.strategies.find(s => s.hold === d.current.hold && s.tp === d.current.tp && s.sl === d.current.sl);
    $('#expKpis').innerHTML = [
      kpi('Тестов с путём цены', String(d.with_path), T('всего завершено {n}', { n: d.samples })),
      kpi('Лучшая стратегия', best && best.n ? `<span class="${cls(best.mean)}">${pp(best.mean)}</span>` : '—', best && best.n ? strat(best) : T('мало данных')),
      kpi('Текущие настройки', curStrat && curStrat.n ? `<span class="${cls(curStrat.mean)}">${pp(curStrat.mean)}</span>` : '—', strat(d.current)),
      kpi('Доказано стратегий', String(Object.keys(d.proven).length), T('по типам событий'))
    ].join('');
    // "proven" only for the strategy the trader really uses (picked on older stories, confirmed on newer ones)
    const pv = d.proven[cur];
    const isProven = s => pv && pv.hold === s.hold && pv.tp === s.tp && pv.sl === s.sl;
    const verdict = s => s.n < d.min_samples ? `<span class="tag">${T('мало данных')}</span>`
      : isProven(s) ? `<span class="tag ok">${T('доказано')}</span>`
      : s.significant && s.lo > 0 ? `<span class="tag ok">${T('похоже на плюс')}</span>`
        : s.significant && s.hi < 0 ? `<span class="tag bad">${T('убыточно')}</span>` : `<span class="tag wait">${T('не отличить от нуля')}</span>`;
    $('#expTable').innerHTML = d.strategies.length && d.strategies[0].n ? table(['Стратегия', 'Новостей', 'Средний результат', 'Строгий интервал', 'В плюсе', 'Вывод'],
      d.strategies.slice(0, 20).map(s => [strat(s) + (s === curStrat ? ` <span class="tag">${T('сейчас')}</span>` : ''), s.n,
        `<b class="${cls(s.mean)}">${pp(s.mean)}</b>`, `${pp(s.lo)} … ${pp(s.hi)}`, s.win_rate == null ? '—' : s.win_rate + '%', verdict(s)]), [1, 2, 3, 4])
      : `<div class="empty">${T('Нужны завершённые теневые тесты с путём цены (час после новости, пока открыта биржа; крипта — круглосуточно).')}</div>`;
    const r = d.reality, c = r.control, t = r.timing;
    const enough = s => s.n >= d.min_samples;
    const val = s => enough(s) ? `<span class="${cls(s.mean)}">${pp(s.mean)}</span>` : '—';
    $('#expReality').innerHTML = [
      kpi('Новости минус случайный вход', val(c.diff), T('{n} новостей · интервал {ci}', { n: c.diff.n, ci: enough(c.diff) ? `${pp(c.diff.lo)} … ${pp(c.diff.hi)}` : T('мало данных') })),
      kpi('Новости / случайный вход', c.news == null ? '—' : `${pp(c.news)} / ${pp(c.random)}`, T('после комиссий, через {m} мин', { m: r.horizon })),
      kpi('Прошло до нашего входа', val(t.before), T('от публикации до входа, {n} новостей', { n: t.before.n })),
      kpi('После входа', val(t.after), T('после комиссий; цена при публикации известна для {a} из {b} тестов', { a: t.with_price, b: t.tests }))
    ].join('');
    const DIM = { variant: 'Проверка новости', event: 'Тип события', regime: 'Настроение рынка', hour: 'Время суток (ваше)', wday: 'День недели',
      confidence: 'Уверенность сигнала', sources: 'Сколько изданий', direction: 'Направление', asset: 'Класс актива' };
    const NAME = { verified: 'Подтверждённые', single: 'Один источник', late: 'Поздние (старше 45 мин)', calm: 'Спокойный рынок', normal: 'Обычный рынок',
      stress: 'Паника на рынке', unknown: 'Нет данных', long: '▲ рост', short: '▼ падение', crypto: 'Крипта', stocks: 'Акции и ETF',
      0: 'Вс', 1: 'Пн', 2: 'Вт', 3: 'Ср', 4: 'Чт', 5: 'Пт', 6: 'Сб' };
    $('#expSlices').innerHTML = Object.entries(d.slices).map(([dim, groups]) => `<div class="card"><div class="card-h"><h2>${T(DIM[dim])}</h2></div>${
      groups.length ? table(['', 'Тестов', 'Средний', '95% интервал'], groups.map(g => [
        esc(dim === 'event' ? evName(g.name) : T(NAME[g.name] || g.name)), g.n,
        `<b class="${cls(g.mean)}">${pp(g.mean)}</b>${g.significant ? ' ✓' : ''}`, `<span class="small">${pp(g.lo)} … ${pp(g.hi)}</span>`]), [1, 2, 3])
        : `<div class="empty">${T('Нет данных')}</div>`}</div>`).join('');
    const pr = Object.entries(d.proven);
    $('#expProven').innerHTML = pr.length ? table(['Тип события', 'Стратегия', 'Тестов', 'Средний результат', '95% интервал'],
      pr.map(([e, s]) => [esc(evName(e)), strat(s), s.n, `<b class="pos">${pp(s.mean)}</b>`, `${pp(s.lo)} … ${pp(s.hi)}`]), [2, 3, 4])
      : `<div class="empty">${T('Пока ни одна стратегия не доказана — трейдер использует время удержания из тестов или Настройки. Это нормально: нужны десятки тестов на каждый тип событий.')}</div>`;
  }
  $('#expEvent').addEventListener('change', loadExperiments);
  $('#expHorizon').addEventListener('change', loadExperiments);

  // ------------------------------------------------------------ library
  const EVID = { strong: ['ok', 'сильные данные'], medium: ['', 'одно исследование'], weak: ['wait', 'мало данных'], opinion: ['', 'мнение'] };
  let qTimer = null;
  async function loadLibrary() {
    const q = new URLSearchParams({ q: $('#libQ').value, source: $('#libSource').value, question: $('#libQuestion').value,
      evidence: $('#libEvidence').value, read: $('#libRead').value, limit: 150 });
    const d = await api('/api/library?' + q);
    const c = d.counts;
    $('#libKpis').innerHTML = [
      kpi('Статей собрано', String(c.total), T('из {n} источников', { n: c.sources.length })),
      kpi('Разобрано ИИ', String(c.analysed), T('остальные — в очереди')),
      kpi('Про торговлю', String(Object.entries(c.by_question).filter(([k]) => k && k !== 'null' && k !== 'not_relevant').reduce((a, [, v]) => a + v, 0)), T('остальное не про рынки')),
      kpi('Обновлено', c.fetched_at ? time(c.fetched_at) : '—', T('проверка каждый час'))
    ].join('');
    $('#libFound').innerHTML = d.foundations.map(f => `<div class="rs-item"><b>${esc(LANG === 'en' ? f.en : f.ru)}</b>
      <div class="small muted">${esc(f.source)}</div><div class="small">${T('Как используется')}: ${esc(T(f.used))}</div></div>`).join('');
    const keep = (sel, opts) => { const v = $(sel).value; $(sel).innerHTML = opts; $(sel).value = v; };
    keep('#libSource', `<option value="">${T('Все источники')}</option>` + d.by_source.map(s => `<option value="${esc(s.source)}">${esc(s.source)}</option>`).join(''));
    keep('#libQuestion', `<option value="">${T('Все темы')}</option>` + Object.entries(d.questions).map(([k, v]) => `<option value="${k}">${esc(T(v))}</option>`).join(''));
    $('#libCount').textContent = T('Найдено: {n}', { n: d.total });
    $('#libList').innerHTML = d.items.length ? d.items.map(x => {
      const ev = EVID[x.evidence];
      const finding = (LANG === 'en' ? x.finding_en : x.finding_ru) || x.finding_en;
      return `<div class="rs-item"><div class="small muted">${esc(x.source)} · ${time(x.published_at)}${ev ? ` · <span class="tag ${ev[0]}">${T(ev[1])}</span>` : ''}${x.question ? ` · ${esc(T(d.questions[x.question] || x.question))}` : ` · <span class="tag">${T(x.failed ? 'не удалось разобрать' : 'ждёт разбора')}</span>`}</div>
        ${finding ? `<div><b>${esc(finding)}</b></div>` : ''}
        <a class="small" href="${safeUrl(x.url)}" target="_blank" rel="noopener noreferrer">${esc(x.title)}</a></div>`;
    }).join('') : `<div class="empty">${T('Ничего не найдено.')}</div>`;
    $('#libSources').innerHTML = table(['Источник', 'Статей', 'Разобрано', 'Про торговлю', 'Последняя'],
      d.by_source.map(s => [esc(s.source), s.articles, s.read, s.relevant, time(s.latest)]), [1, 2, 3]);
  }
  ['#libSource', '#libQuestion', '#libEvidence', '#libRead'].forEach(s => $(s).addEventListener('change', loadLibrary));
  $('#libQ').addEventListener('input', () => { clearTimeout(qTimer); qTimer = setTimeout(loadLibrary, 300); });

  // ------------------------------------------------------------ learning journal
  const KIND = { rule: ['wait', 'Правило'], strategy: ['ok', 'Стратегия'], milestone: ['', 'Этап'] };
  async function loadLog() {
    const list = await api('/api/learnlog');
    $('#learnLog').innerHTML = list.length ? table(['Когда', 'Что', 'Подробно'], list.map(x => [time(x.at),
      `<span class="tag ${(KIND[x.kind] || [''])[0]}">${T((KIND[x.kind] || ['', x.kind])[1])}</span>`, esc(x.text)])) :
      `<div class="empty">${T('Записей пока нет. Приложение проверяет, что изменилось, каждые 10 минут: отключённые и включённые правила, принятые стратегии, этапы обучения.')}</div>`;
  }

  window.LabTab = { load, show };
  // app.js draws the Summary when the tab opens; the other parts load here
  document.querySelector('nav').addEventListener('click', e => { if (e.target.dataset && e.target.dataset.tab === 'learning') setTimeout(load, 0); });
  setPart(part);
  if (typeof tab !== 'undefined' && tab === 'learning') load();
})();
