// desktop/lib/pageturn.js
// 开源阅读（Legado）翻页方式：覆盖 / 滑动 / 无动画 / 淡入淡出（上下滚动由上层直接切换滚动布局）。
// 用 Web Animations API 实现，跨浏览器可用，失败时自动退化为直接切换。
//
// 用法：
//   const turn = createPageTurn({ mode: 'cover' });
//   turn.play(prevNode, nextNode, 'next');   // 返回 Promise，动画结束（或立即）resolve

export const PAGE_TURN_MODES = [
  { id: 'cover', label: '覆盖' },
  { id: 'swipe', label: '滑动' },
  { id: 'none', label: '无动画' },
  { id: 'scroll', label: '上下滚动' },
  { id: 'fade', label: '淡入淡出' },
];

const DURATION = 280;
const EASE = 'cubic-bezier(0.22, 0.72, 0.28, 1)';

/**
 * @param {object} opts
 * @param {string} [opts.mode] cover | swipe | none | scroll | fade
 */
export function createPageTurn(opts = {}) {
  const mode = opts.mode || 'cover';
  let busy = false;

  function canAnimate() {
    return typeof document !== 'undefined' && typeof Element !== 'undefined' && 'animate' in Element.prototype;
  }

  /**
   * 播放一次翻页动画。
   * @param {HTMLElement|null} prev 上一页内容节点（可为 null）
   * @param {HTMLElement} next 下一页内容节点
   * @param {string} dir 'next' | 'prev'
   * @returns {Promise<void>}
   */
  async function play(prev, next, dir) {
    if (busy) return;
    if (!canAnimate() || mode === 'none' || mode === 'scroll' || !next) return;
    if (!prev && mode !== 'fade') return;
    busy = true;
    try {
      const target = prev || next;
      const fromRight = dir !== 'prev';
      let animation = null;
      if (mode === 'cover' || mode === 'swipe') {
        // 新页从侧边滑入；覆盖模式下旧页保持不动（被压住），滑动模式下旧页同时移出。
        animation = next.animate(
          [
            { transform: fromRight ? 'translateX(100%)' : 'translateX(-100%)', opacity: mode === 'swipe' ? 1 : 1 },
            { transform: 'translateX(0%)', opacity: 1 },
          ],
          { duration: DURATION, easing: EASE, fill: 'forwards' },
        );
        if (prev && mode === 'swipe') {
          prev.animate(
            [
              { transform: 'translateX(0%)' },
              { transform: fromRight ? 'translateX(-100%)' : 'translateX(100%)' },
            ],
            { duration: DURATION, easing: EASE, fill: 'forwards' },
          );
        }
      } else if (mode === 'fade') {
        animation = next.animate([{ opacity: 0 }, { opacity: 1 }], {
          duration: DURATION,
          easing: EASE,
          fill: 'forwards',
        });
      }
      if (!animation) return;
      await animation.finished.catch(() => {});
      if (mode === 'fade' || mode === 'swipe') {
        // 淡入结束后确保不透明；滑动结束后清掉位移
        next.style.transform = '';
        next.style.opacity = '';
      }
    } finally {
      busy = false;
    }
  }

  /** 立即停止并清空当前动画状态（页面切换/翻页方式变更时用）。 */
  function reset() {
    busy = false;
  }

  return { play, reset, mode };
}

export function isScrollMode(mode) {
  return mode === 'scroll';
}