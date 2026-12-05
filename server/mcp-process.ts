import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { existsSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { McpRestartPolicy } from './mcp-restart.ts';

type McpCommand = { readonly command: string; readonly args: readonly string[] };
type McpRuntime = { readonly resolvePlaywrightMcpCommand: (endpoint: string) => McpCommand };

// Build artifact beside the compiled server (/app/dist), absent from a fresh checkout: loaded by URL, never
// as a static import, and still before anything else runs.
const runtime: unknown = await import(new URL('../dist/playwright-mcp-runtime.mjs', import.meta.url).href);
if (typeof runtime !== 'object' || runtime === null || !('resolvePlaywrightMcpCommand' in runtime) ||
    typeof runtime.resolvePlaywrightMcpCommand !== 'function') {
  throw new Error('Playwright MCP runtime does not export resolvePlaywrightMcpCommand');
}
const { resolvePlaywrightMcpCommand } = runtime as McpRuntime; // shape checked above

const mode = process.env.BPANE_MCP_MODE ?? 'compact';
if (!['compact', 'playwright'].includes(mode)) throw new Error('BPANE_MCP_MODE must be compact or playwright');
const command = mode === 'compact'
  ? { command: process.execPath, args: [fileURLToPath(new URL('./compact/entry.js', import.meta.url))] }
  : resolvePlaywrightMcpCommand('http://127.0.0.1:9222');
const args = mode === 'compact' ? command.args : [
  ...command.args, '--host', '0.0.0.0', '--port', '8931',
  '--allowed-hosts', 'browserpane:8931,localhost:8931,127.0.0.1:8931',
  '--shared-browser-context', '--caps', 'vision,pdf',
  // The host auto-forwards files from /shared/downloads. MCP diagnostics must
  // stay elsewhere; only genuine page download events are forwarded there.
  '--output-dir', '/shared/mcp-artifacts',
  '--init-page', '/app/server/mcp-downloads.cjs', '--codegen', 'none',
];
const restarts = new McpRestartPolicy();
let child: ChildProcess;
let terminating = false;
// runtime/start.sh creates this marker before it closes Chromium for a container stop.
const stopping = (): boolean => terminating || existsSync('/tmp/bpane/shutdown');

/** Waits until the relaunched Chromium answers on loopback CDP; false when it does not or the container stops. */
async function browserReady(): Promise<boolean> {
  for (let attempt = 0; attempt < 120 && !stopping(); attempt++) {
    try {
      const response = await fetch('http://127.0.0.1:9222/json/version', { signal: AbortSignal.timeout(2000) });
      if (response.ok) return true;
    } catch { /* Chromium is still starting. */ }
    await delay(500);
  }
  return false;
}

function start(): void {
  child = spawn(command.command, args, { stdio: 'inherit', cwd: '/shared' });
  child.on('error', (error) => { console.error(error.message); process.exit(1); });
  child.on('exit', (code) => {
    // Only the compact engine reports a lost CDP link with its own status; everything else ends the container.
    if (mode !== 'compact' || !restarts.allow(code, Date.now(), stopping())) process.exit(code ?? 1);
    void browserReady().then((ready) => {
      if (!ready) process.exit(code ?? 1);
      console.error('Restarting compact MCP against the relaunched Chromium.');
      start();
    });
  });
}
start();
process.on('SIGTERM', () => { terminating = true; child.kill('SIGTERM'); });
process.on('SIGINT', () => { terminating = true; child.kill('SIGINT'); });
