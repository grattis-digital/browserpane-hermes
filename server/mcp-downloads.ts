// Source for two artifacts: the ES module used by the compact backend and the
// bundled CommonJS file that the pinned Playwright MCP CLI loads through
// --init-page (its preflight loader does not register an ESM hook).
import { link, mkdir, mkdtemp, rm } from 'node:fs/promises';
import { basename, extname, join } from 'node:path';
import type { Download, Page } from 'playwright-core';

export type InitPageOptions = { readonly page: Page; readonly downloadDirectory?: string };

const attachedPages = new WeakSet<Page>();

function safeFilename(suggested: string): string {
  let name = basename(suggested.replaceAll('\\', '/')).replace(/[\x00-\x1f\x7f]/g, '_');
  if (!name || name.startsWith('.')) name = `download-${name || 'file'}`;
  const chars = Array.from(name);
  while (Buffer.byteLength(chars.join('')) > 200) chars.pop();
  return chars.join('');
}

function errorCode(error: unknown): unknown {
  return typeof error === 'object' && error !== null && 'code' in error ? error.code : undefined;
}

export async function forwardDownload(download: Download, directory: string): Promise<string> {
  await mkdir(directory, { recursive: true });
  // The original watcher ignores directories. Never expose a partially saved
  // download: publish the completed file atomically, without overwriting one.
  const staging = await mkdtemp(join(directory, '.mcp-download-'));
  try {
    const temporary = join(staging, 'download.part');
    await download.saveAs(temporary);
    const name = safeFilename(download.suggestedFilename());
    const extension = extname(name);
    const stem = name.slice(0, name.length - extension.length);
    for (let index = 0; ; index++) {
      const target = join(directory, index ? `${stem} (${index})${extension}` : name);
      try {
        // Both paths are on the same /shared bind mount. link is atomic and
        // fails with EEXIST even for symlinks and concurrent same-name files.
        await link(temporary, target);
        return target;
      } catch (error) {
        if (errorCode(error) !== 'EEXIST') throw error;
      }
    }
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
}

// Official MCP --init-page hook. Keep the upstream browser/transport untouched.
// Multiple MCP clients share Page objects; install only one forwarding listener.
export function attachDownloads({ page,
  downloadDirectory = process.env['BPANE_DOWNLOAD_DIR'] ?? '/shared/downloads' }: InitPageOptions): void {
  if (attachedPages.has(page)) return;
  attachedPages.add(page);
  page.on('download', download => {
    void forwardDownload(download, downloadDirectory).catch((error: unknown) => {
      console.error('Browser download forwarding failed:', error instanceof Error ? error.message : String(error));
    });
  });
}

// The Playwright MCP CLI calls the module's default export.
export default attachDownloads;
