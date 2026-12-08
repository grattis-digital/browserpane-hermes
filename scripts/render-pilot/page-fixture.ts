import type { HeavyRun, HeavyScroll } from './heavy-fixture.ts';
import type { ArticleBlock, GalleryBlock, PageContentRecord, PageKit } from './page-content.ts';

// Times are milliseconds on the remote page's clock, counted from the start key.
export type GalleryRecord = { columns: number; elements: number; tracked: number; builtMs: number; decodedMs: number; paintedMs: number;
  presentedMs: number | null; presentedImages: number };
export type GalleryRun = HeavyRun & { gallery: GalleryRecord };
export type LoadRun = { index: number; phase: 'loading' | 'shown' | 'done'; end: 'dismissed' | 'abandoned' | 'deadline' | 'error' | null;
  builtMs: number; decodedMs: number; markerMs: number; presentedMs: number | null; shownMs: number; nodes: number; images: number; visibilityChanges: number };
// `active`, `rejectedInputs` and `runs` have the meaning they have in HeavyState, so HeavySummary reads them too.
export type PageState = { active: string | null; rejectedInputs: number; content: PageContentRecord; runs: GalleryRun[]; loads: LoadRun[] };
// What the browser reports for an element that carries an `elementtiming` attribute.
type ElementTiming = PerformanceEntry & { readonly identifier?: unknown; readonly renderTime?: unknown };
// Page-side view of `window` inside the serialized function; erased at runtime.
// RenderFixture, HeavyFixture and PageContent are installed first; only the fields read here are named.
declare const window: Window & { __renderPilot?: { readonly token: string; readonly heavy?: { readonly active: string | null }; pageKit?: PageKit; page?: PageState } };

