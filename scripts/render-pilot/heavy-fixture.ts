export type HeavyScroll = { wheels: number; events: number; leadPx: number; distancePx: number; maxY: number; rangePx: number; restored: boolean };
export type HeavyRun = { name: string; phase: 'preparing' | 'running' | 'done'; end: 'completed' | 'deadline' | 'error' | null;
  prepareMs: number; windowMs: number; frames: number; intervalsMs: number[]; intervalsDropped: number;
  hiddenFrames: number; visibilityChanges: number; scroll: HeavyScroll | null };
export type HeavyState = { active: string | null; rejectedInputs: number; runs: HeavyRun[] };
// What one workload gives the frame loop: step() reports the end of its window, remove() restores the static page.
type Workload = { step(elapsedMs: number): boolean; remove(): void; waiting?(): boolean; ready?: Promise<unknown> };
// Page-side view of `window` inside the serialized function; erased at runtime.
// RenderFixture installs __renderPilot first; only the fields read here are named.
declare const window: Window & { __renderPilot?: { readonly token: string; heavy?: HeavyState } };

// Opt-in workloads that are expensive for a software renderer. Each starts on one trusted viewer key, runs once,
// counts the page's own animation frames, and then removes everything it added. No network, timers stay bounded.
export class HeavyFixture {
  static install = ({ token }: { readonly token: string }): boolean => {
    const state = window.__renderPilot;
    if (state?.token !== token || state.heavy) throw new Error('Unowned/occupied heavy fixture');
    const WINDOW_MS = 3000, QUIET_MS = 700, DEADLINE_MS = 9000, INTERVAL_LIMIT = 512;
    const VOCABULARY = ['raster', 'layer', 'tile', 'damage', 'frame', 'surface', 'shader', 'texture', 'glyph', 'gradient', 'viewport',
      'compositor', 'scanline', 'buffer', 'pixel', 'capture', 'vector', 'opaque', 'blend', 'clip', 'and', 'the', 'of', 'with'];
    const heavy: HeavyState = { active: null, rejectedInputs: 0, runs: [] };
    state.heavy = heavy;
    // Content comes from these fixed seeds only: never from the clock, Math.random or the network.
    const sequence = (seed: number) => (): number => (seed = (seed * 1664525 + 1013904223) >>> 0) / 4294967296;
    const words = (next: () => number, count: number): string =>
      Array.from({ length: count }, () => VOCABULARY[Math.floor(next() * VOCABULARY.length)]).join(' ');
    const element = (tag: string, css: string, text = ''): HTMLElement => {
      const node = document.createElement(tag);
      node.style.cssText = css; node.textContent = text;
      return node;
    };
    const stage = (css = ''): HTMLElement => {
      const node = element('div', 'position:fixed;inset:0;z-index:9;overflow:hidden;contain:strict;background:#141a22;' + css);
      node.id = 'pilot-heavy'; document.body.append(node);
      return node;
    };
    const surface2d = (width: number, height: number): { canvas: HTMLCanvasElement; context: CanvasRenderingContext2D } => {
      const canvas = document.createElement('canvas'), context = canvas.getContext('2d');
      if (!context) throw new Error('No 2D canvas');
      canvas.width = width; canvas.height = height; canvas.style.display = 'block';
      return { canvas, context };
    };
    const timed = (node: HTMLElement, draw?: (elapsedMs: number) => void): Workload => ({
      step: elapsed => { draw?.(elapsed); return elapsed >= WINDOW_MS; }, remove: () => node.remove() });

    const layers = (): Workload => {
      const node = stage(), next = sequence(11), animations: Animation[] = [];
      for (let index = 0; index < 8; index++) {
        const hue = index * 45, layer = element('div', `position:absolute;left:${Math.round(next() * 520)}px;top:${Math.round(next() * 180)}px;`
          + 'width:640px;height:400px;border-radius:56px;will-change:transform,opacity;box-shadow:0 24px 64px rgba(0,0,0,.55);'
          + `background:linear-gradient(${hue}deg,hsl(${hue},80%,58%),hsl(${hue + 120},80%,32%))`);
        node.append(layer);
        // Transform and opacity only: Chromium animates these on its compositor without repainting the layers.
        animations.push(layer.animate([{ transform: 'translate(-140px,-70px) scale(.8)', opacity: .55 }, { transform: 'translate(170px,90px) scale(1.25)', opacity: .9 }],
          { duration: 620 + index * 90, iterations: Infinity, direction: 'alternate', easing: 'ease-in-out' }));
      }
      // Removing an element does not end its animations; an endless one could keep the timeline busy afterwards.
      return { ...timed(node), remove: () => { animations.forEach(animation => animation.cancel()); node.remove(); } };
    };
    const canvas = (): Workload => {
      const node = stage(), next = sequence(23), { canvas: surface, context } = surface2d(node.clientWidth, node.clientHeight);
      const discs = Array.from({ length: 28 }, () => ({ x: next(), y: next(), radius: 60 + next() * 90, speed: .4 + next(), hue: next() * 360 }));
      node.append(surface);
      // The whole canvas is redrawn by the main thread in every animation frame.
      return timed(node, elapsed => {
        const time = elapsed / 1000, { width, height } = surface, sky = context.createLinearGradient(0, 0, width * (.5 + .5 * Math.cos(time)), height);
        sky.addColorStop(0, `hsl(${time * 40},60%,30%)`); sky.addColorStop(1, `hsl(${time * 40 + 150},60%,12%)`);
        context.fillStyle = sky; context.fillRect(0, 0, width, height);
        for (const disc of discs) {
          const x = (disc.x + .2 * Math.sin(time * disc.speed)) * width, y = (disc.y + .2 * Math.cos(time * disc.speed * 1.3)) * height;
          const glow = context.createRadialGradient(x, y, 0, x, y, disc.radius);
          glow.addColorStop(0, `hsla(${disc.hue + time * 40},90%,62%,.9)`); glow.addColorStop(1, `hsla(${disc.hue},90%,40%,0)`);
          context.fillStyle = glow; context.beginPath(); context.arc(x, y, disc.radius, 0, 2 * Math.PI); context.fill();
        }
        context.fillStyle = '#fff'; context.font = '18px monospace';
        for (let row = 0; row < 12; row++) context.fillText(`canvas raster row ${row} at ${Math.round(elapsed)} ms`, 32 + row * 6, 40 + row * 46);
      });
    };
    const repaint = (): Workload => {
      const node = stage('display:grid;grid-template-columns:repeat(6,1fr);gap:14px;padding:14px;box-sizing:border-box'), next = sequence(37);
      const cards = Array.from({ length: 24 }, () => element('div', 'border-radius:22px;padding:10px;overflow:hidden;color:#fff;font:13px/1.25 monospace', words(next, 36)));
      node.append(...cards);
      // Background and shadow are paint properties: every card, and so every raster tile, is repainted in every frame.
      return timed(node, elapsed => cards.forEach((card, index) => {
        const time = elapsed / 1000, lift = 9 + 8 * Math.sin(time * 3 + index);
        card.style.background = `linear-gradient(${Math.round(index * 15 + time * 120) % 360}deg,hsl(${index * 15},70%,45%),hsl(${index * 15 + 90},70%,22%))`;
        card.style.boxShadow = `0 ${lift.toFixed(1)}px ${(lift * 2).toFixed(1)}px rgba(0,0,0,.65)`;
      }));
    };
    const scroll = (run: HeavyRun): Workload => {
      const root = document.documentElement, anchor = root.style.overflowAnchor, startY = scrollY, next = sequence(53);
      const pictures = [0, 1, 2, 3].map(seed => {
        const { canvas: picture, context } = surface2d(320, 200), tint = context.createLinearGradient(0, 0, 320, 200);
        tint.addColorStop(0, `hsl(${seed * 80},70%,55%)`); tint.addColorStop(1, `hsl(${seed * 80 + 140},70%,30%)`);
        context.fillStyle = tint; context.fillRect(0, 0, 320, 200);
        for (let cell = 0; cell < 160; cell++) {
          context.fillStyle = `hsla(${Math.floor(next() * 360)},80%,60%,.5)`;
          context.fillRect(Math.floor(next() * 300), Math.floor(next() * 180), 8 + Math.floor(next() * 40), 8 + Math.floor(next() * 40));
        }
        return picture.toDataURL('image/png'); // A locally generated image; nothing is fetched.
      });
      const node = element('main', 'background:#fff;color:#111;font:14px/1.3 serif;padding:0 40px;overflow:hidden'), images: HTMLImageElement[] = [];
      node.id = 'pilot-heavy';
      // Fixed-height sections of text, shadowed chips and a scaled, rounded image: the block's height never depends on fonts.
      for (let index = 0; index < 40; index++) {
        const section = element('section', 'height:440px;margin:0 0 16px;padding:16px;box-sizing:border-box;overflow:hidden;border-radius:14px;'
          + `background:linear-gradient(${index * 29 % 360}deg,hsl(${index * 37 % 360},60%,93%),hsl(${(index * 37 + 60) % 360},60%,80%))`);
        const image = document.createElement('img'), chips = element('div', 'margin:0 0 10px');
        image.width = 400; image.height = 250; image.style.cssText = 'float:right;margin:0 0 12px 16px;border-radius:18px;box-shadow:0 6px 18px rgba(0,0,0,.45)';
        image.src = pictures[index % 4]!; // `pictures` holds exactly four entries.
        images.push(image);
        for (let chip = 0; chip < 8; chip++) {
          chips.append(element('span', 'display:inline-block;margin:0 8px 6px 0;padding:4px 12px;border-radius:12px;color:#fff;box-shadow:0 3px 8px rgba(0,0,0,.4);'
            + `background:linear-gradient(90deg,hsl(${(index * 37 + chip * 40) % 360},65%,42%),hsl(${(index * 37 + chip * 40 + 50) % 360},65%,30%))`, words(next, 1)));
        }
        section.append(element('h2', 'margin:0 0 8px;font:700 22px sans-serif', `Section ${index}: ${words(next, 5)}`), image, chips,
          element('p', 'margin:0 0 10px', words(next, 170)), element('p', 'margin:0', words(next, 170)));
        node.append(section);
      }
      root.style.overflowAnchor = 'none'; // Scroll anchoring must not compensate for the inserted block.
      document.body.prepend(node);
      scrollTo({ top: 0, behavior: 'instant' });
      const record: HeavyScroll = { wheels: 0, events: 0, leadPx: 0, distancePx: 0, maxY: 0, rangePx: node.offsetHeight - innerHeight, restored: false };
      run.scroll = record;
      let lastY = 0, wheels = 0, movedAt = 0, kept = { frames: 0, windowMs: 0, intervals: 0, dropped: 0 };
      const wheeled = (): void => { record.wheels++; }, scrolled = (): void => { record.events++; };
      addEventListener('wheel', wheeled, { passive: true }); addEventListener('scroll', scrolled, { passive: true });
      return { ready: Promise.all(images.map(image => image.decode())),
        // The window opens at the first frame after real wheel input reached the prepared page and closes at the last frame
        // that still moved. leadPx is what had scrolled before it opened: input that this window does not account for.
        waiting: () => record.wheels === 0,
        step: elapsed => {
          if (kept.frames === 0) record.leadPx = lastY = scrollY;
          if (scrollY !== lastY || record.wheels !== wheels) {
            record.distancePx += Math.abs(scrollY - lastY); record.maxY = Math.max(record.maxY, scrollY);
            lastY = scrollY; wheels = record.wheels; movedAt = elapsed;
            kept = { frames: run.frames, windowMs: run.windowMs, intervals: run.intervalsMs.length, dropped: run.intervalsDropped };
            return false;
          }
          if (elapsed - movedAt < QUIET_MS) return false;
          run.frames = kept.frames; run.windowMs = kept.windowMs; run.intervalsMs.length = kept.intervals; run.intervalsDropped = kept.dropped;
          return true;
        },
        remove: () => {
          removeEventListener('wheel', wheeled); removeEventListener('scroll', scrolled);
          node.remove(); root.style.overflowAnchor = anchor;
          scrollTo({ top: startY, behavior: 'instant' });
          record.restored = scrollY === startY;
        } };
    };
    const workloads: Record<string, { readonly name: string; readonly build: (run: HeavyRun) => Workload }> = {
      h: { name: 'layers', build: layers }, j: { name: 'canvas', build: canvas },
      k: { name: 'repaint', build: repaint }, l: { name: 'scroll', build: scroll } };

    const launch = (name: string, build: (run: HeavyRun) => Workload): void => {
      const pressed = performance.now(), run: HeavyRun = { name, phase: 'preparing', end: null, prepareMs: 0, windowMs: 0, frames: 0,
        intervalsMs: [], intervalsDropped: 0, hiddenFrames: 0, visibilityChanges: 0, scroll: null };
      heavy.active = name; heavy.runs.push(run);
      let work: Workload | undefined, origin: number | null = null, last = 0;
      const hidden = (): void => { run.visibilityChanges++; };
      const finish = (end: 'completed' | 'deadline' | 'error'): void => {
        if (run.phase === 'done') return;
        clearTimeout(deadline); document.removeEventListener('visibilitychange', hidden);
        run.phase = 'done'; run.end = end; heavy.active = null;
        if (work) work.remove(); else document.getElementById('pilot-heavy')?.remove();
      };
      // Finite even if frames stop or the controller disappears.
      const deadline = setTimeout(() => finish('deadline'), DEADLINE_MS);
      document.addEventListener('visibilitychange', hidden);
      const frame = (now: number): void => {
        if (run.phase === 'done' || !work) return;
        try {
          if (document.visibilityState !== 'visible') run.hiddenFrames++;
          if (origin === null) {
            if (work.waiting?.()) { requestAnimationFrame(frame); return; }
            origin = now; run.prepareMs = Math.round(performance.now() - pressed); run.phase = 'running';
          } else if (run.intervalsMs.length < INTERVAL_LIMIT) run.intervalsMs.push(Math.round((now - last) * 10) / 10);
          else run.intervalsDropped++;
          last = now; run.frames++; run.windowMs = Math.round((now - origin) * 10) / 10;
          if (work.step(now - origin)) finish('completed'); else requestAnimationFrame(frame);
        } catch { finish('error'); }
      };
      try {
        work = build(run);
        Promise.resolve(work.ready).then(() => requestAnimationFrame(frame), () => finish('error'));
      } catch { finish('error'); }
    };
    document.addEventListener('keydown', event => {
      const workload = Object.hasOwn(workloads, event.key) ? workloads[event.key] : undefined;
      if (!workload || event.repeat) return;
      event.preventDefault();
      // Only a real, focused viewer key press starts a workload; each runs once and never overlaps another.
      if (!event.isTrusted || !document.hasFocus() || heavy.active || heavy.runs.some(run => run.name === workload.name)) heavy.rejectedInputs++;
      else launch(workload.name, workload.build);
    });
    return true;
  };
}
