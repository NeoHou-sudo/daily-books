// desktop/lib/tts.js
// TTS 控制封装：tts.play / pause / resume / stop / status / voices / settings
// 播放中每 1 秒轮询一次 tts.status，状态变化时回调 UI。
import { call } from './api.js';

export const TTS_DEFAULT_SETTINGS = {
  voice: '',
  rate: 180,
  auto_next: true,
};

export const TTS_STATE_LABELS = {
  idle: '未播放',
  speaking: '正在朗读',
  paused: '已暂停',
};

function normalizeTtsState(raw) {
  if (typeof raw === 'string') {
    return {
      state: raw || 'idle',
      book_id: null,
      chapter_index: null,
      chapter_title: '',
      index: null,
      total: null,
    };
  }
  const s = raw && typeof raw === 'object' ? raw : {};
  let state = s.state;
  if (typeof state !== 'string' || !state) state = 'idle';
  if (state !== 'idle' && state !== 'speaking' && state !== 'paused') state = 'idle';
  return {
    state,
    book_id: s.book_id != null ? s.book_id : null,
    chapter_index: s.chapter_index != null ? Number(s.chapter_index) : null,
    chapter_title: s.chapter_title ? String(s.chapter_title) : '',
    index: s.index != null ? Number(s.index) : null,
    total: s.total != null ? Number(s.total) : null,
  };
}

function stateSignature(state) {
  return [
    state.state,
    state.book_id == null ? '' : state.book_id,
    state.chapter_index == null ? '' : state.chapter_index,
    state.chapter_title,
    state.index == null ? '' : state.index,
    state.total == null ? '' : state.total,
  ].join('|');
}

export class TtsController {
  constructor(options = {}) {
    this.callFn = options.call || call;
    this.onState = typeof options.onState === 'function' ? options.onState : () => {};
    this.onError = typeof options.onError === 'function' ? options.onError : () => {};
    this.voices = [];
    this.settings = { ...TTS_DEFAULT_SETTINGS };
    this.state = normalizeTtsState({ state: 'idle' });
    this.pollTimer = null;
    this.destroyed = false;
    this._polling = false;
    this._signature = stateSignature(this.state);
    this._tick = this._tick.bind(this);
  }

  /** 加载音色列表（失败返回空数组并抛错由调用方决定） */
  async loadVoices() {
    try {
      const res = await this.callFn('tts.voices', {});
      if (res && res.ok && Array.isArray(res.voices)) {
        this.voices = res.voices
          .filter((v) => v && typeof v === 'object')
          .map((v) => ({
            id: String(v.id != null ? v.id : v.name || ''),
            name: String(v.name != null ? v.name : v.id || ''),
            lang: v.lang ? String(v.lang) : '',
          }))
          .filter((v) => v.id || v.name);
        return this.voices;
      }
      this.voices = [];
      if (res && res.error) throw new Error(res.error);
      return this.voices;
    } catch (err) {
      this.voices = [];
      throw err instanceof Error ? err : new Error(String(err || '获取音色列表失败'));
    }
  }

  /** 从 settings.get 读取 TTS 相关设置（若失败则保留默认值） */
  async loadSettings() {
    try {
      const res = await this.callFn('settings.get', {});
      const s = res && res.ok && res.settings && typeof res.settings === 'object' ? res.settings : {};
      this.settings = {
        voice: typeof s.tts_voice === 'string' ? s.tts_voice : '',
        rate:
          Number.isFinite(Number(s.tts_rate)) && Number(s.tts_rate) > 0
            ? Number(s.tts_rate)
            : TTS_DEFAULT_SETTINGS.rate,
        auto_next: s.tts_auto_next !== false,
      };
    } catch (_e) {
      this.settings = { ...TTS_DEFAULT_SETTINGS };
    }
    return this.settings;
  }

  /** 保存 TTS 设置（tts.settings 写回 settings 表） */
  async saveSettings(patch = {}) {
    const merged = { ...this.settings, ...patch };
    if (patch.rate != null) {
      const n = Number(patch.rate);
      if (Number.isFinite(n)) merged.rate = Math.min(600, Math.max(40, n));
    }
    if ('auto_next' in patch) merged.auto_next = !!patch.auto_next;
    if ('voice' in patch) merged.voice = String(patch.voice == null ? '' : patch.voice);
    this.settings = merged;

    const params = {};
    if ('voice' in patch) params.voice = merged.voice;
    if ('rate' in patch) params.rate = merged.rate;
    if ('auto_next' in patch) params.auto_next = merged.auto_next;
    if ('enabled' in patch) params.enabled = !!patch.enabled;
    if (!Object.keys(params).length) return { ok: true, settings: this.settings };

    try {
      const res = await this.callFn('tts.settings', params);
      if (!res || !res.ok) {
        const error = (res && res.error) || '保存语音设置失败';
        this.onError(error);
        return { ok: false, error };
      }
      const s = res.settings && typeof res.settings === 'object' ? res.settings : null;
      if (s) {
        if (typeof s.tts_voice === 'string') this.settings.voice = s.tts_voice;
        else if (typeof s.voice === 'string') this.settings.voice = s.voice;
        if (s.tts_rate != null && Number.isFinite(Number(s.tts_rate))) {
          this.settings.rate = Number(s.tts_rate);
        } else if (s.rate != null && Number.isFinite(Number(s.rate))) {
          this.settings.rate = Number(s.rate);
        }
        if (s.tts_auto_next != null) this.settings.auto_next = !!s.tts_auto_next;
        else if (s.auto_next != null) this.settings.auto_next = !!s.auto_next;
      }
      return { ok: true, settings: this.settings };
    } catch (err) {
      const error = err instanceof Error ? err.message : '保存语音设置失败';
      this.onError(error);
      return { ok: false, error };
    }
  }

