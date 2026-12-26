// 通用 UI 小工具：toast、确认框、加载/空态/错误态 HTML、格式化。

/** HTML 转义（文本与属性通用）。 */
export function escapeHtml(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

/** 只允许 http(s) / mailto 外链，避免 javascript: 等危险协议。返回 '' 表示不安全。 */
export function safeUrl(url) {
  const raw = String(url ?? '').trim();
  if (!raw) return '';
  if (/^(https?:|mailto:)/i.test(raw)) return raw;
  return '';
}

export function ensureToastContainer() {
  let box = document.getElementById('toast-container');
  if (!box) {
    box = document.createElement('div');
    box.id = 'toast-container';
    box.className = 'toast-container';
    box.setAttribute('aria-live', 'polite');
    document.body.appendChild(box);
  }
  return box;
}

/** 顶部居中的临时提示。type: success | error | info */
export function toast(message, type = 'info', timeout) {
  const box = ensureToastContainer();
  const kind = ['success', 'error', 'info'].includes(type) ? type : 'info';
  const item = document.createElement('div');
  item.className = `toast toast-${kind}`;
  item.setAttribute('role', kind === 'error' ? 'alert' : 'status');
  const dot = document.createElement('span');
  dot.className = 'toast-dot';
  const text = document.createElement('span');
  text.className = 'toast-text';
  text.textContent = String(message ?? '');
  item.append(dot, text);
  item.addEventListener('click', () => dismiss());
  box.appendChild(item);

  let timer = 0;
  let gone = false;
  const ms = timeout ?? (kind === 'error' ? 4600 : 3000);
  function dismiss() {
    if (gone) return;
    gone = true;
    clearTimeout(timer);
    item.classList.remove('show');
    item.classList.add('leaving');
    setTimeout(() => item.remove(), 240);
  }
  requestAnimationFrame(() => {
    requestAnimationFrame(() => item.classList.add('show'));
  });
  timer = setTimeout(dismiss, ms);
  return dismiss;
}

/**
 * 确认对话框（Promise<boolean>）。
 * confirmDialog('确定删除？') 或 confirmDialog('确定删除？', { title, confirmText, cancelText, danger: true })
 */
export function confirmDialog(message, options = {}) {
  const opts = typeof options === 'string' ? { title: options } : (options || {});
  const title = opts.title || '请确认';
  const confirmText = opts.confirmText || '确定';
  const cancelText = opts.cancelText || '取消';
  const danger = opts.danger !== false; // 默认按危险操作样式

  return new Promise((resolve) => {
    const host = document.getElementById('modal-root') || document.body;
    const backdrop = document.createElement('div');
    backdrop.className = 'modal-backdrop';
    backdrop.innerHTML = `
      <div class="modal" role="dialog" aria-modal="true" aria-labelledby="modal-title">
        <h3 class="modal-title" id="modal-title">${escapeHtml(title)}</h3>
        <div class="modal-body">${escapeHtml(message)}</div>
        <div class="modal-actions">
          <button type="button" class="btn" data-act="cancel">${escapeHtml(cancelText)}</button>
          <button type="button" class="btn ${danger ? 'btn-danger' : 'btn-primary'}" data-act="ok">${escapeHtml(confirmText)}</button>
        </div>
      </div>`;
    let done = false;
    function close(result) {
      if (done) return;
      done = true;
      document.removeEventListener('keydown', onKey, true);
      backdrop.classList.remove('show');
      setTimeout(() => backdrop.remove(), 160);
      resolve(result);
    }
    function onKey(ev) {
      if (ev.key === 'Escape') {
        ev.preventDefault();
        close(false);
      } else if (ev.key === 'Enter') {
        ev.preventDefault();
        close(true);
      }
    }
    backdrop.addEventListener('click', (ev) => {
      if (ev.target === backdrop) close(false);
    });
    backdrop.querySelector('[data-act="cancel"]').addEventListener('click', () => close(false));
    backdrop.querySelector('[data-act="ok"]').addEventListener('click', () => close(true));
    document.addEventListener('keydown', onKey, true);
    host.appendChild(backdrop);
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        backdrop.classList.add('show');
        const okBtn = backdrop.querySelector('[data-act="ok"]');
        if (okBtn) okBtn.focus();
      });
    });
  });
}

