'use strict';
// News feed: every event in a short 2-sentence version, by topic and importance; click to read the full article.
// Uses helpers from app.js: $, esc, api, ago, time, tk, STATUS_TAG, T.
(function () {
  const TOPIC_RU = {
    world: 'Мир', politics: 'Политика', ukraine: 'Украина', economy: 'Экономика', markets: 'Рынки', business: 'Компании',
    technology: 'Технологии', energy: 'Энергетика', crypto: 'Крипто', science_health: 'Наука и здоровье', other: 'Другое'
  };
  const IMP_RU = { high: 'Важно', mid: 'Средне', low: 'Обычно' };
  const PAGE = 60;
  let data = null, topic = 'all', imp = 'all', shown = PAGE, fl = 'tr';
  try { fl = localStorage.getItem('newslab-feed-lang') || 'tr'; } catch {}
  const UK_SOURCES = ['Укрінформ', 'Українська правда', 'Економічна правда'];
  const srcLang = n => UK_SOURCES.includes(n.source) ? 'uk' : 'en';
  try { topic = localStorage.getItem('newslab-feed-topic') || 'all'; imp = localStorage.getItem('newslab-feed-imp') || 'all'; } catch {}

  // ---------------------------------------------------------------- data shaping
  const storyTopic = s => s.topic || (s.items[0] && ((s.items[0].analysis || {}).topic || s.items[0].topic)) || 'other';
  const storyImportance = s => s.importance || Math.max(1, ...s.items.map(n => (n.analysis || {}).importance || 1));
  const level = s => { const i = storyImportance(s); return i >= 4 ? 'high' : i === 3 ? 'mid' : 'low'; };
  // Original: as published. Translated: in the language of the RU/EN switch (AI summary), falling back
  // to the original when there is no translation yet (e.g. analysed by rules while the AI was busy).
  const original = s => s.summary_orig || (s.items[0] && s.items[0].title) || s.headline || s.description;
  const translated = s => {
    // AI summary first; until it is ready, the headline translated by Apple's translator
    if (LANG === 'en') return s.summary_en || s.title_en || (s.items[0] && srcLang(s.items[0]) === 'en' ? original(s) : null);
    const ai = s.summary_ru || ((s.items.find(n => n.analysis && n.analysis.engine && n.analysis.engine !== 'rules') || {}).analysis || {}).summary_ru;
    return ai && /[А-Яа-яЁё]/.test(ai) ? ai : (s.title_ru || null);
  };
  const summary = s => (fl === 'tr' && translated(s)) || original(s);
  const untranslated = s => fl === 'tr' && !translated(s);
  const latest = s => s.items.reduce((m, n) => n.published_at > m ? n.published_at : m, s.first_seen || '');

  function stories() {
    if (!data) return [];
    const q = ($('#feedSearch').value || '').trim().toLowerCase();
    return data.stories
      .filter(s => s.items && s.items.length)
      .filter(s => topic === 'all' || storyTopic(s) === topic)
      .filter(s => imp === 'all' || level(s) === imp)
      .filter(s => !q || (summary(s) + ' ' + s.items.map(n => n.title + ' ' + n.source).join(' ')).toLowerCase().includes(q))
      .sort((a, b) => latest(b).localeCompare(latest(a)));
  }

  // ---------------------------------------------------------------- render
  function render(d) {
    if (d) data = d;
    if (!data) return;
    // topic chips with counts (for the chosen importance)
    const base = data.stories.filter(s => s.items && s.items.length && (imp === 'all' || level(s) === imp));
    const counts = {};
    base.forEach(s => { const t = storyTopic(s); counts[t] = (counts[t] || 0) + 1; });
    const order = Object.keys(TOPIC_RU).filter(t => counts[t]);
    $('#feedTopics').innerHTML = [`<button class="chip ${topic === 'all' ? 'active' : ''}" data-topic="all">${T('Все')}<span class="n">${base.length}</span></button>`]
      .concat(order.map(t => `<button class="chip ${topic === t ? 'active' : ''}" data-topic="${t}">${T(TOPIC_RU[t])}<span class="n">${counts[t]}</span></button>`)).join('');
    document.querySelectorAll('#feedImp button').forEach(b => b.classList.toggle('active', b.dataset.imp === imp));
    document.querySelectorAll('#feedLang button').forEach(b => b.classList.toggle('active', b.dataset.fl === fl));

    const list = stories();
    $('#feedMeta').textContent = T('{n} событий из {s} источников · ожидают анализа: {p}', { n: list.length, s: Object.keys(data.feeds || {}).length, p: data.pending });
    $('#feed').innerHTML = list.length ? list.slice(0, shown).map(card).join('') : `<div class="empty">${T('Нет новостей под этот фильтр.')}</div>`;
    $('#feedMore').hidden = list.length <= shown;
    askTranslation(list.slice(0, shown));
  }

  // Cards on screen without a translation go to the front of the AI queue.
  const requested = new Set();
  function askTranslation(visible) {
    if (fl !== 'tr') return;
    const ids = visible.filter(untranslated).map(s => s.items[0].id).filter(id => !requested.has(id)).slice(0, 40);
    if (!ids.length) return;
    ids.forEach(id => requested.add(id));
    api('/api/translate', { method: 'POST', body: JSON.stringify({ ids }) }).catch(() => ids.forEach(id => requested.delete(id)));
    // show "translating…" right away
    document.querySelectorAll('.ncard').forEach(c => {
      const s = data.stories.find(x => x.key === c.dataset.story);
      const tag = c.querySelector('.orig-tag');
      if (s && tag && requested.has(s.items[0].id)) tag.textContent = T('переводится…');
    });
  }

  function card(s) {
    const lv = level(s), first = s.items[0];
    const others = s.items.length - 1;
    const st = { verified_official: ['ok', '✓ ' + T('официально')], corroborated: ['ok', '✓ ' + T('подтверждено')], single_source: ['wait', '⏳ ' + T('один источник')], rejected: ['bad', T('мнение / слух')] }[s.status] || ['', ''];
    const sig = (s.signals || []).slice(0, 3).map(g => `<span class="tag ${g.direction}">${esc(g.ticker)} ${g.direction === 'long' ? '▲' : '▼'}</span>`).join('');
    return `<button class="ncard ${lv}" data-story="${esc(s.key)}">
      <div class="top"><span class="imp">${T(IMP_RU[lv])}</span>·<span>${esc(T(TOPIC_RU[storyTopic(s)] || 'Другое'))}</span>·<span>${ago(latest(s))}</span>${untranslated(s) ? ` · <span class="orig-tag">${requested.has(s.items[0].id) ? T('переводится…') : T('оригинал')}</span>` : ''}</div>
      <div class="sum" lang="${fl === 'orig' || untranslated(s) ? srcLang(first) : LANG}">${esc(summary(s))}</div>
      <div class="src"><b>${esc(first.source)}</b>${others > 0 ? ` <span>+${others}</span>` : ''}${st[1] ? ` · <span class="${st[0]}">${st[1]}</span>` : ''} ${sig}</div>
    </button>`;
  }

  // ---------------------------------------------------------------- reader
  let current = null;
  async function openStory(key, idx = 0) {
    const s = data && data.stories.find(x => x.key === key);
    if (s) return openStoryObj(s, idx);
  }
  async function openStoryObj(s, idx = 0) {
    current = { s, idx };
    const n = s.items[idx];
    $('#reader').hidden = false;
    document.body.style.overflow = 'hidden';
    $('#rdMeta').innerHTML = `${esc(n.source)} · ${time(n.published_at)}`;
    $('#rdBody').innerHTML = header(s, idx) + `<div class="empty">${T('Загружаю статью…')}</div>`;
    let a;
    try { a = await api('/api/article?id=' + encodeURIComponent(n.id)); } catch (e) { a = { paragraphs: [], limited: true, error: e.message, url: n.url }; }
    if (!current || current.s !== s || current.idx !== idx) return; // user switched meanwhile
    const body = a.limited
      ? `<p class="muted">${T('Полный текст недоступен в приложении (платная подписка или защита сайта). Откройте оригинал, чтобы прочитать статью целиком.')}</p>`
      : (a.image ? `<img class="rd-img" src="${esc(a.image)}" alt="" loading="lazy" referrerpolicy="no-referrer">` : '') +
        a.paragraphs.map(p => `<p class="rd-p">${esc(p)}</p>`).join('');
    $('#rdBody').innerHTML = header(s, idx, a.title) + body +
      `<div class="rd-actions"><a class="btn primary" href="${safeUrl(n.url)}" target="_blank" rel="noopener">${T('Открыть оригинал ↗')}</a>
       <button class="btn" id="rdClose2">${T('Закрыть')}</button></div>`;
  }

  function header(s, idx, title) {
    const n = s.items[idx], a = n.analysis || {};
    const notes = s.items.map(x => x.analysis && x.analysis.credibility_notes_ru).filter(Boolean)[0];
    return `<h1>${esc(title || n.title)}</h1>
      <div class="rd-sum">${esc(summary(s))}
        <div class="muted small" style="margin-top:6px">${esc(T(s.status_ru || ''))}${a.credibility != null ? ' · ' + T('достоверность {c}%', { c: Math.round(a.credibility * 100) }) : ''}${notes ? ' · ⚠ ' + esc(notes) : ''}</div>
        ${(s.signals || []).length ? `<div class="sig" style="margin-top:8px">${s.signals.map(g => `<span class="tag ${g.direction}">${tk(g.ticker)} ${g.direction === 'long' ? '▲' : '▼'} ${Math.round(g.confidence * 100)}%</span>`).join('')}</div>` : ''}
      </div>
      ${s.items.length > 1 ? `<div class="rd-srcs">${s.items.map((x, i) => `<button data-src="${i}" class="${i === idx ? 'active' : ''}">${esc(x.source)}</button>`).join('')}</div>` : ''}`;
  }

  function closeReader() {
    $('#reader').hidden = true;
    document.body.style.overflow = '';
    current = null;
  }

  // ---------------------------------------------------------------- events
  $('#newsNav').addEventListener('click', e => {
    const v = e.target.dataset.nsub; if (!v) return;
    document.querySelectorAll('#newsNav [data-nsub]').forEach(b => b.classList.toggle('active', b.dataset.nsub === v));
    document.querySelectorAll('#tab-news .nsub').forEach(x => { x.hidden = x.id !== 'nsub-' + v; });
    $('#feedSearch').hidden = v !== 'feed';
    $('#feedLang').hidden = v !== 'feed';
  });
  $('#feedTopics').addEventListener('click', e => {
    const b = e.target.closest('[data-topic]'); if (!b) return;
    topic = b.dataset.topic; shown = PAGE;
    try { localStorage.setItem('newslab-feed-topic', topic); } catch {}
    render();
  });
  $('#feedImp').addEventListener('click', e => {
    const v = e.target.dataset.imp; if (!v) return;
    imp = v; shown = PAGE;
    try { localStorage.setItem('newslab-feed-imp', imp); } catch {}
    render();
  });
  $('#feedSearch').addEventListener('input', () => { shown = PAGE; render(); });
  $('#feedLang').addEventListener('click', e => {
    const v = e.target.dataset.fl; if (!v) return;
    fl = v;
    try { localStorage.setItem('newslab-feed-lang', fl); } catch {}
    render();
  });
  $('#feedMore').addEventListener('click', () => { shown += PAGE; render(); });
  $('#feed').addEventListener('click', e => { const c = e.target.closest('[data-story]'); if (c && !e.target.closest('a.tk')) openStory(c.dataset.story); });
  $('#reader').addEventListener('click', e => {
    if (e.target.id === 'reader' || e.target.id === 'rdClose' || e.target.id === 'rdClose2') return closeReader();
    const i = e.target.dataset.src;
    if (i != null && current) openStoryObj(current.s, +i);
  });
  document.addEventListener('keydown', e => { if (e.key === 'Escape' && !$('#reader').hidden) closeReader(); });

  // Open any news item (e.g. from search), even if its event is not among the loaded ones.
  function openItem(n) {
    const loaded = data && n.story && data.stories.find(x => x.key === n.story);
    if (loaded) return openStoryObj(loaded, Math.max(0, loaded.items.findIndex(x => x.id === n.id)));
    openStoryObj({ key: n.story || n.id, items: [{ id: n.id, source: n.source, title: n.title, url: n.url, published_at: n.published_at, analysis: null }],
      summary_ru: n.summary_ru, summary_en: n.summary_en, summary_orig: n.title, status: n.status, topic: n.topic, importance: n.importance, signals: [] });
  }
  function setFilter(f) {
    if (f.topic) topic = f.topic;
    if (f.imp) imp = f.imp;
    shown = PAGE;
    render();
  }

  window.NewsFeed = { render, openItem, setFilter, TOPIC_RU };
})();
