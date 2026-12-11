export type PageContentRecord = { phase: 'idle' | 'generating' | 'ready' | 'released' | 'error'; pictures: number; width: number; height: number;
  bytes: number; checksum: string; generateMs: number; slowestPictureMs: number; idle: IdleProbe };
// Idle callbacks of the still page before the pictures: a starved renderer shows only callbacks that timed out.
export type IdleProbe = { windowMs: number; callbacks: number; timeouts: number; longestGapMs: number };
// release() gives back the object URLs of a block's pictures, once its node is removed.
export type GalleryBlock = { readonly node: HTMLElement; readonly images: readonly HTMLImageElement[]; readonly columns: number; readonly tracked: number; release(): void };
export type ArticleBlock = { readonly node: HTMLElement; readonly images: readonly HTMLImageElement[]; complete(): void; release(): void };
// What PageFixture drives. It lives beside the fixture state and is never part of an inspection.
export type PageKit = { driven: boolean; generate(record: PageContentRecord): Promise<void>; gallery(): GalleryBlock; article(): ArticleBlock; release(): void };
type Tone = { readonly r: number; readonly g: number; readonly b: number };
// Page-side view of `window` inside the serialized function; erased at runtime.
// RenderFixture installs __renderPilot first; only the fields read here are named.
declare const window: Window & { __renderPilot?: { readonly token: string; pageKit?: PageKit } };