  _applyState(raw, opts = {}) {
    const next = normalizeTtsState(raw);
    const sig = stateSignature(next);
    const changed = sig !== this._signature;
    this.state = next;
    this._signature = sig;

    if (next.state === 'speaking') this._startPolling();
    else this._stopPolling();

    if (changed || opts.force) {
      try {
        this.onState(next);
      } catch (_e) {
        /* UI 回调异常不影响轮询 */
      }
    }
    return next;
  }

  _startPolling() {
    if (this.pollTimer || this.destroyed) return;
    this.pollTimer = setInterval(this._tick, 1000);
  }

  _stopPolling() {
    if (this.pollTimer) {
      clearInterval(this.pollTimer);
      this.pollTimer = null;
    }
  }

  async _tick() {
    if (this.destroyed || this._polling) return;
    this._polling = true;
    try {
      const res = await this.callFn('tts.status', {});
      if (this.destroyed) return;
      if (res && res.ok) {
        this._applyState(res.state != null ? res.state : res);
      }
    } catch (_e) {
      /* 轮询失败静默，下一次继续 */
    } finally {
      this._polling = false;
    }
  }

  _actionResult(res) {
    if (!res || !res.ok) {
      const error = (res && res.error) || '语音朗读操作失败';
      this.onError(error);
      return { ok: false, error };
    }
    const rawState = res.state != null ? res.state : res;
    const state = this._applyState(rawState, { force: true });
    return { ok: true, state };
  }

  /**
   * 开始朗读。
   * @param {object} payload
   * @param {Array<{chapter_index:number,title:string,text:string}>} payload.items
   * @param {{source_id:string,book_url:string,total_chapters:number}} [payload.source]
   * @param {string} [payload.voice]
   * @param {number} [payload.rate]
   * @param {boolean} [payload.auto_next]
   */
  async play(payload = {}) {
    const items = Array.isArray(payload.items) ? payload.items : [];
    const params = {
      items,
      voice: payload.voice != null ? String(payload.voice) : this.settings.voice,
      rate:
        payload.rate != null && Number.isFinite(Number(payload.rate))
          ? Number(payload.rate)
          : this.settings.rate,
      auto_next: payload.auto_next != null ? !!payload.auto_next : !!this.settings.auto_next,
    };
    if (payload.source && payload.source.source_id) {
      params.source = {
        source_id: payload.source.source_id,
        book_url: payload.source.book_url || '',
        total_chapters: Number(payload.source.total_chapters) || 0,
      };
    }
    try {
      const res = await this.callFn('tts.play', params);
      return this._actionResult(res);
    } catch (err) {
      const error = err instanceof Error ? err.message : '开始朗读失败';
      this.onError(error);
      return { ok: false, error };
    }
  }

  async pause() {
    try {
      const res = await this.callFn('tts.pause', {});
      return this._actionResult(res);
    } catch (err) {
      const error = err instanceof Error ? err.message : '暂停朗读失败';
      this.onError(error);
      return { ok: false, error };
    }
  }

  async resume() {
    try {
      const res = await this.callFn('tts.resume', {});
      return this._actionResult(res);
    } catch (err) {
      const error = err instanceof Error ? err.message : '继续朗读失败';
      this.onError(error);
      return { ok: false, error };
    }
  }

  async stop() {
    try {
      const res = await this.callFn('tts.stop', {});
      return this._actionResult(res);
    } catch (err) {
      const error = err instanceof Error ? err.message : '停止朗读失败';
      this.onError(error);
      return { ok: false, error };
    }
  }

  async status() {
    try {
      const res = await this.callFn('tts.status', {});
      if (res && res.ok) {
        const state = this._applyState(res.state != null ? res.state : res, { force: true });
        return { ok: true, state };
      }
      const error = (res && res.error) || '获取朗读状态失败';
      this.onError(error);
      return { ok: false, error };
    } catch (err) {
      const error = err instanceof Error ? err.message : '获取朗读状态失败';
      this.onError(error);
      return { ok: false, error };
    }
  }

  isSpeaking() {
    return this.state.state === 'speaking';
  }

  isPaused() {
    return this.state.state === 'paused';
  }

  isActive() {
    return this.state.state === 'speaking' || this.state.state === 'paused';
  }

  /** 停止轮询并释放（不主动调用 tts.stop，由页面决定） */
  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    this._stopPolling();
  }
}

export { normalizeTtsState };
