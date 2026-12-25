/* Daily Books · 后台单页（Hash 路由：#zlib / #mail / #llm / #settings） */
(function () {
  'use strict';

  const DB = window.DB;
  if (!DB) return;

  const { $, $$, api, esc, toast, fmtNum, fmtTime, applyTheme } = DB;

  const SOURCE_LABELS = {
    config: '手动设置',
    eapi: '自动探测',
    mirror: '镜像站',
    seed: '内置候选',
    mail: '邮箱回信'
  };

  const state = {
    initialised: false,
    loggedIn: false,
    tab: '',
    providers: [],
    settings: {},
    magicTimer: null
  };

  /* ---------------------------------------------------------------- 小工具 */

  function adminApi(path, options) {
    return api(path, Object.assign({ quiet: true, redirectOn401: false }, options || {}));
  }

  function setText(target, text) {
    const node = typeof target === 'string' ? $(target) : target;
    if (node) node.textContent = text === null || text === undefined ? '' : String(text);
    return node;
  }

  function setResult(target, text, kind) {
    const node = typeof target === 'string' ? $(target) : target;
    if (!node) return;
    node.textContent = text || '';
    node.className = 'acct-result' + (kind ? ' is-' + kind : '');
  }

  function sessionExpired(error) {
    if (error && error.status === 401) {
      state.loggedIn = false;
      showGate('login', '登录已过期，请重新登录。');
      return true;
    }
    return false;
  }

  function quotaText(quota) {
    if (!quota || typeof quota !== 'object') return '—';
    if (quota.ok === false) return '未连接 Z-Library';
    const remaining = Number(quota.remaining);
    const limit = Number(quota.limit);
    if (!Number.isFinite(remaining) || !Number.isFinite(limit)) return '—';
    const parts = ['剩余 ' + remaining + ' / ' + limit];
    const used = Number(quota.used);
    if (Number.isFinite(used)) parts.push('已用 ' + used);
    if (quota.reset_text) parts.push(String(quota.reset_text));
    return parts.join(' · ');
  }

  /* ---------------------------------------------------------------- 登录门 */

  function showGate(mode, message) {
    const gate = $('#gate');
    const app = $('#app');
    if (gate) gate.hidden = false;
    if (app) app.hidden = true;
    const setup = mode === 'setup';
    setText('#gate-title', setup ? '设置管理密码' : '登录后台');
    setText('#gate-sub', setup
      ? '第一次使用，请先设置一个管理密码。之后每次进入后台都用它登录。'
      : '输入管理密码后即可管理 Z-Library、邮箱和大模型。');
    const setupForm = $('#setup-form');
    const loginForm = $('#login-form');
    if (setupForm) setupForm.hidden = !setup;
    if (loginForm) loginForm.hidden = setup;
    if (message) setText(setup ? '#setup-result' : '#login-result', message);
    const focusInput = setup ? $('#setup-password') : $('#login-password');
    if (focusInput) {
      try { focusInput.focus(); } catch (error) { /* 忽略 */ }
    }
  }

  function showApp() {
    const gate = $('#gate');
    const app = $('#app');
    if (gate) gate.hidden = true;
    if (app) app.hidden = false;
    route();
  }

  async function onSetup(event) {
    event.preventDefault();
    const password = $('#setup-password') ? $('#setup-password').value : '';
    const again = $('#setup-password2') ? $('#setup-password2').value : '';
    if (password.length < 6) {
      setText('#setup-result', '密码至少 6 位。');
      return;
    }
    if (password !== again) {
      setText('#setup-result', '两次输入的密码不一致。');
      return;
    }
    setText('#setup-result', '正在保存…');
    try {
      await adminApi('/api/auth/setup', { method: 'POST', body: { password: password } });
      state.initialised = true;
      state.loggedIn = true;
      const form = $('#setup-form');
      if (form) form.reset();
      toast('管理密码已设置', 'ok');
      if (afterLoginRedirect()) return;
      showApp();
    } catch (error) {
      if (error.status === 409) {
        state.initialised = true;
        showGate('login', error.message);
        return;
      }
      setText('#setup-result', error.message);
    }
  }

  async function onLogin(event) {
    event.preventDefault();
    const password = $('#login-password') ? $('#login-password').value : '';
    if (!password) {
      setText('#login-result', '请输入管理密码。');
      return;
    }
    setText('#login-result', '正在登录…');
    try {
      await adminApi('/api/auth/login', { method: 'POST', body: { password: password } });
      state.loggedIn = true;
      const form = $('#login-form');
      if (form) form.reset();
      toast('已登录', 'ok');
      if (afterLoginRedirect()) return;
      showApp();
    } catch (error) {
      setText('#login-result', error.message);
    }
  }

  function afterLoginRedirect() {
    let next = '';
    try {
      next = new URLSearchParams(location.search).get('next') || '';
    } catch (error) {
      next = '';
    }
    if (next && next.charAt(0) === '/' && next.indexOf('//') !== 0 && next.indexOf('/admin') !== 0) {
      location.href = next;
      return true;
    }
    return false;
  }

  async function onLogout() {
    if (!window.confirm('确定退出后台吗？')) return;
    try {
      await adminApi('/api/auth/logout', { method: 'POST' });
    } catch (error) {
      /* 退出失败也回到登录框 */
    }
    state.loggedIn = false;
    showGate('login', '已退出登录。');
  }

  /* ---------------------------------------------------------------- 路由 */

  function route() {
    const hash = (location.hash || '').replace(/^#/, '');
    const tab = ['zlib', 'mail', 'llm', 'settings'].indexOf(hash) >= 0 ? hash : 'zlib';
    state.tab = tab;

    $$('.tab').forEach(link => {
      const on = link.getAttribute('data-tab') === tab;
      link.classList.toggle('is-active', on);
      if (on) link.setAttribute('aria-current', 'page');
      else link.removeAttribute('aria-current');
    });
    $$('.panel').forEach(panel => {
      panel.hidden = panel.id !== 'panel-' + tab;
    });

    if (tab === 'zlib') loadZlib();
    else if (tab === 'mail') loadMail();
    else if (tab === 'llm') loadLlm();
    else if (tab === 'settings') loadSettings();
  }

  /* ---------------------------------------------------------------- Z-Library */

  function renderAddress(value) {
    const node = $('#zlib-address');
    if (!node) return;
    if (value && /^https?:\/\//i.test(String(value))) {
      node.innerHTML = '<a href="' + esc(value) + '" target="_blank" rel="noopener">' + esc(value) + '</a>';
    } else {
      node.textContent = value || '未获取到入口地址';
    }
  }

  async function loadZlib() {
    const badge = $('#zlib-badge');
    if (badge) {
      badge.textContent = '读取中…';
      badge.className = 'badge';
    }
    let configured = false;
    try {
      const data = await adminApi('/api/zlib/status');
      configured = !!data.configured;
      if (badge) {
        badge.textContent = configured ? '已连接' : '未连接';
        badge.className = 'badge ' + (configured ? 'badge-ok' : 'badge-muted');
      }
      setText('#zlib-email', data.email || '未填写');
      renderAddress(data.address);
      setText('#zlib-source', SOURCE_LABELS[data.address_source] || data.address_source || '未知');
      setText('#zlib-quota', quotaText(data.quota));
    } catch (error) {
      if (sessionExpired(error)) return;
      if (badge) {
        badge.textContent = '读取失败';
        badge.className = 'badge badge-muted';
      }
      toast('Z-Library 状态读取失败：' + error.message, 'error');
    }

    // 书库统计先渲染：它很快，不该被后面的额度请求挡住。
    try {
      const stats = await adminApi('/api/catalog/stats');
      setText('#catalog-total', fmtNum(stats.total) + ' 本');
      setText('#catalog-last', '最近导入：' + (stats.last_import_at ? fmtTime(stats.last_import_at) : '还没有导入'));
    } catch (error) {
      setText('#catalog-total', '—');
      setText('#catalog-last', '最近导入：—');
    }

    // 额度最后刷新：后端默认走缓存（秒回），只有缓存为空时才会真读一次。
    if (configured) {
      try {
        const quota = await adminApi('/api/zlib/quota');
        setText('#zlib-quota', quotaText(quota));
      } catch (error) {
        /* 状态里的额度可能是缓存，读不到就保留 */
      }
    }
  }

  async function onZlibLogin(event) {
    event.preventDefault();
    const email = $('#zlib-email-input') ? $('#zlib-email-input').value.trim() : '';
    const password = $('#zlib-password-input') ? $('#zlib-password-input').value : '';
    const button = $('#zlib-submit');
    if (!email || !password) {
      setText('#zlib-form-result', '请填写邮箱和密码。');
      return;
    }
    if (button) {
      button.disabled = true;
      button.textContent = '正在登录…';
    }
    setText('#zlib-form-result', '正在验证账号，可能需要十几秒…');
    try {
      const data = await adminApi('/api/zlib/login', { method: 'POST', body: { email: email, password: password } });
      const input = $('#zlib-password-input');
      if (input) input.value = '';
      setText('#zlib-form-result', '登录成功' + (data.address ? '，入口地址已更新。' : '。'));
      toast('Z-Library 已登录', 'ok');
      await loadZlib();
    } catch (error) {
      if (!sessionExpired(error)) setText('#zlib-form-result', '登录失败：' + error.message);
    } finally {
      if (button) {
        button.disabled = false;
        button.textContent = '登录并验证';
      }
    }
  }

  async function onRefreshAddress() {
    const button = $('#zlib-refresh');
    if (button) {
      button.disabled = true;
      button.textContent = '正在刷新…';
    }
    const select = $('#zlib-refresh-method');
    const method = select && select.value ? select.value : 'auto';
    setText('#zlib-refresh-result', '正在尝试发现可用入口（' + method + '），最多需要几十秒。');
    try {
      const data = await adminApi('/api/zlib/address/refresh', { method: 'POST', body: { method: method } });
      const candidates = Array.isArray(data.candidates) ? data.candidates.length : 0;
      setText('#zlib-refresh-result', '已更新入口：' + (data.address || '（空）') +
        (candidates ? '；候选 ' + candidates + ' 个。' : '。'));
      toast('入口地址已更新', 'ok');
      await loadZlib();
    } catch (error) {
      if (!sessionExpired(error)) setText('#zlib-refresh-result', '刷新失败：' + error.message);
    } finally {
      if (button) {
        button.disabled = false;
        button.textContent = '刷新入口地址';
      }
    }
  }

  async function onZlibLogout() {
    if (!window.confirm('确定要清除已保存的 Z-Library 账号吗？')) return;
    const button = $('#zlib-logout');
    if (button) button.disabled = true;
    try {
      await adminApi('/api/zlib/login', { method: 'DELETE' });
      toast('已退出 Z-Library', 'ok');
      await loadZlib();
    } catch (error) {
      if (!sessionExpired(error)) toast('退出失败：' + error.message, 'error');
    } finally {
      if (button) button.disabled = false;
    }
  }

  async function onCatalogUpload() {
    const input = $('#catalog-file');
    const button = $('#catalog-upload');
    const file = input && input.files && input.files[0];
    if (!file) {
      setText('#catalog-upload-result', '先选择一个 Z-Library 快照 JSON 文件。');
      return;
    }
    const form = new FormData();
    form.append('file', file);
    if (button) {
      button.disabled = true;
      button.textContent = '正在导入…';
    }
    setText('#catalog-upload-result', '正在导入「' + file.name + '」，书多时需要等一会儿…');
    try {
      const data = await adminApi('/api/catalog/import/upload', { method: 'POST', formData: form });
      setText('#catalog-upload-result', '导入完成：新增 ' + (data.imported || 0) + ' 本，跳过 ' + (data.skipped || 0) + ' 本。');
      toast('线上书库已导入', 'ok');
      if (input) input.value = '';
      await loadZlib();
    } catch (error) {
      if (!sessionExpired(error)) setText('#catalog-upload-result', '导入失败：' + error.message);
    } finally {
      if (button) {
        button.disabled = false;
        button.textContent = '导入线上书库';
      }
    }
  }

  /* ---------------------------------------------------------------- 邮箱 */

  function mailRow(account) {
    const id = Number(account.id);
    const port = (value, fallback) => (value === null || value === undefined ? fallback : String(value));
    return '<div class="acct">' +
      '<div class="acct-main">' +
      '<div class="acct-title">' + esc(account.name || account.email || '邮箱账号') +
      (account.has_password ? '' : ' <span class="badge badge-muted">未保存密码</span>') + '</div>' +
      '<div class="acct-sub">' + esc(account.email || '') + '</div>' +
      '<div class="acct-facts">SMTP ' + esc(account.smtp_host || '—') + ':' + esc(port(account.smtp_port, '—')) +
      ' · IMAP ' + esc(account.imap_host || '—') + ':' + esc(port(account.imap_port, '—')) + '</div>' +
      '</div>' +
      '<div class="acct-actions">' +
      '<button class="btn btn-sm" type="button" data-action="test" data-id="' + esc(String(id)) + '">测试连接</button>' +
      '<button class="btn btn-sm" type="button" data-action="magic" data-id="' + esc(String(id)) + '">获取 Z-Library 入口</button>' +
      '<button class="btn btn-sm btn-danger-ghost" type="button" data-action="delete" data-id="' + esc(String(id)) + '">删除</button>' +
      '</div>' +
      '<p class="acct-result" id="mail-result-' + esc(String(id)) + '"></p>' +
      '</div>';
  }

  async function loadMail() {
    const host = $('#mail-list');
    if (!host) return;
    try {
      const accounts = await adminApi('/api/mail/accounts');
      if (!Array.isArray(accounts) || !accounts.length) {
        host.innerHTML = '<p class="hint">还没有邮箱账号。添加后可以用它给 Z-Library 发 Magic Email 并收取回信。</p>';
        return;
      }
      host.innerHTML = accounts.map(mailRow).join('');
    } catch (error) {
      if (sessionExpired(error)) return;
      host.innerHTML = '<p class="hint">账号读取失败：' + esc(error.message) + '</p>';
    }
  }

  function toggleMailForm(show) {
    const form = $('#mail-form');
    if (!form) return;
    form.hidden = !show;
    if (show) {
      const first = $('#mail-name');
      if (first) {
        try { first.focus(); } catch (error) { /* 忽略 */ }
      }
    }
  }

  async function onMailAdd(event) {
    event.preventDefault();
    const payload = {
      name: ($('#mail-name') || {}).value ? $('#mail-name').value.trim() : '',
      email: ($('#mail-email') || {}).value ? $('#mail-email').value.trim() : '',
      smtp_host: ($('#mail-smtp-host') || {}).value ? $('#mail-smtp-host').value.trim() : '',
      smtp_port: Number(($('#mail-smtp-port') || {}).value) || 465,
      imap_host: ($('#mail-imap-host') || {}).value ? $('#mail-imap-host').value.trim() : '',
      imap_port: Number(($('#mail-imap-port') || {}).value) || 993,
      password: ($('#mail-password') || {}).value || '',
      use_ssl: $('#mail-ssl') ? $('#mail-ssl').checked : true
    };
    if (!payload.name || !payload.email || !payload.smtp_host || !payload.imap_host) {
      setText('#mail-form-result', '名称、邮箱、SMTP / IMAP 服务器都要填写。');
      return;
    }
    setText('#mail-form-result', '正在保存…');
    try {
      await adminApi('/api/mail/accounts', { method: 'POST', body: payload });
      const form = $('#mail-form');
      if (form) form.reset();
      const ssl = $('#mail-ssl');
      if (ssl) ssl.checked = true;
      const smtpPort = $('#mail-smtp-port');
      if (smtpPort) smtpPort.value = '465';
      const imapPort = $('#mail-imap-port');
      if (imapPort) imapPort.value = '993';
      toggleMailForm(false);
      toast('邮箱账号已保存', 'ok');
      await loadMail();
    } catch (error) {
      if (!sessionExpired(error)) setText('#mail-form-result', '保存失败：' + error.message);
    }
  }

  function magicProgress(seconds) {
    const box = $('#magic-progress');
    if (!box) return;
    if (seconds < 0) {
      box.hidden = true;
      const bar = $('#magic-bar');
      if (bar) bar.style.width = '0%';
      setText('#magic-time', '0 / 180 秒');
      return;
    }
    box.hidden = false;
    const capped = Math.min(seconds, 180);
    const bar = $('#magic-bar');
    if (bar) bar.style.width = Math.round((capped / 180) * 100) + '%';
    setText('#magic-time', capped + ' / 180 秒');
  }

  async function testMail(id, button) {
    const output = 'mail-result-' + id;
    if (button) {
      button.disabled = true;
      button.textContent = '测试中…';
    }
    setResult(output, '正在测试 SMTP 和 IMAP…');
    try {
      const data = await adminApi('/api/mail/test', { method: 'POST', body: { id: Number(id) } });
      const parts = [data.smtp ? 'SMTP 正常' : 'SMTP 不通', data.imap ? 'IMAP 正常' : 'IMAP 不通'];
      if (data.error) parts.push('说明：' + data.error);
      setResult(output, parts.join(' · ') + '。', data.ok ? 'ok' : 'warn');
    } catch (error) {
      if (!sessionExpired(error)) {
        const extra = error && error.data ? error.data : null;
        if (extra && (typeof extra.smtp === 'boolean' || typeof extra.imap === 'boolean')) {
          const parts = [extra.smtp ? 'SMTP 正常' : 'SMTP 不通', extra.imap ? 'IMAP 正常' : 'IMAP 不通'];
          setResult(output, parts.join(' · ') + '。' + (error.message ? ' ' + error.message : ''), 'warn');
        } else {
          setResult(output, '测试失败：' + error.message, 'warn');
        }
      }
    } finally {
      if (button) {
        button.disabled = false;
        button.textContent = '测试连接';
      }
    }
  }

  async function magicMail(id, button) {
    const output = 'mail-result-' + id;
    const startedAt = Date.now();
    if (button) {
      button.disabled = true;
      button.textContent = '等待回信…';
    }
    if (state.magicTimer) clearInterval(state.magicTimer);
    magicProgress(0);
    setResult(output, '已发出 Magic Email，正在等待 Z-Library 回信（最多 3 分钟）。');
    state.magicTimer = setInterval(() => {
      const seconds = Math.round((Date.now() - startedAt) / 1000);
      magicProgress(seconds);
      setResult(output, '正在等待回信：已等待 ' + seconds + ' 秒，最多 3 分钟。请保持页面打开。');
    }, 1000);

    try {
      const data = await adminApi('/api/mail/magic', {
        method: 'POST',
        body: { id: Number(id), wait_seconds: 180 },
        timeout: 240000
      });
      const used = typeof data.elapsed === 'number' ? '（用时 ' + Math.round(data.elapsed) + ' 秒）' : '';
      setResult(output, '收到入口地址：' + (data.address || '（空）') + used + '。', 'ok');
      toast('已获取 Z-Library 入口', 'ok');
      await loadZlib();
    } catch (error) {
      if (sessionExpired(error)) return;
      if (error.status === 504) {
        setResult(output, '等了三分钟还没收到回信。Z-Library 的回信有时会慢一些，可以过一会儿再点一次，或者先点「刷新入口地址」。', 'warn');
      } else {
        setResult(output, '获取入口失败：' + error.message, 'warn');
      }
    } finally {
      if (state.magicTimer) {
        clearInterval(state.magicTimer);
        state.magicTimer = null;
      }
      magicProgress(-1);
      if (button) {
        button.disabled = false;
        button.textContent = '获取 Z-Library 入口';
      }
    }
  }

  async function deleteMail(id) {
    if (!window.confirm('确定删除这个邮箱账号吗？')) return;
    try {
      await adminApi('/api/mail/accounts/' + encodeURIComponent(String(id)), { method: 'DELETE' });
      toast('已删除邮箱账号', 'ok');
      await loadMail();
    } catch (error) {
      if (!sessionExpired(error)) toast('删除失败：' + error.message, 'error');
    }
  }

  async function onMailAction(event) {
    const button = event.target.closest ? event.target.closest('button[data-action]') : null;
    if (!button) return;
    const action = button.getAttribute('data-action');
    const id = button.getAttribute('data-id');
    if (action === 'test') await testMail(id, button);
    else if (action === 'magic') await magicMail(id, button);
    else if (action === 'delete') await deleteMail(id);
  }

  /* ---------------------------------------------------------------- 大模型 */

  function providerRow(provider) {
    const id = Number(provider.id);
    const kind = provider.kind === 'anthropic' ? 'Anthropic' : 'OpenAI 兼容';
    const enabled = !!provider.enabled;
    const mask = provider.key_mask || (provider.has_key ? '已保存' : '未设置');
    return '<div class="acct">' +
      '<div class="acct-main">' +
      '<div class="acct-title">' + esc(provider.name || ('provider #' + id)) +
      ' <span class="badge">' + esc(kind) + '</span>' +
      ' <span class="badge ' + (enabled ? 'badge-ok' : 'badge-muted') + '">' + (enabled ? '已启用' : '已停用') + '</span></div>' +
      '<div class="acct-sub">' + esc(provider.model || '') + '</div>' +
      '<div class="acct-facts">' + esc(provider.base_url || '') + ' · 密钥：' + esc(mask) + '</div>' +
      '</div>' +
      '<div class="acct-actions">' +
      '<button class="btn btn-sm" type="button" data-action="test" data-id="' + esc(String(id)) + '">测试</button>' +
      '<button class="btn btn-sm" type="button" data-action="toggle" data-id="' + esc(String(id)) + '">' +
      (enabled ? '停用' : '启用') + '</button>' +
      '<button class="btn btn-sm btn-danger-ghost" type="button" data-action="delete" data-id="' + esc(String(id)) + '">删除</button>' +
      '</div>' +
      '<p class="acct-result" id="llm-result-' + esc(String(id)) + '"></p>' +
      '</div>';
  }

  function renderProviders() {
    const host = $('#llm-list');
    if (!host) return;
    if (!state.providers.length) {
      host.innerHTML = '<p class="hint">还没有配置大模型。不配也能用，只是书单里不会有推荐理由。</p>';
      return;
    }
    host.innerHTML = state.providers.map(providerRow).join('');
  }

  async function loadLlm() {
    const host = $('#llm-list');
    try {
      const data = await adminApi('/api/llm/providers');
      const providers = Array.isArray(data) ? data : (data && Array.isArray(data.providers) ? data.providers : []);
      state.providers = providers;
      renderProviders();
      if (state.tab === 'settings') populateProviders();
    } catch (error) {
      if (sessionExpired(error)) return;
      if (host) host.innerHTML = '<p class="hint">provider 读取失败：' + esc(error.message) + '</p>';
    }
  }

  function toggleLlmForm(show) {
    const form = $('#llm-form');
    if (!form) return;
    form.hidden = !show;
    if (show) {
      const first = $('#llm-name');
      if (first) {
        try { first.focus(); } catch (error) { /* 忽略 */ }
      }
    }
  }

  async function onLlmAdd(event) {
    event.preventDefault();
    const payload = {
      name: ($('#llm-name') || {}).value ? $('#llm-name').value.trim() : '',
      kind: ($('#llm-kind') || {}).value || 'openai',
      base_url: ($('#llm-base-url') || {}).value ? $('#llm-base-url').value.trim() : '',
      model: ($('#llm-model') || {}).value ? $('#llm-model').value.trim() : '',
      api_key: ($('#llm-api-key') || {}).value || '',
      enabled: $('#llm-enabled') ? $('#llm-enabled').checked : true
    };
    if (!payload.name || !payload.base_url || !payload.model) {
      setText('#llm-form-result', '名称、base_url、model 都要填写。');
      return;
    }
    setText('#llm-form-result', '正在保存…');
    try {
      await adminApi('/api/llm/providers', { method: 'POST', body: payload });
      const form = $('#llm-form');
      if (form) form.reset();
      const enabled = $('#llm-enabled');
      if (enabled) enabled.checked = true;
      toggleLlmForm(false);
      toast('provider 已保存', 'ok');
      await loadLlm();
      if (state.tab === 'settings') populateProviders();
    } catch (error) {
      if (!sessionExpired(error)) setText('#llm-form-result', '保存失败：' + error.message);
    }
  }

  async function testProvider(provider, button) {
    const output = 'llm-result-' + provider.id;
    if (button) {
      button.disabled = true;
      button.textContent = '测试中…';
    }
    setResult(output, '正在请求模型，可能需要几秒…');
    try {
      const data = await adminApi('/api/llm/providers/' + encodeURIComponent(String(provider.id)) + '/test', {
        method: 'POST'
      });
      const reply = String(data.reply || '').replace(/\s+/g, ' ').slice(0, 160);
      const elapsed = typeof data.elapsed === 'number' ? '，' + data.elapsed.toFixed(1) + ' 秒' : '';
      setResult(output, '连接正常（' + (data.model || provider.model || '') + elapsed + '）：' + (reply || '（模型没有返回内容）'), 'ok');
    } catch (error) {
      if (!sessionExpired(error)) setResult(output, '测试失败：' + error.message, 'warn');
    } finally {
      if (button) {
        button.disabled = false;
        button.textContent = '测试';
      }
    }
  }

  async function toggleProvider(provider, button) {
    if (button) button.disabled = true;
    const output = 'llm-result-' + provider.id;
    setResult(output, '正在保存…');
    try {
      await adminApi('/api/llm/providers/' + encodeURIComponent(String(provider.id)) +
        '/enabled?enabled=' + (provider.enabled ? 'false' : 'true'), { method: 'POST' });
      toast(provider.enabled ? '已停用' : '已启用', 'ok');
      await loadLlm();
    } catch (error) {
      if (!sessionExpired(error)) setResult(output, '保存失败：' + error.message, 'warn');
    } finally {
      if (button) button.disabled = false;
    }
  }

  async function deleteProvider(provider) {
    if (!window.confirm('确定删除这个大模型 provider 吗？')) return;
    try {
      await adminApi('/api/llm/providers/' + encodeURIComponent(String(provider.id)), { method: 'DELETE' });
      toast('已删除 provider', 'ok');
      await loadLlm();
      if (state.tab === 'settings') populateProviders();
    } catch (error) {
      if (!sessionExpired(error)) toast('删除失败：' + error.message, 'error');
    }
  }

  async function onLlmAction(event) {
    const button = event.target.closest ? event.target.closest('button[data-action]') : null;
    if (!button) return;
    const action = button.getAttribute('data-action');
    const id = String(button.getAttribute('data-id'));
    const provider = state.providers.filter(item => String(item.id) === id)[0];
    if (!provider) return;
    if (action === 'test') await testProvider(provider, button);
    else if (action === 'toggle') await toggleProvider(provider, button);
    else if (action === 'delete') await deleteProvider(provider);
  }

  /* ---------------------------------------------------------------- 设置 */

  function populateProviders(selected) {
    const select = $('#set-llm-provider');
    if (!select) return;
    const current = selected === undefined ? String(select.value || '') : String(selected === null || selected === undefined ? '' : selected);
    const options = ['<option value="">不指定</option>'].concat(state.providers.map(provider =>
      '<option value="' + esc(String(provider.id)) + '">' +
      esc(provider.name || ('provider #' + provider.id)) +
      (provider.model ? '（' + esc(provider.model) + '）' : '') + '</option>'
    ));
    select.innerHTML = options.join('');
    select.value = current;
    if (select.value !== current) select.value = '';
  }

  async function loadSettings() {
    if (!state.providers.length) {
      try {
        const data = await adminApi('/api/llm/providers');
        const providers = Array.isArray(data) ? data : (data && Array.isArray(data.providers) ? data.providers : []);
        state.providers = providers;
      } catch (error) {
        if (sessionExpired(error)) return;
      }
    }

    try {
      const data = await adminApi('/api/settings');
      const settings = data && data.settings ? data.settings : data;
      state.settings = settings || {};
      const count = $('#set-book-count');
      if (count) count.value = settings && settings.book_count !== undefined && settings.book_count !== null ? String(settings.book_count) : '10';
      const explore = $('#set-explore');
      if (explore) explore.value = settings && settings.explore_ratio !== undefined && settings.explore_ratio !== null ? String(settings.explore_ratio) : '0.2';
      renderFormatList(settings);
      const downloadDir = $('#set-download-dir');
      if (downloadDir) downloadDir.value = settings && settings.download_dir ? String(settings.download_dir) : '';
      const theme = $('#set-theme');
      if (theme) theme.value = (settings && settings.theme) || 'warm';
      const enabled = $('#set-llm-enabled');
      if (enabled) enabled.checked = !!(settings && settings.llm_enabled);
      const refill = $('#set-auto-refill');
      if (refill) refill.checked = settings && settings.auto_refill !== false;
      populateProviders(settings ? settings.llm_provider_id : '');
      applyTheme((settings && settings.theme) || 'warm');
      setText('#settings-result', '');
    } catch (error) {
      if (sessionExpired(error)) return;
      setText('#settings-result', '读取设置失败：' + error.message);
    }

    try {
      const stats = await adminApi('/api/catalog/stats');
      setText('#stat-total', fmtNum(stats.total) + ' 本');
      setText('#stat-import', stats.last_import_at ? fmtTime(stats.last_import_at) : '还没有导入');
    } catch (error) {
      setText('#stat-total', '—');
      setText('#stat-import', '—');
    }

    await loadFeedback();
  }

  async function onSaveSettings(event) {
    event.preventDefault();
    const out = $('#settings-result');
    const countInput = $('#set-book-count');
    const count = Number(countInput ? countInput.value : NaN);
    if (!Number.isFinite(count) || count < 1 || count > 50) {
      setText(out, '每日推荐本数需要在 1–50 之间。');
      return;
    }
    const payload = {
      book_count: Math.floor(count),
      explore_ratio: parseFloat($('#set-explore') ? $('#set-explore').value : '') || 0,
      ...readFormatConfig(),
      theme: $('#set-theme') ? $('#set-theme').value : 'warm',
      download_dir: ($('#set-download-dir') ? $('#set-download-dir').value : '').trim(),
      llm_enabled: $('#set-llm-enabled') ? $('#set-llm-enabled').checked : false,
      auto_refill: $('#set-auto-refill') ? $('#set-auto-refill').checked : true,
      llm_provider_id: $('#set-llm-provider') ? $('#set-llm-provider').value : ''
    };
    setText(out, '正在保存…');
    try {
      const data = await adminApi('/api/settings', { method: 'PUT', body: payload });
      const settings = data && data.settings ? data.settings : data;
      const theme = (settings && settings.theme) || payload.theme;
      applyTheme(theme);
      state.settings = Object.assign({}, state.settings, payload, settings && typeof settings === 'object' ? settings : {});
      setText(out, '已保存。每天推荐 ' + payload.book_count + ' 本。');
      toast('设置已保存', 'ok');
    } catch (error) {
      if (!sessionExpired(error)) setText(out, '保存失败：' + error.message);
    }
  }

  /* ---------------------------------------------------------------- 口味反馈 */

  const FAMILY_LABELS = {
    webnovel: '男频 / 网文',
    suspense: '悬疑推理',
    psychology: '心理学',
    history: '历史社科',
    literature: '经典文学',
    scifi: '科幻',
    business: '商业财会',
    learning: '学习考证',
    other: '其他'
  };

  function renderBias(bias, disliked) {
    const host = $('#feedback-bias');
    if (!host) return;
    const keys = Object.keys(bias || {});
    if (!keys.length) {
      host.innerHTML = '<p class="hint">还没有形成偏好偏置。多标几本就会在这里看到变化。</p>';
      return;
    }
    host.innerHTML = keys.sort().map(key => {
      const value = Number(bias[key]);
      const up = Number.isFinite(value) && value > 1.001;
      const down = Number.isFinite(value) && value < 0.999;
      const label = FAMILY_LABELS[key] || key;
      const text = Number.isFinite(value) ? '×' + value.toFixed(2) : '—';
      return '<span class="badge ' + (up ? 'badge-ok' : (down ? 'badge-warn' : '')) + '">' +
        esc(label) + ' ' + esc(text) + '</span>';
    }).join('');
  }

  function feedbackRow(item) {
    const key = String(item.title_key || '');
    const liked = item.verdict === 'like';
    const family = item.family ? (FAMILY_LABELS[item.family] || item.family) : '';
    return '<div class="acct">' +
      '<div class="acct-main">' +
      '<div class="acct-title">' + esc(item.title || key) +
      ' <span class="badge ' + (liked ? 'badge-ok' : 'badge-warn') + '">' +
      (liked ? '喜欢' : '不感兴趣') + '</span></div>' +
      '<div class="acct-facts">' + esc(family || '未分类') +
      (item.created_at ? ' · ' + esc(fmtTime(item.created_at)) : '') + '</div>' +
      '</div>' +
      '<div class="acct-actions">' +
      '<button class="btn btn-sm btn-ghost" type="button" data-action="undo" data-key="' +
      esc(key) + '">撤销</button>' +
      '</div>' +
      '</div>';
  }

  function renderFeedback(items) {
    const host = $('#feedback-list');
    if (!host) return;
    if (!items.length) {
      host.innerHTML = '<p class="hint">还没有标记。回到今日书单，点书名右侧的「喜欢 / 不感兴趣」试试。</p>';
      return;
    }
    host.innerHTML = items.map(feedbackRow).join('');
  }

  // ---------------------------------------------------------------- 格式优先级
  const DEFAULT_FORMATS = ['epub', 'azw3', 'mobi', 'pdf', 'fb2', 'rtf', 'docx', 'txt'];
  const FORMAT_NOTES = { epub: '推荐', pdf: '排版稳定', azw3: 'Kindle 优化', mobi: '老 Kindle' };

  function renderFormatList(settings) {
    const host = $('#format-list');
    if (!host) return;
    const order = (settings && settings.format_priority) || DEFAULT_FORMATS;
    const disabled = new Set((settings && settings.format_disabled) || []);
    host.innerHTML = order.map(function (ext) {
      const off = disabled.has(ext);
      const note = FORMAT_NOTES[ext] ? '<small>' + FORMAT_NOTES[ext] + '</small>' : '';
      return '<li class="format-row' + (off ? ' disabled' : '') + '" draggable="true" data-ext="' + ext + '">' +
        '<span class="format-handle" aria-hidden="true">⋮⋮</span>' +
        '<span class="format-name">' + ext.toUpperCase() + note + '</span>' +
        '<label class="switch"><input type="checkbox" data-toggle="' + ext + '"' +
        (off ? '' : ' checked') + '><span></span></label>' +
        '</li>';
    }).join('');
  }

  function bindFormatList() {
    const host = $('#format-list');
    if (!host || host.dataset.bound) return;
    host.dataset.bound = '1';
    let dragEl = null;
    host.addEventListener('dragstart', function (e) {
      const row = e.target.closest('.format-row');
      if (!row) return;
      dragEl = row;
      row.classList.add('dragging');
      e.dataTransfer.effectAllowed = 'move';
      e.dataTransfer.setData('text/plain', row.dataset.ext);
    });
    host.addEventListener('dragend', function () {
      if (dragEl) dragEl.classList.remove('dragging');
      Array.prototype.forEach.call(host.querySelectorAll('.drop-target'),
        function (n) { n.classList.remove('drop-target'); });
      dragEl = null;
    });
    host.addEventListener('dragover', function (e) {
      e.preventDefault();
      const row = e.target.closest('.format-row');
      if (!row || row === dragEl) return;
      Array.prototype.forEach.call(host.querySelectorAll('.drop-target'),
        function (n) { n.classList.remove('drop-target'); });
      row.classList.add('drop-target');
    });
    host.addEventListener('drop', function (e) {
      e.preventDefault();
      const row = e.target.closest('.format-row');
      if (!row || !dragEl || row === dragEl) return;
      const rect = row.getBoundingClientRect();
      const after = (e.clientY - rect.top) > rect.height / 2;
      row.parentNode.insertBefore(dragEl, after ? row.nextSibling : row);
      row.classList.remove('drop-target');
    });
    host.addEventListener('change', function (e) {
      const cb = e.target.closest('input[data-toggle]');
      if (!cb) return;
      cb.closest('.format-row').classList.toggle('disabled', !cb.checked);
    });
  }

  function readFormatConfig() {
    const host = $('#format-list');
    if (!host) return { format_priority: DEFAULT_FORMATS, format_disabled: [] };
    const rows = Array.prototype.slice.call(host.querySelectorAll('.format-row'));
    const priority = rows.map(function (r) { return r.dataset.ext; });
    const disabled = rows.filter(function (r) {
      const cb = r.querySelector('input[data-toggle]');
      return cb && !cb.checked;
    }).map(function (r) { return r.dataset.ext; });
    return { format_priority: priority, format_disabled: disabled };
  }

  function renderTagBias(tagBias) {
    const box = $('#tag-bias-box');
    const host = $('#tag-bias-list');
    if (!box || !host) return;
    const entries = Object.keys(tagBias || {}).map(function (k) {
      return [k, tagBias[k]];
    }).sort(function (a, b) { return Math.abs(b[1] - 0.5) - Math.abs(a[1] - 0.5); });
    if (!entries.length) { box.hidden = true; host.innerHTML = ''; return; }
    box.hidden = false;
    host.innerHTML = entries.slice(0, 24).map(function (pair) {
      const key = pair[0], score = pair[1];
      const label = key.split(':').slice(1).join(':') || key;
      const cls = score >= 0.5 ? 'up' : 'down';
      const pct = Math.round(score * 100);
      return '<span class="tag-bias-item ' + cls + '">' + label + ' ' + pct + '%</span>';
    }).join('');
  }

  async function loadFeedback() {
    const host = $('#feedback-list');
    let total = 0;
    let disliked = 0;
    try {
      const data = await adminApi('/api/feedback');
      const items = Array.isArray(data.items) ? data.items : (Array.isArray(data) ? data : []);
      total = items.length;
      renderFeedback(items);
    } catch (error) {
      if (sessionExpired(error)) return;
      if (host) host.innerHTML = '<p class="hint">反馈读取失败：' + esc(error.message) + '</p>';
    }
    try {
      const bias = await adminApi('/api/feedback/bias');
      disliked = bias.disliked || 0;
      renderBias(bias.family_bias || {}, disliked);
      renderTagBias(bias.tag_bias || {});
    } catch (error) {
      const biasHost = $('#feedback-bias');
      if (biasHost) biasHost.innerHTML = '<p class="hint">偏置读取失败：' + esc(error.message) + '</p>';
    }
    const count = $('#feedback-count');
    if (count) count.textContent = total + ' 条标记 · ' + disliked + ' 本屏蔽';
  }

  async function onFeedbackAction(event) {
    const button = event.target.closest ? event.target.closest('button[data-action="undo"]') : null;
    if (!button) return;
    const key = button.getAttribute('data-key') || '';
    if (!key) return;
    button.disabled = true;
    try {
      await adminApi('/api/feedback/' + encodeURIComponent(key), { method: 'DELETE' });
      toast('已撤销这条标记', 'ok');
      await loadFeedback();
    } catch (error) {
      if (!sessionExpired(error)) {
        toast('撤销失败：' + error.message, 'error');
        button.disabled = false;
      }
    }
  }

  /* ---------------------------------------------------------------- 启动 */

  function bindEvents() {
    const setupForm = $('#setup-form');
    if (setupForm) setupForm.addEventListener('submit', onSetup);
    const loginForm = $('#login-form');
    if (loginForm) loginForm.addEventListener('submit', onLogin);

    const zlibForm = $('#zlib-form');
    if (zlibForm) zlibForm.addEventListener('submit', onZlibLogin);
    const refresh = $('#zlib-refresh');
    if (refresh) refresh.addEventListener('click', onRefreshAddress);
    const zlibLogout = $('#zlib-logout');
    if (zlibLogout) zlibLogout.addEventListener('click', onZlibLogout);
    const catalogUpload = $('#catalog-upload');
    if (catalogUpload) catalogUpload.addEventListener('click', onCatalogUpload);

    const mailForm = $('#mail-form');
    if (mailForm) mailForm.addEventListener('submit', onMailAdd);
    const mailToggle = $('#mail-add-toggle');
    if (mailToggle) mailToggle.addEventListener('click', () => toggleMailForm(true));
    const mailCancel = $('#mail-cancel');
    if (mailCancel) mailCancel.addEventListener('click', () => toggleMailForm(false));
    const mailList = $('#mail-list');
    if (mailList) mailList.addEventListener('click', onMailAction);

    const llmForm = $('#llm-form');
    if (llmForm) llmForm.addEventListener('submit', onLlmAdd);
    const llmToggle = $('#llm-add-toggle');
    if (llmToggle) llmToggle.addEventListener('click', () => toggleLlmForm(true));
    const llmCancel = $('#llm-cancel');
    if (llmCancel) llmCancel.addEventListener('click', () => toggleLlmForm(false));
    const llmList = $('#llm-list');
    if (llmList) llmList.addEventListener('click', onLlmAction);

    const settingsForm = $('#settings-form');
    if (settingsForm) settingsForm.addEventListener('submit', onSaveSettings);
    bindFormatList();
    const resetBtn = $('#reset-taste');
    if (resetBtn) {
      resetBtn.addEventListener('click', async function () {
        if (!window.confirm('清空所有标签级口味学习结果？反馈记录本身会保留。')) return;
        try {
          await adminApi('/api/feedback/reset', { method: 'POST' });
          toast('口味已重置');
          await loadFeedback();
        } catch (error) {
          toast('重置失败：' + error.message, 'error');
        }
      });
    }

    const feedbackList = $('#feedback-list');
    if (feedbackList) feedbackList.addEventListener('click', onFeedbackAction);

    const logout = $('#logout');
    if (logout) logout.addEventListener('click', onLogout);
    const logout2 = $('#logout-2');
    if (logout2) logout2.addEventListener('click', onLogout);

    window.addEventListener('hashchange', () => {
      if (state.loggedIn) route();
    });
  }

  async function boot() {
    DB.markNav();
    bindEvents();
    let status = null;
    try {
      status = await adminApi('/api/auth/status');
    } catch (error) {
      showGate('login', '读取后台状态失败：' + error.message + '。请确认程序还在运行。');
      return;
    }
    state.initialised = !!(status && status.initialised);
    state.loggedIn = !!(status && status.logged_in);
    if (!state.initialised) {
      showGate('setup');
      return;
    }
    if (!state.loggedIn) {
      showGate('login');
      return;
    }
    showApp();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot);
  } else {
    boot();
  }
})();