export function spinnerHtml(text = '') {
  return `<span class="loading-inline"><span class="spinner" aria-hidden="true"></span>${text ? `<span>${escapeHtml(text)}</span>` : ''}</span>`;
}

/** 整块加载态 HTML。 */
export function loadingHtml(text = '加载中…') {
  return `<div class="loading-state">${spinnerHtml(text)}</div>`;
}

/** 空态 HTML。 */
export function emptyHtml({ icon = '📭', title = '这里什么也没有', desc = '', actionHtml = '' } = {}) {
  return `
    <div class="empty">
      <div class="empty-icon" aria-hidden="true">${icon}</div>
      <div class="empty-title">${escapeHtml(title)}</div>
      ${desc ? `<div class="empty-desc">${escapeHtml(desc)}</div>` : ''}
      ${actionHtml ? `<div class="empty-action">${actionHtml}</div>` : ''}
    </div>`;
}

/** 错误态 HTML（withRetry 时带重试按钮，data-retry 由页面自行绑定）。 */
export function errorHtml(message, { retry = true, retryText = '重试' } = {}) {
  return `
    <div class="empty error-state">
      <div class="empty-icon" aria-hidden="true">⚠️</div>
      <div class="empty-title">加载失败</div>
      <div class="empty-desc">${escapeHtml(message || '发生未知错误')}</div>
      ${retry ? `<div class="empty-action"><button type="button" class="btn btn-primary" data-retry>${escapeHtml(retryText)}</button></div>` : ''}
    </div>`;
}

export function debounce(fn, wait = 300) {
  let timer = 0;
  const wrapped = (...args) => {
    clearTimeout(timer);
    timer = setTimeout(() => fn(...args), wait);
  };
  wrapped.cancel = () => clearTimeout(timer);
  wrapped.flush = (...args) => {
    clearTimeout(timer);
    fn(...args);
  };
  return wrapped;
}

/** Unix 秒（或毫秒 / 字符串）→ 本地 "YYYY-MM-DD HH:mm" */
export function formatDateTime(value) {
  if (value === null || value === undefined || value === '') return '—';
  let d;
  if (typeof value === 'number') {
    d = new Date(value < 1e12 ? value * 1000 : value);
  } else {
    d = new Date(value);
  }
  if (Number.isNaN(d.getTime())) return String(value);
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export function formatDate(value) {
  if (!value) return '—';
  const d = typeof value === 'number' ? new Date(value < 1e12 ? value * 1000 : value) : new Date(value);
  if (Number.isNaN(d.getTime())) return String(value);
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** 字节数 → 人类可读大小。 */
export function formatBytes(bytes) {
  const n = Number(bytes);
  if (!Number.isFinite(n) || n < 0) return (bytes === undefined || bytes === null || bytes === '') ? '—' : String(bytes);
  if (n < 1024) return `${Math.round(n)} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatNumber(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return String(value ?? '');
  return n.toLocaleString('zh-CN');
}

/** 正整数压缩：56321 → 5.6 万 */
export function formatCount(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return '';
  if (n >= 10000) return `${(n / 10000).toFixed(1)} 万`;
  return formatNumber(n);
}

/** 给按钮设置忙碌态，返回恢复函数（保留原内容）。 */
export function setBtnBusy(button, busy, busyText = '处理中…') {
  if (!button) return () => {};
  if (busy) {
    if (!button.dataset.originHtml) button.dataset.originHtml = button.innerHTML;
    button.disabled = true;
    button.classList.add('is-busy');
    button.innerHTML = spinnerHtml(busyText);
    return () => {
      button.disabled = false;
      button.classList.remove('is-busy');
      if (button.dataset.originHtml) {
        button.innerHTML = button.dataset.originHtml;
        delete button.dataset.originHtml;
      }
    };
  }
  button.disabled = false;
  button.classList.remove('is-busy');
  if (button.dataset.originHtml) {
    button.innerHTML = button.dataset.originHtml;
    delete button.dataset.originHtml;
  }
  return () => {};
}