// Deterministic content of the two page workloads: photo-like pictures computed pixel by pixel from fixed seeds and
// encoded once as JPEG, an image gallery and a content-rich front page. Nothing is drawn or kept until generate() runs.
export class PageContent {
  static install = ({ token }: { readonly token: string }): boolean => {
    const state = window.__renderPilot;
    if (state?.token !== token || state.pageKit) throw new Error('Unowned/occupied page content');
    const WIDTH = 640, HEIGHT = 480, GALLERY = 24, ARTICLE = 12, ROWS = 48, BYTE_LIMIT = 16 * 1048576;
    const IDLE_WINDOW_MS = 2000, IDLE_TIMEOUT_MS = 1000;
    const VOCABULARY = ['harbour', 'morning', 'council', 'weather', 'market', 'bridge', 'garden', 'signal', 'festival', 'ferry', 'library',
      'orchard', 'report', 'quarter', 'northern', 'quiet', 'record', 'season', 'window', 'street', 'and', 'the', 'of', 'after', 'near', 'with'];
    const blobs: Blob[] = [];
    // Content comes from these fixed seeds only: never from the clock, Math.random or the network.
    const sequence = (seed: number) => (): number => (seed = (seed * 1664525 + 1013904223) >>> 0) / 4294967296;
    const words = (next: () => number, count: number): string =>
      Array.from({ length: count }, () => VOCABULARY[Math.floor(next() * VOCABULARY.length)]).join(' ');
    const element = (tag: string, css: string, text = ''): HTMLElement => {
      const node = document.createElement(tag);
      node.style.cssText = css; node.textContent = text;
      return node;
    };
    const add = (parent: HTMLElement, tag: string, css: string, text = ''): HTMLElement => {
      const node = element(tag, css, text);
      parent.append(node);
      return node;
    };
    const hue = (index: number, light: number, alpha = 1): string => `hsla(${index * 47 % 360},65%,${light}%,${alpha})`;

    // A sky and ground gradient, soft discs, lit towers and grain. Only additions, multiplications and divisions in
    // JavaScript, so every browser computes the same bytes whether or not its own canvas drawing uses a GPU.
    const paint = (seed: number, pixels: Uint8ClampedArray): void => {
      const next = sequence(seed * 7919 + 101), tone = (): Tone => ({ r: next() * 255, g: next() * 255, b: next() * 255 });
      const sky = tone(), haze = tone(), ground = tone(), horizon = Math.floor((.35 + next() * .35) * HEIGHT);
      const discs = Array.from({ length: 6 }, () => ({ x: next() * WIDTH, y: next() * HEIGHT, reach: (50 + next() * 150) ** 2, tone: tone(), weight: .3 + next() * .6 }));
      const towers = Array.from({ length: 5 }, () => ({ left: Math.floor(next() * WIDTH), width: 24 + Math.floor(next() * 90), top: horizon - Math.floor(next() * 150), tone: tone() }));
      for (let y = 0, at = 0; y < HEIGHT; y++) {
        const above = y < horizon, from = above ? sky : haze, to = above ? haze : ground, fall = above ? y / horizon : (y - horizon) / (HEIGHT - horizon);
        for (let x = 0; x < WIDTH; x++, at += 4) {
          let red = from.r + (to.r - from.r) * fall, green = from.g + (to.g - from.g) * fall, blue = from.b + (to.b - from.b) * fall;
          for (const disc of discs) {
            const dx = x - disc.x, dy = y - disc.y, far = dx * dx + dy * dy;
            if (far >= disc.reach) continue;
            const mix = disc.weight * (1 - far / disc.reach);
            red += (disc.tone.r - red) * mix; green += (disc.tone.g - green) * mix; blue += (disc.tone.b - blue) * mix;
          }
          for (const tower of towers) {
            if (x < tower.left || x >= tower.left + tower.width || y < tower.top) continue;
            const lit = (x - tower.left) % 12 < 6 && (y - tower.top) % 16 < 8 ? 1.3 : .8;
            red = tower.tone.r * lit; green = tower.tone.g * lit; blue = tower.tone.b * lit;
          }
          const grain = (next() - .5) * 18;
          pixels[at] = red + grain; pixels[at + 1] = green + grain; pixels[at + 2] = blue + grain; pixels[at + 3] = 255;
        }
      }
    };
    // Two seconds of idle callbacks while nothing on the page changes, each asked for with a one-second timeout: a browser
    // that grants idle time answers many times, one that does not answers once a second with didTimeout. Skipped where the
    // browser has no idle callbacks; the picture encoding below waits on the same kind of idle task.
    const probeIdle = (record: PageContentRecord): Promise<void> => new Promise(resolve => {
      if (typeof requestIdleCallback !== 'function') { resolve(); return; }
      const started = performance.now(), probe = record.idle;
      let last = started;
      const turn = (deadline: IdleDeadline): void => {
        const now = performance.now();
        probe.callbacks++; probe.timeouts += deadline.didTimeout ? 1 : 0;
        probe.longestGapMs = Math.max(probe.longestGapMs, Math.round(now - last)); probe.windowMs = Math.round(now - started);
        last = now;
        if (now - started >= IDLE_WINDOW_MS || record.phase !== 'generating') resolve();
        else requestIdleCallback(turn, { timeout: IDLE_TIMEOUT_MS });
      };
      requestIdleCallback(turn, { timeout: IDLE_TIMEOUT_MS });
    });
    // One picture per turn of the event loop. The record's phase is the caller's stop signal.
    const generate = async (record: PageContentRecord): Promise<void> => {
      await probeIdle(record);
      const started = performance.now(), canvas = document.createElement('canvas');
      canvas.width = WIDTH; canvas.height = HEIGHT;
      const context = canvas.getContext('2d', { willReadFrequently: true }); // Stays in main memory in both rendering modes.
      if (!context) throw new Error('No 2D canvas');
      const frame = context.createImageData(WIDTH, HEIGHT);
      let hash = 2166136261;
      for (let seed = 0; seed < GALLERY + ARTICLE; seed++) {
        if (record.phase !== 'generating') throw new Error('Picture generation stopped');
        const began = performance.now();
        paint(seed, frame.data); context.putImageData(frame, 0, 0);
        const blob = await new Promise<Blob>((resolve, reject) => canvas.toBlob(encoded => encoded ? resolve(encoded) : reject(new Error('No JPEG')), 'image/jpeg', .82));
        const bytes = new Uint8Array(await blob.arrayBuffer());
        for (let index = 0; index < bytes.length; index++) hash = Math.imul(hash ^ bytes[index]!, 16777619) >>> 0; // The index is within the array.
        record.bytes += bytes.length;
        if (record.bytes > BYTE_LIMIT) throw new Error('Picture payload bound');
        blobs.push(blob); // A locally generated image; nothing is fetched.
        record.pictures = blobs.length; record.slowestPictureMs = Math.max(record.slowestPictureMs, Math.round(performance.now() - began));
      }
      record.width = WIDTH; record.height = HEIGHT; record.checksum = hash.toString(16).padStart(8, '0');
      record.generateMs = Math.round(performance.now() - started);
    };
    const release = (): void => { blobs.length = 0; };
    // A new object URL is a new image to the browser: it reads the same bytes from memory and decodes them again.
    const links = (from: number, count: number): string[] => {
      if (blobs.length < from + count) throw new Error('Pictures are not generated');
      return blobs.slice(from, from + count).map(blob => URL.createObjectURL(blob));
    };
    const picture = (list: HTMLImageElement[], url: string, css: string): HTMLImageElement => {
      const image = document.createElement('img');
      image.style.cssText = css; image.src = url;
      list.push(image);
      return image;
    };

    // Fixed-size cards in as many 400 px columns as the window holds: about as tall as the `scroll` workload's block,
    // so the same wheel series never reaches its end. The 24 pictures repeat down the page.
    const gallery = (): GalleryBlock => {
      const next = sequence(71), images: HTMLImageElement[] = [], columns = Math.max(1, Math.floor((document.documentElement.clientWidth - 12) / 412));
      const urls = links(0, GALLERY);
      const node = element('main', 'display:grid;gap:12px;justify-content:center;padding:0 12px;overflow:hidden;background:#f4f1ea;color:#1b1b1b;'
        + `font:13px/1.3 sans-serif;grid-template-columns:repeat(${columns},400px)`);
      node.id = 'pilot-page';
      for (let index = 0; index < columns * ROWS; index++) {
        const card = add(node, 'figure', 'margin:0;height:360px;overflow:hidden;background:#fff;border-radius:10px;box-shadow:0 2px 8px rgba(0,0,0,.3)');
        const image = picture(images, urls[index % GALLERY]!, 'display:block;width:400px;height:300px'); // `urls` holds GALLERY entries.
        // The first two rows are in the window at both frame sizes: their first presentation is reported.
        if (index < columns * 2) image.setAttribute('elementtiming', 'pilot-gallery');
        card.append(image, element('figcaption', 'padding:6px 10px;height:48px;overflow:hidden', `Plate ${index}: ${words(next, 9)}`));
      }
      return { node, images, columns, tracked: columns * 2, release: () => urls.forEach(url => URL.revokeObjectURL(url)) };
    };

    // A front page that covers the window: header, lead story, picture cards, text briefs, a ranked list, a chart, a table and
    // a footer: about 380 elements. Every box has a fixed height, so no font changes the layout. The same nodes at every frame size; a
    // smaller window clips more of them. Each call shows the same twelve pictures through fresh object URLs.
    const article = (): ArticleBlock => {
      const next = sequence(89), images: HTMLImageElement[] = [], urls = links(GALLERY, ARTICLE);
      const node = element('div', 'position:fixed;inset:0;z-index:9;overflow:hidden;contain:strict;display:grid;grid-template:56px 1fr 44px/1fr 320px;'
        + 'background:#f3f4f7;color:#1d2330;font:14px/1.35 sans-serif');
      node.id = 'pilot-page';
      const header = add(node, 'header', 'grid-column:1/3;z-index:1;display:flex;align-items:center;gap:10px;padding:0 16px 0 128px;overflow:hidden;color:#fff;'
        + 'background:linear-gradient(90deg,#16243f,#34527e 60%,#5d3f7a);box-shadow:0 2px 10px rgba(0,0,0,.45)');
      add(header, 'strong', 'flex:none;font:italic 700 24px/1 serif;letter-spacing:1px;text-shadow:0 2px 4px rgba(0,0,0,.6)', 'The Daily Raster');
      for (let link = 0; link < 9; link++) {
        add(header, 'a', `flex:none;padding:5px 12px;border:1px solid rgba(255,255,255,.45);border-radius:14px;font-size:12px;background:${hue(link, 40, .35)}`, words(next, 1));
      }
      add(header, 'span', 'flex:none;margin:0 80px 0 auto;width:180px;height:28px;border-radius:14px;background:#fff;box-shadow:inset 0 2px 5px rgba(0,0,0,.35)');
      const main = add(node, 'main', 'overflow:hidden;padding:14px;display:grid;gap:14px;align-content:start;grid-template-columns:repeat(auto-fill,minmax(170px,1fr));grid-auto-rows:190px');
      const lead = add(main, 'section', 'grid-column:1/-1;position:relative;overflow:hidden;border-radius:18px;color:#fff;box-shadow:0 10px 28px rgba(20,30,60,.4)');
      lead.append(picture(images, urls[0]!, 'position:absolute;inset:0;width:100%;height:100%;object-fit:cover'));
      add(lead, 'div', 'position:absolute;inset:0;background:linear-gradient(0deg,rgba(0,0,0,.8),rgba(0,0,0,0) 65%)');
      add(lead, 'div', 'position:absolute;right:-40px;top:-60px;width:260px;height:260px;border-radius:50%;mix-blend-mode:screen;background:radial-gradient(circle,rgba(255,214,120,.85),rgba(255,214,120,0) 70%)');
      add(lead, 'div', 'position:absolute;left:30%;bottom:-30px;width:220px;height:60px;border-radius:50%;background:#7fd3ff;opacity:.5;filter:blur(14px)');
      add(lead, 'b', 'position:absolute;left:18px;top:16px;padding:3px 12px;border-radius:4px;font:700 12px/18px monospace;background:#c0392b;transform:rotate(-4deg);box-shadow:0 3px 6px rgba(0,0,0,.5)', 'LATEST');
      add(lead, 'h1', 'position:absolute;left:18px;right:18px;bottom:44px;margin:0;height:42px;overflow:hidden;font:700 34px/42px serif;text-shadow:0 2px 6px rgba(0,0,0,.8)', words(next, 7));
      add(lead, 'p', 'position:absolute;left:18px;right:18px;bottom:12px;margin:0;height:20px;overflow:hidden;font-size:15px', words(next, 24));
      for (let card = 0; card < ARTICLE - 1; card++) {
        const box = add(main, 'article', `display:flex;flex-direction:column;overflow:hidden;background:#fff;border:1px solid ${hue(card, 80)};border-radius:${10 + card % 3 * 6}px;`
          + `box-shadow:0 ${2 + card % 4}px ${8 + card % 5 * 3}px rgba(20,30,60,.28)` + (card % 4 === 3 ? ';transform:rotate(-.6deg)' : ''));
        box.append(picture(images, urls[1 + card]!, 'flex:none;display:block;width:100%;height:84px;object-fit:cover'));
        add(box, 'h3', `flex:none;margin:6px 10px 2px;height:34px;overflow:hidden;font:700 ${14 + card % 3}px/17px ${card % 2 ? 'serif' : 'sans-serif'}`, words(next, 6));
        add(box, 'p', 'flex:none;margin:0 10px;height:30px;overflow:hidden;font-size:12px;line-height:15px;color:#4a5263', words(next, 16));
        const tags = add(box, 'div', 'flex:none;margin:6px 10px;display:flex;gap:5px;align-items:center;height:20px;overflow:hidden');
        add(tags, 'i', `flex:none;width:18px;height:18px;border-radius:50%;background:conic-gradient(${hue(card, 55)},${hue(card + 3, 60)},${hue(card, 55)})`);
        ['dashed', 'dotted', 'solid'].forEach((line, tag) => add(tags, 'span', `flex:none;padding:0 7px;font:11px/16px monospace;border:1px ${line} ${hue(card + tag, 40)};`
          + `border-radius:9px;background:${hue(card + tag, 92)}`, words(next, 1)));
      }
      for (let brief = 0; brief < 24; brief++) {
        const box = add(main, 'article', `overflow:hidden;padding:10px 12px;border-left:4px solid ${hue(brief, 45)};border-radius:0 12px 12px 0;background:linear-gradient(160deg,#fff,${hue(brief, 94)})`);
        add(box, 'small', `display:block;height:14px;overflow:hidden;font:700 10px/14px monospace;letter-spacing:2px;color:${hue(brief, 35)}`, words(next, 2).toUpperCase());
        add(box, 'h4', 'margin:4px 0;height:40px;overflow:hidden;font:700 16px/20px serif;text-decoration:underline', words(next, 6));
        add(add(box, 'p', 'margin:0;height:96px;overflow:hidden;font-size:12px;line-height:16px', words(next, 30) + ' '), 'mark', `padding:0 3px;border-radius:3px;background:${hue(brief, 85)}`, words(next, 5));
      }
      const side = add(node, 'aside', 'overflow:hidden;padding:12px 16px;background:linear-gradient(180deg,#fff,#e8ecf4);border-left:3px double #b9c2d6');
      add(side, 'h2', 'margin:0 0 6px;height:26px;overflow:hidden;font:700 20px/26px serif;text-decoration:underline wavy #c0392b', 'Most rasterized');
      for (let item = 0; item < 14; item++) {
        const row = add(side, 'div', `display:flex;gap:10px;align-items:center;height:28px;overflow:hidden;white-space:nowrap;border-bottom:1px dotted #9aa5bd;opacity:${1 - item % 3 * .12}`);
        add(row, 'b', `flex:none;width:22px;height:22px;border-radius:50%;color:#fff;font:700 11px/22px monospace;text-align:center;background:radial-gradient(circle at 30% 30%,${hue(item, 70)},${hue(item, 30)})`, String(item + 1));
        add(row, 'span', `font-size:${12 + item % 3}px`, words(next, 4));
        add(row, 'time', 'margin-left:auto;font:10px monospace;color:#69738a', `${item * 7 % 24}:${10 + item * 13 % 50}`);
      }
      const chart = add(side, 'div', 'margin:10px 0;height:84px;display:flex;align-items:flex-end;gap:5px;padding:6px;box-sizing:border-box;border-radius:10px;'
        + 'background:repeating-linear-gradient(45deg,#dfe5f1 0 8px,#eef1f7 8px 16px);box-shadow:inset 0 0 8px rgba(0,0,0,.25)');
      for (let bar = 0; bar < 24; bar++) add(chart, 'i', `flex:1;height:${20 + Math.floor(next() * 80)}%;border-radius:3px 3px 0 0;background:linear-gradient(0deg,${hue(bar, 35)},${hue(bar, 65)})`);
      const table = add(side, 'div', 'display:grid;grid-template-columns:repeat(4,1fr);gap:1px;padding:1px;background:#b9c2d6;font:11px/20px monospace;text-align:center');
      for (let cell = 0; cell < 32; cell++) add(table, 'span', `height:20px;overflow:hidden;background:${cell < 4 ? '#34527e;color:#fff;font-weight:700' : cell % 8 < 4 ? '#fff' : '#f0f3f9'}`, cell < 4 ? words(next, 1) : String(Math.floor(next() * 9000) / 10));
      add(side, 'blockquote', 'margin:12px 6px 0;padding:8px 14px;height:60px;overflow:hidden;font:italic 14px/20px serif;color:#fff;border-radius:12px;transform:skewX(-6deg);opacity:.9;'
        + 'background:linear-gradient(135deg,#7a3b69,#2d6a8f);box-shadow:0 6px 16px rgba(0,0,0,.4)', words(next, 20));
      add(side, 'div', 'margin:14px auto 0;width:110px;height:110px;clip-path:polygon(50% 0,100% 38%,81% 100%,19% 100%,0 38%);filter:drop-shadow(0 4px 6px rgba(0,0,0,.5));'
        + 'background:conic-gradient(from 40deg,#f39c12,#e74c3c,#8e44ad,#3498db,#2ecc71,#f39c12)');
      const footer = add(node, 'footer', 'grid-column:1/3;display:flex;align-items:center;gap:18px;padding:0 16px 0 56px;overflow:hidden;white-space:nowrap;color:#cfd6e6;'
        + 'font:11px/1 monospace;background:#1b2233;border-top:2px solid #f39c12');
      for (let link = 0; link < 20; link++) add(footer, 'span', link % 4 === 0 ? 'text-decoration:underline' : '', words(next, 2));
      // Two flat squares that arrive with the layout, far apart; PageWorkloads.points() reads their centres in the viewer.
      add(node, 'div', 'position:absolute;left:1200px;top:16px;width:24px;height:24px;z-index:3;background:rgb(0,150,136)');
      add(node, 'div', 'position:absolute;left:16px;bottom:16px;width:24px;height:24px;z-index:3;background:rgb(255,193,7)');
      return { node, images, release: () => urls.forEach(url => URL.revokeObjectURL(url)), complete: () => {
        // The completion marker, and a label whose first presentation the browser reports.
        add(node, 'div', 'position:absolute;left:16px;top:16px;width:24px;height:24px;z-index:3;background:rgb(233,30,99)');
        add(node, 'div', 'position:absolute;left:48px;top:16px;height:24px;z-index:3;font:700 14px/24px monospace;color:#fff', 'loaded').setAttribute('elementtiming', 'pilot-load');
      } };
    };
    state.pageKit = { driven: false, generate, gallery, article, release };
    return true;
  };
}
