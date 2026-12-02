'use strict';
// Settings → "Access from the phone": password, home-network HTTPS on/off, devices. Works only on the Mac itself.
(function () {
  const $ = s => document.querySelector(s);
  if (!$('#accessCard')) return;
  const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const call = async (path, body) => {
    const r = await fetch(path, body ? { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {});
    const j = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(j.error || T('Ошибка запроса'));
    return j;
  };
  const msg = t => { $('#acMsg').textContent = t; };
  let st = null;

  async function load() {
    try { st = await call('/api/auth/status'); } catch (e) { $('#accessCard').hidden = true; return; } // opened from the phone: nothing to manage there
    $('#acState').textContent = !st.password_set ? T('пароль не задан') : st.running ? T('включён') : T('выключен');
    $('#acToggle').textContent = st.running ? T('Выключить доступ из домашней сети') : T('Включить доступ из домашней сети');
    $('#acToggle').disabled = !st.password_set && !st.running;
    $('#acRevoke').disabled = false; // also lifts login lockouts, useful even with no devices
    $('#acInfo').innerHTML = (st.running ? `
      <div><b>${T('Адрес для телефона')}:</b> ${st.urls.map(u => `<code>${esc(u)}</code>`).join(' · ')}</div>
      <div class="muted" style="margin-top:6px">${T('При первом входе браузер телефона предупредит, что сертификат не проверен: он создан этим Mac, а не внешней службой. Сверьте отпечаток с тем, что покажет телефон (подробности сертификата), и продолжите.')}</div>
      <div class="muted" style="margin-top:4px">${T('Отпечаток сертификата сервера (SHA-256)')}: <code style="word-break:break-all">${esc(st.fingerprint || '—')}</code></div>
      <div class="muted" style="margin-top:6px">${T('Чтобы предупреждения не было: откройте на телефоне {u}, установите профиль (iPhone: Настройки → Профиль загружен → Установить), затем включите доверие: Основные → Об этом устройстве → Доверие сертификатам → W1ssLock root.', { u: `<code>${esc(st.urls[0].replace('/trade', '/w1sslock-ca.crt'))}</code>` })}</div>
      <div class="muted" style="margin-top:4px">${T('Отпечаток корневого сертификата (SHA-256)')}: <code style="word-break:break-all">${esc(st.ca_fingerprint || '—')}</code></div>
      <div class="muted" style="margin-top:4px">${T('Если macOS спросит, разрешить ли входящие подключения для W1ssLock, — разрешите. В рабочих и гостевых сетях устройства часто изолированы друг от друга, тогда доступ работает только дома.')}</div>`
      : st.error ? `<div class="neg">${esc(st.error)}</div>` : '') +
      (st.root_constrained ? '' : `<div class="neg" style="margin-top:8px">${T('Корневой сертификат создан старой версией и не ограничен домашней сетью. Создайте новый и установите его на телефоне заново.')}</div>
      <button id="acNewRoot" class="btn" style="margin-top:6px">${T('Создать новый корневой сертификат')}</button>`) +
      `<div style="margin-top:8px"><b>${T('Устройства с входом')}:</b> ${st.sessions.length ? st.sessions.map(s => `${esc(s.ip)} · ${esc((s.agent || '').replace(/\(.*?\)/g, '').slice(0, 40))} · ${new Date(s.last).toLocaleString(LOCALE)}`).join('<br>') : T('нет')}</div>`;
  }

  $('#acSetPw').onclick = async () => {
    try {
      await call('/api/auth/password', { password: $('#acPw').value, confirm: $('#acPw2').value });
      $('#acPw').value = ''; $('#acPw2').value = '';
      msg(T('Пароль сохранён. На всех устройствах нужно будет войти заново.'));
      load();
    } catch (e) { msg(e.message); }
  };
  $('#acToggle').onclick = async () => {
    try { await call('/api/auth/lan', { enable: !st.running }); msg(''); load(); } catch (e) { msg(e.message); }
  };
  $('#acRevoke').onclick = async () => {
    try { await call('/api/auth/revoke', {}); msg(T('Все устройства вышли, блокировки входа сняты')); load(); } catch (e) { msg(e.message); }
  };
  // the button is drawn by load(), so listen on the card
  $('#accessCard').addEventListener('click', async e => {
    if (e.target.id !== 'acNewRoot' || !confirm(T('Создать новый корневой сертификат? Старый перестанет работать, на телефоне нужно будет установить новый.'))) return;
    try { await call('/api/auth/new-root', { confirm: 'NEW' }); msg(T('Новый сертификат создан. Установите его на телефоне заново.')); load(); } catch (err) { msg(err.message); }
  });
  document.querySelector('nav').addEventListener('click', e => { if (e.target.dataset && e.target.dataset.tab === 'settings') load(); });
  load();
})();
