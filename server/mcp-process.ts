import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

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
const child = spawn(command.command, args, { stdio: 'inherit', cwd: '/shared' });
child.on('error', (error) => { console.error(error.message); process.exit(1); });
child.on('exit', (code) => process.exit(code ?? 1));
process.on('SIGTERM', () => child.kill('SIGTERM'));
process.on('SIGINT', () => child.kill('SIGINT'));
