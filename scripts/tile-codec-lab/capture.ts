// SPDX-License-Identifier: AGPL-3.0-only
// Synthetic screenshots for the tile codec lab: the render pilot's
// deterministic article and gallery, a dark code editor, and pairs that
// differ by a caret, a progress bar and a button hover. A fresh headless
// browser with no profile; nothing is fetched from the network. Not a gate.
//
//   BPANE_TEST_BROWSER_PATH=/path/to/chrome node scripts/tile-codec-lab/capture.ts <out-dir>
import { mkdirSync } from 'node:fs';

import { chromium, type Page } from 'playwright-core';

import { PageContent, type PageKit, type PageContentRecord } from '../render-pilot/page-content.ts';

declare const window: Window & { __renderPilot?: { readonly token: string; pageKit?: PageKit } };

const out = process.argv[2];
if (!out) throw new Error('usage: node scripts/tile-codec-lab/capture.ts <out-dir>');
mkdirSync(out, { recursive: true });
const SIZES: ReadonlyArray<readonly [number, number]> = [[1280, 720], [1920, 1080]];

const CODE = Array.from({ length: 90 }, (_, line) => {
  const keyword = ['fn', 'let', 'match', 'if', 'for', 'return', 'impl', 'pub'][line % 8] ?? 'fn';
  return `<div><span style="color:#6a737d">${String(line + 1).padStart(4)}</span>  <span style="color:#ff7b72">${keyword}</span> `
    + `<span style="color:#d2a8ff">encode_tile_${line}</span>(<span style="color:#79c0ff">pixels</span>: &amp;[<span style="color:#ff7b72">u8</span>], `
    + `width: <span style="color:#ff7b72">u32</span>) -&gt; <span style="color:#7ee787">Option</span>&lt;Vec&lt;u8&gt;&gt; { `
    + `<span style="color:#8b949e">// ${'segment run diff luma '.repeat(1 + line % 3)}</span></div>`;
}).join('');
const CODE_PAGE = `<!doctype html><html><body style="margin:0;background:#0d1117;color:#c9d1d9;font:13px/19px monospace">
  <div style="display:flex;height:100vh"><div style="width:220px;background:#161b22;color:#8b949e;padding:8px;font:13px/22px sans-serif">${
  Array.from({ length: 40 }, (_, index) => `<div>module_${index}.rs</div>`).join('')}</div>
  <div style="flex:1;padding:8px;white-space:pre;overflow:hidden">${CODE}</div></div></body></html>`;
const FORM_PAGE = `<!doctype html><html><body style="margin:40px;font:15px/1.4 sans-serif;background:#fff">
  <p>Search: <input id="q" style="font:15px sans-serif;width:300px" value="remote display"></p>
  <div style="width:600px;height:8px;background:#e5e7eb;border-radius:4px"><div id="bar" style="width:40%;height:8px;background:#2563eb;border-radius:4px"></div></div>
  <p style="width:900px">${'Lossless tiles keep text sharp while photos cost most of the bytes. '.repeat(30)}</p>
  <button id="b" style="font:15px sans-serif;padding:8px 16px;border:1px solid #888;border-radius:6px;background:#f3f4f6">Hover me</button>
  </body></html>`;

async function pilot(page: Page, kind: 'article' | 'gallery'): Promise<void> {
  await page.setContent('<!doctype html><html><body style="margin:0"></body></html>');
  await page.evaluate(() => { window.__renderPilot = { token: 'lab' }; });
  await page.evaluate(PageContent.install, { token: 'lab' });
  await page.evaluate(async (which: 'article' | 'gallery') => {
    const kit = window.__renderPilot?.pageKit;
    if (!kit) throw new Error('page content was not installed');
    const record: PageContentRecord = { phase: 'generating', pictures: 0, width: 0, height: 0, bytes: 0, checksum: '', generateMs: 0,
      slowestPictureMs: 0, idle: { windowMs: 0, callbacks: 0, timeouts: 0, longestGapMs: 0 } };
    await kit.generate(record);
    const block = which === 'article' ? kit.article() : kit.gallery();
    document.body.append(block.node);
    await Promise.all(block.images.map((image) => image.decode().catch(() => undefined)));
    if ('complete' in block) block.complete();
  }, kind);
  await page.waitForTimeout(800);
}

const browser = await chromium.launch({
  headless: true,
  args: ['--force-device-scale-factor=1', '--hide-scrollbars'],
  ...(process.env.BPANE_TEST_BROWSER_PATH ? { executablePath: process.env.BPANE_TEST_BROWSER_PATH } : { channel: 'chrome' }),
});
try {
  for (const [width, height] of SIZES) {
    const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: 1, colorScheme: 'light' });
    const page = await context.newPage();
    // Names as the study's tables group them: <class>-<page>-<size>-<shot>.
    const snap = async (name: string, shot: string): Promise<void> => {
      await page.screenshot({ path: `${out}/${name}-${width}x${height}-${shot}.png`, type: 'png' });
    };
    for (const kind of ['article', 'gallery'] as const) {
      await pilot(page, kind);
      await snap(`pilot-${kind}`, '0');
      await page.mouse.wheel(0, height * 0.9);
      await page.waitForTimeout(800);
      await snap(`pilot-${kind}`, '1');
    }
    await page.setContent(CODE_PAGE);
    await snap('code-dark', '0');
    await page.setContent(FORM_PAGE);
    await page.evaluate(() => {
      const input = document.getElementById('q');
      if (input instanceof HTMLInputElement) { input.focus(); input.setSelectionRange(6, 6); }
    });
    await page.waitForTimeout(100);
    await snap('delta-caret', 'a');
    await page.evaluate(() => { document.getElementById('q')?.blur(); });
    await page.waitForTimeout(100);
    await snap('delta-caret', 'b');
    await snap('delta-progress', 'a');
    await page.evaluate(() => { document.getElementById('bar')?.style.setProperty('width', '41%'); });
    await page.waitForTimeout(100);
    await snap('delta-progress', 'b');
    await snap('delta-button', 'a');
    await page.hover('#b');
    await page.evaluate(() => { document.getElementById('b')?.style.setProperty('background', '#dbeafe'); });
    await page.waitForTimeout(100);
    await snap('delta-button', 'b');
    await context.close();
  }
} finally {
  await browser.close();
}