// Two opt-in page workloads after the heavy ones, each started by trusted viewer keys: `p` generates the pictures (untimed
// preparation), `o` shows a content-rich page and `x` dismisses it (at most five times), `i` builds and scrolls an image gallery (once).
// Everything is finite and removes what it added, object URLs included. The record is published with the first of these keys, so earlier inspections are unchanged.
export class PageFixture {
  static install = ({ token }: { readonly token: string }): boolean => {
    const state = window.__renderPilot, kit = state?.pageKit;
    if (state?.token !== token || !kit || kit.driven) throw new Error('Unowned/occupied page fixture');
    kit.driven = true;
    const LOAD_LIMIT = 5, QUIET_MS = 700, INTERVAL_LIMIT = 512, PREPARE_DEADLINE_MS = 60000, LOAD_DEADLINE_MS = 30000, IMAGES_DEADLINE_MS = 30000;
    const page: PageState = { active: null, rejectedInputs: 0, runs: [], loads: [],
      content: { phase: 'idle', pictures: 0, width: 0, height: 0, bytes: 0, checksum: '', generateMs: 0, slowestPictureMs: 0,
        idle: { windowMs: 0, callbacks: 0, timeouts: 0, longestGapMs: 0 } } };
    // Where the browser's presentation times go, by `elementtiming` name. Empty unless a workload is waiting for one.
    const sinks = new Map<unknown, (at: number) => void>();
    let observer: PerformanceObserver | undefined, dismiss: (() => void) | undefined;
    const since = (from: number): number => Math.round((performance.now() - from) * 10) / 10;
    // After the gallery and the last page load nothing can start again: the pictures are given back.
    const spent = (): void => {
      if (page.runs.length === 0 || page.loads.length < LOAD_LIMIT) return;
      kit.release(); observer?.disconnect(); page.content.phase = 'released';
    };

    const prepare = (): void => {
      const settle = (phase: 'ready' | 'error'): void => {
        if (page.content.phase === 'generating') { clearTimeout(deadline); page.content.phase = phase; page.active = null; }
        // Also when a generation ends after its deadline: whatever it still produced is given back.
        if (page.content.phase === 'error') kit.release();
      };
      // generate() reads the phase before every picture, so a missed deadline also stops the work.
      const deadline = setTimeout(() => settle('error'), PREPARE_DEADLINE_MS);
      page.active = 'prepare'; page.content.phase = 'generating';
      try {
        // Optional evidence: without this browser feature the presentation times stay null.
        observer = new PerformanceObserver(list => (list.getEntries() as ElementTiming[]).forEach(entry => {
          if (typeof entry.renderTime === 'number' && entry.renderTime > 0) sinks.get(entry.identifier)?.(entry.renderTime);
        }));
        observer.observe({ type: 'element' });
      } catch { observer = undefined; }
      kit.generate(page.content).then(() => settle('ready'), () => settle('error'));
    };

    const load = (): void => {
      const received = performance.now(), run: LoadRun = { index: page.loads.length, phase: 'loading', end: null, builtMs: 0, decodedMs: 0, markerMs: 0,
        presentedMs: null, shownMs: 0, nodes: 0, images: 0, visibilityChanges: document.visibilityState === 'visible' ? 0 : 1 };
      page.active = 'load'; page.loads.push(run);
      let block: ArticleBlock | undefined, shownAt = 0;
      const hidden = (): void => { run.visibilityChanges++; };
      const finish = (end: 'dismissed' | 'abandoned' | 'deadline' | 'error'): void => {
        if (run.phase === 'done') return;
        clearTimeout(deadline); document.removeEventListener('visibilitychange', hidden); sinks.delete('pilot-load'); dismiss = undefined;
        if (run.phase === 'shown') run.shownMs = since(shownAt);
        run.phase = 'done'; run.end = end; page.active = null;
        block?.node.remove(); block?.release(); spent();
      };
      // Finite even if frames stop or the controller disappears.
      const deadline = setTimeout(() => finish('deadline'), LOAD_DEADLINE_MS);
      document.addEventListener('visibilitychange', hidden);
      dismiss = () => finish(run.phase === 'shown' ? 'dismissed' : 'abandoned');
      try {
        const shown = block = kit.article(), stage = shown.node;
        sinks.set('pilot-load', at => { run.presentedMs = Math.round((at - received) * 10) / 10; });
        document.body.append(stage); // The whole layout at once, as a parsed document would arrive.
        run.builtMs = since(received); run.images = shown.images.length;
        Promise.all([document.fonts.ready, ...shown.images.map(image => image.decode())]).then(() => {
          if (run.phase !== 'loading') return;
          run.decodedMs = since(received);
          // Two animation frames after everything is ready the marker is painted: the frame before it held the decoded pictures.
          requestAnimationFrame(() => requestAnimationFrame(() => {
            if (run.phase !== 'loading') return;
            try {
              shown.complete(); run.markerMs = since(received); shownAt = performance.now();
              run.nodes = stage.getElementsByTagName('*').length + 1; run.phase = 'shown';
            } catch { finish('error'); }
          }));
        }, () => finish('error'));
      } catch { finish('error'); }
    };

    // The gallery mirrors the heavy `scroll` workload: the same record, the same window from the first frame after real
    // wheel input to the last frame that still moved, and the same return to the previous scroll position.
    const images = (): void => {
      const pressed = performance.now(), root = document.documentElement, anchor = root.style.overflowAnchor, startY = scrollY;
      const scroll: HeavyScroll = { wheels: 0, events: 0, leadPx: 0, distancePx: 0, maxY: 0, rangePx: 0, restored: false };
      const gallery: GalleryRecord = { columns: 0, elements: 0, tracked: 0, builtMs: 0, decodedMs: 0, paintedMs: 0, presentedMs: null, presentedImages: 0 };
      const run: GalleryRun = { name: 'images', phase: 'preparing', end: null, prepareMs: 0, windowMs: 0, frames: 0, intervalsMs: [], intervalsDropped: 0,
        hiddenFrames: 0, visibilityChanges: 0, scroll, gallery };
      page.active = 'images'; page.runs.push(run);
      let block: GalleryBlock | undefined, origin: number | null = null, last = 0, lastY = 0, wheels = 0, movedAt = 0;
      let kept = { frames: 0, windowMs: 0, intervals: 0, dropped: 0 };
      const wheeled = (): void => { scroll.wheels++; }, scrolled = (): void => { scroll.events++; }, hidden = (): void => { run.visibilityChanges++; };
      const finish = (end: 'completed' | 'deadline' | 'error'): void => {
        if (run.phase === 'done') return;
        clearTimeout(deadline); document.removeEventListener('visibilitychange', hidden); sinks.delete('pilot-gallery');
        removeEventListener('wheel', wheeled); removeEventListener('scroll', scrolled);
        run.phase = 'done'; run.end = end; page.active = null;
        block?.node.remove(); block?.release(); root.style.overflowAnchor = anchor;
        scrollTo({ top: startY, behavior: 'instant' });
        scroll.restored = scrollY === startY; spent();
      };
      const deadline = setTimeout(() => finish('deadline'), IMAGES_DEADLINE_MS);
      document.addEventListener('visibilitychange', hidden);
      const frame = (now: number): void => {
        if (run.phase === 'done') return;
        try {
          if (document.visibilityState !== 'visible') run.hiddenFrames++;
          if (origin === null) {
            if (scroll.wheels === 0) { requestAnimationFrame(frame); return; }
            origin = now; run.prepareMs = Math.round(performance.now() - pressed); run.phase = 'running';
            scroll.leadPx = lastY = scrollY; // What had scrolled before the window opened: input it does not account for.
          } else if (run.intervalsMs.length < INTERVAL_LIMIT) run.intervalsMs.push(Math.round((now - last) * 10) / 10);
          else run.intervalsDropped++;
          last = now; run.frames++; run.windowMs = Math.round((now - origin) * 10) / 10;
          if (scrollY !== lastY || scroll.wheels !== wheels) {
            scroll.distancePx += Math.abs(scrollY - lastY); scroll.maxY = Math.max(scroll.maxY, scrollY);
            lastY = scrollY; wheels = scroll.wheels; movedAt = now - origin;
            kept = { frames: run.frames, windowMs: run.windowMs, intervals: run.intervalsMs.length, dropped: run.intervalsDropped };
          } else if (now - origin - movedAt >= QUIET_MS) {
            run.frames = kept.frames; run.windowMs = kept.windowMs; run.intervalsMs.length = kept.intervals; run.intervalsDropped = kept.dropped;
            finish('completed'); return;
          }
          requestAnimationFrame(frame);
        } catch { finish('error'); }
      };
      try {
        const shown = block = kit.gallery(), stage = shown.node;
        stage.style.visibility = 'hidden'; // Shown in one frame once every picture is decoded.
        root.style.overflowAnchor = 'none'; // Scroll anchoring must not compensate for the inserted block.
        document.body.prepend(stage);
        scrollTo({ top: 0, behavior: 'instant' });
        scroll.rangePx = stage.offsetHeight - innerHeight;
        gallery.columns = shown.columns; gallery.elements = shown.images.length; gallery.tracked = shown.tracked; gallery.builtMs = since(pressed);
        sinks.set('pilot-gallery', at => { gallery.presentedImages++; gallery.presentedMs = Math.max(gallery.presentedMs ?? 0, Math.round((at - pressed) * 10) / 10); });
        addEventListener('wheel', wheeled, { passive: true }); addEventListener('scroll', scrolled, { passive: true });
        Promise.all(shown.images.map(image => image.decode())).then(() => {
          if (run.phase === 'done') return;
          gallery.decodedMs = since(pressed); stage.style.visibility = 'visible';
          requestAnimationFrame(() => requestAnimationFrame(() => {
            if (run.phase === 'done') return;
            gallery.paintedMs = since(pressed); requestAnimationFrame(frame);
          }));
        }, () => finish('error'));
      } catch { finish('error'); }
    };

    document.addEventListener('keydown', event => {
      if (!['p', 'o', 'x', 'i'].includes(event.key) || event.repeat) return;
      event.preventDefault();
      state.page = page;
      // Only a real, focused viewer key press counts, never beside a heavy workload or another page workload.
      const trusted = event.isTrusted && document.hasFocus() && !state.heavy?.active, idle = trusted && !page.active;
      const ready = idle && page.content.phase === 'ready';
      if (event.key === 'p' && idle && page.content.phase === 'idle') prepare();
      else if (event.key === 'o' && ready && page.loads.length < LOAD_LIMIT) load();
      else if (event.key === 'i' && ready && page.runs.length === 0) images();
      else if (event.key === 'x' && trusted && dismiss) dismiss();
      else page.rejectedInputs++;
    });
    return true;
  };
}
