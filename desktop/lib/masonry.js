// 轻量 CSS/JS 瀑布流（masonry）。不引第三方库、不引 CDN。
// 用法：
//   const m = createMasonry({ container: el, itemSelector: '.feed-card', gap: 16, baseWidth: 1000 });
//   m.layout();            // 全量重排（卡片高度可能变化后调用）
//   m.append(nodes, { animate: true });   // 追加一批
//   m.destroy();
// 每列宽度由容器宽度与「基准宽度下应有的列数」推出，卡片错落落到「当前最矮的列」。

export const DEFAULT_COLS = 4;
export const DEFAULT_BASE_WIDTH = 1140;
export const MIN_COL_WIDTH = 210;
export const GAP = 18;

export function createMasonry({
  container,
  itemSelector = '.feed-card',
  cols = DEFAULT_COLS,
  baseWidth = DEFAULT_BASE_WIDTH,
  gap = GAP,
  minColWidth = MIN_COL_WIDTH,
  transitions = true,
} = {}) {
  if (!container) throw new Error('masonry: container 不能为空');

  let destroyed = false;
  let pendingNodes = [];
  let rafId = 0;
  let resizeTimer = 0;

  function reducedMotion() {
    return typeof window !== 'undefined'
      && !!window.matchMedia
      && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  }

  function colCount() {
    const width = container.clientWidth || baseWidth;
    const per = width / cols;
    // 太窄就减列，保持每列不小于 minColWidth
    let n = cols;
    while (n > 1 && (width / n) < minColWidth) n -= 1;
    return Math.max(1, Math.min(cols, n)) || Math.max(1, Math.round(width / (minColWidth + gap)));
  }

  function measureColWidth(n) {
    const width = container.clientWidth || baseWidth;
    return (width - gap * (n - 1)) / n;
  }

  /** 主重排：按文档顺序把卡片落到最矮的列（稳定的经典 masonry 分配）。 */
  function layout() {
    if (destroyed) return;
    const items = Array.from(container.querySelectorAll(itemSelector));
    if (!items.length) return;
    const n = colCount();
    const colW = measureColWidth(n);
    const heights = new Array(n).fill(0);
    const animate = transitions && !reducedMotion();

    // 先清掉旧的定位，避免测量到旧 top/left
    for (const el of items) {
      if (animate) el.style.transition = 'none';
      el.style.position = 'absolute';
      el.style.width = `${colW}px`;
      el.style.left = 'auto';
      el.style.top = 'auto';
    }

    for (const el of items) {
      let h = el.offsetHeight;
      if (!h) {
        // 高度未定（图片还没到）时按 cover 比例兜底
        h = Math.round(colW * 1.6) + 96;
      }
      let target = 0;
      for (let i = 1; i < n; i += 1) if (heights[i] < heights[target] - 0.5) target = i;
      el.style.left = `${target * (colW + gap)}px`;
      el.style.top = `${heights[target]}px`;
      heights[target] += h + gap;
    }

    const tallest = Math.max(...heights) - gap;
    container.style.height = `${Math.max(0, tallest)}px`;

    if (animate) {
      requestAnimationFrame(() => {
        for (const el of items) el.style.transition = '';
      });
    }
  }

  function schedule() {
    if (destroyed) return;
    if (rafId) cancelAnimationFrame(rafId);
    rafId = requestAnimationFrame(layout);
  }

  /** 追加节点后重排。 */
  function append(nodes, { animate = true } = {}) {
    const list = Array.isArray(nodes) ? nodes : [nodes];
    pendingNodes = pendingNodes.concat(list.filter(Boolean));
    if (animate) {
      schedule();
    } else {
      layout();
    }
  }

  function onResize() {
    if (resizeTimer) clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => layout(), 160);
  }

  function observeImageLoads() {
    // 卡片里的图片加载完成后高度可能变化 → 重排一次
    container.addEventListener('load', schedule, true);
  }

  window.addEventListener('resize', onResize, { passive: true });
  observeImageLoads();

  return {
    layout,
    append,
    refresh: layout,
    pending() {
      return pendingNodes.length;
    },
    flushPending(nodes) {
      const out = pendingNodes.slice();
      pendingNodes = [];
      if (nodes) pendingNodes = pendingNodes.concat(Array.isArray(nodes) ? nodes : [nodes]).filter(Boolean);
      return out;
    },
    destroy() {
      destroyed = true;
      if (rafId) cancelAnimationFrame(rafId);
      if (resizeTimer) clearTimeout(resizeTimer);
      window.removeEventListener('resize', onResize);
    },
  };
}
