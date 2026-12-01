'use strict';
// Quick search and commands (⌘K / Ctrl+K, or "/"): news, bank transactions, tickers, app sections.
// Uses helpers from app.js: $, esc, api, ago, showTab, T, LANG, openTicker; NewsFeed from news.js.
(function () {
  const TABS = { обзор: 'overview', финансы: 'finance', статистика: 'stats', рынок: 'market', новости: 'news', сделки: 'trades',
    обучение: 'learning', портфель: 'portfolio', настройки: 'settings',
    overview: 'overview', finances: 'finance', statistics: 'stats', market: 'market', news: 'news', trades: 'trades',
    learning: 'learning', portfolio: 'portfolio', settings: 'settings' };
  const TOPIC_WORDS = { мир: 'world', политика: 'politics', украина: 'ukraine', экономика: 'economy', рынки: 'markets', компании: 'business',
    технологии: 'technology', энергетика: 'energy', крипто: 'crypto', наука: 'science_health',
    world: 'world', politics: 'politics', ukraine: 'ukraine', economy: 'economy', markets: 'markets', business: 'business',
    technology: 'technology', energy: 'energy', crypto: 'crypto', science: 'science_health' };
  // [Russian command, English command, example argument, description]; both spellings always work.
  const COMMANDS = [
    ['/новости', '/news', 'текст', 'Искать только в новостях'],
    ['/операции', '/tx', 'текст', 'Искать в банковских операциях'],
    ['/тикер', '/ticker', 'AAPL', 'Открыть инструмент: график и ссылки (или $AAPL)'],
    ['/важные', '/important', '', 'Только важные новости'],
    ['/категория', '/topic', 'экономика', 'Новости одной категории'],
    ['/вкладка', '/tab', 'финансы', 'Перейти в раздел'],
    ['/язык', '/lang', 'en', 'Сменить язык (ru / en)'],
    ['/обновить', '/refresh', '', 'Собрать новости прямо сейчас']
  ];
  let items = [], sel = 0, timer = null;

  // ---------------------------------------------------------------- open / close
  function open(prefill = '') {
    $('#palette').hidden = false;
    $('#palInput').value = prefill;
    $('#palInput').focus();
    update();
  }
  function close() { $('#palette').hidden = true; }

  // ---------------------------------------------------------------- parse and run
  function parse(q) {
    const m = q.match(/^\/(\S+)\s*(.*)$/);
    if (q.startsWith('$') && q.length > 1) return { cmd: 'ticker', arg: q.slice(1).trim() };
    if (!m) return { cmd: 'search', arg: q.trim() };
    const c = m[1].toLowerCase(), arg = m[2].trim();
    const map = { новости: 'news', news: 'news', операции: 'tx', траты: 'tx', tx: 'tx', тикер: 'ticker', ticker: 'ticker',
      важные: 'important', important: 'important', категория: 'topic', topic: 'topic', вкладка: 'tab', tab: 'tab',
      язык: 'lang', lang: 'lang', обновить: 'refresh', refresh: 'refresh' };
    if (TABS[c]) return { cmd: 'tab', arg: c };
    return { cmd: map[c] || 'unknown', arg, raw: c };
  }

  async function update() {
    const q = $('#palInput').value;
    const p = parse(q);
    items = [];
    // "/" or "/name" without an argument yet: show the matching commands (except ones that need no argument)
    if (!q.trim() || (q.startsWith('/') && !q.includes(' ') && !['important', 'refresh', 'tab'].includes(p.cmd))) {
      // command list (filtered by what was typed)
      const typed = q.toLowerCase();
      items = COMMANDS.filter(([ru, en]) => !typed || ru.startsWith(typed) || en.startsWith(typed))
        .map(([ru, en, arg, desc]) => {
          const c = LANG === 'en' || (typed.length > 1 && en.startsWith(typed) && !ru.startsWith(typed)) ? en : ru;
          const a = arg ? ' ' + (arg === 'AAPL' || arg === 'en' ? arg : T(arg)) : '';
          return { kind: 'cmd', label: c + a, sub: T(desc), fill: c + ' ' };
        });
      return draw();
    }
    if (p.cmd === 'ticker' && p.arg) items.push({ kind: 'act', label: T('Открыть {t}', { t: p.arg.toUpperCase() }), run: () => { close(); openTicker(p.arg.toUpperCase()); } });
    if (p.cmd === 'important') items.push({ kind: 'act', label: T('Показать важные новости'), run: () => { close(); showTab('news'); NewsFeed.setFilter({ imp: 'high', topic: 'all' }); } });
    if (p.cmd === 'topic') {
      const t = TOPIC_WORDS[p.arg.toLowerCase()];
      Object.entries(NewsFeed.TOPIC_RU).filter(([k, ru]) => !p.arg || k === t || ru.toLowerCase().startsWith(p.arg.toLowerCase()))
        .forEach(([k, ru]) => items.push({ kind: 'act', label: T('Категория: {c}', { c: T(ru) }), run: () => { close(); showTab('news'); NewsFeed.setFilter({ topic: k, imp: 'all' }); } }));
    }
    if (p.cmd === 'tab') {
      const name = TABS[p.arg.toLowerCase()] || TABS[(p.raw || '').toLowerCase()];
      Object.entries(TABS).filter(([w, t]) => (!p.arg && !name) || t === name || w.startsWith(p.arg.toLowerCase())).filter(([w]) => /[а-я]/.test(w) === (LANG !== 'en'))
        .forEach(([w, t]) => items.push({ kind: 'act', label: T('Перейти: {w}', { w }), run: () => { close(); showTab(t); } }));
    }
    if (p.cmd === 'lang' && /^(ru|en)$/i.test(p.arg)) items.push({ kind: 'act', label: T('Сменить язык на {l}', { l: p.arg.toUpperCase() }), run: () => setLanguage(p.arg.toLowerCase()) });
    if (p.cmd === 'refresh') items.push({ kind: 'act', label: T('Собрать новости сейчас'), run: async () => { close(); await api('/api/refresh', { method: 'POST', body: '{}' }); } });
    draw();
    const scope = { search: 'all', news: 'news', tx: 'tx', ticker: 'tickers' }[p.cmd];
    if (!scope || !p.arg) return;
    clearTimeout(timer);
    timer = setTimeout(async () => {
      const r = await api('/api/search?scope=' + scope + '&q=' + encodeURIComponent(p.arg));
      if ($('#palInput').value !== q) return; // user kept typing
      (r.tickers || []).forEach(t => items.push({ kind: 'ticker', label: `${t.ticker} — ${t.name}`, run: () => { close(); openTicker(t.ticker); } }));
      (r.news || []).forEach(n => items.push({ kind: 'news', label: (LANG === 'en' ? n.summary_en : n.summary_ru) || n.title,
        sub: `${n.source} · ${ago(n.published_at)}`, imp: n.importance, run: () => { close(); showTab('news'); NewsFeed.openItem(n); } }));
      (r.transactions || []).forEach(t => items.push({ kind: 'tx', label: `${t.description} · ${t.amount} ${t.currency}`,
        sub: `${new Date(t.time * 1000).toLocaleDateString(LOCALE)} · ${T(t.category || '')} · ${t.account || ''}`,
        run: () => { close(); showTab('finance'); FinanceTab.showSub('tx'); setTimeout(() => { $('#txSearch').value = t.description; $('#txSearch').dispatchEvent(new Event('input')); }, 300); } }));
      if (!items.length) items.push({ kind: 'none', label: T('Ничего не найдено') });
      draw();
    }, 200);
  }

  const KIND = { cmd: 'Команды', act: 'Действие', news: 'Новости', tx: 'Операции', ticker: 'Тикеры', none: '' };
  function draw() {
    sel = Math.min(sel, Math.max(0, items.length - 1));
    let last = '';
    $('#palList').innerHTML = items.map((it, i) => {
      const head = KIND[it.kind] !== last && KIND[it.kind] ? `<div class="pal-h">${T(KIND[it.kind])}</div>` : '';
      last = KIND[it.kind];
      const dot = it.imp >= 4 ? '<span class="pal-dot high"></span>' : it.imp === 3 ? '<span class="pal-dot mid"></span>' : '';
      return `${head}<div class="pal-item ${i === sel ? 'sel' : ''}" data-i="${i}">${dot}<div><div>${esc(it.label)}</div>${it.sub ? `<div class="muted small">${esc(it.sub)}</div>` : ''}</div></div>`;
    }).join('');
  }

  function choose(i) {
    const it = items[i];
    if (!it) return;
    if (it.fill) { $('#palInput').value = it.fill; $('#palInput').focus(); return update(); }
    if (it.run) it.run();
  }

  // ---------------------------------------------------------------- events
  document.addEventListener('keydown', e => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); return $('#palette').hidden ? open() : close(); }
    if (e.key === '/' && $('#palette').hidden && !/INPUT|TEXTAREA|SELECT/.test(document.activeElement.tagName)) { e.preventDefault(); return open('/'); }
    if ($('#palette').hidden) return;
    if (e.key === 'Escape') close();
    else if (e.key === 'ArrowDown') { e.preventDefault(); sel = Math.min(items.length - 1, sel + 1); draw(); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); sel = Math.max(0, sel - 1); draw(); }
    else if (e.key === 'Enter') { e.preventDefault(); choose(sel); }
  });
  $('#palInput').addEventListener('input', () => { sel = 0; update(); });
  $('#palList').addEventListener('click', e => { const el = e.target.closest('[data-i]'); if (el) choose(+el.dataset.i); });
  $('#palette').addEventListener('click', e => { if (e.target.id === 'palette') close(); });
  $('#searchBtn').addEventListener('click', () => open());

  window.Palette = { open };
})();
