import { build } from 'esbuild';

// The pinned Playwright MCP CLI loads --init-page files through its own
// CommonJS preflight loader, so that one hook is also emitted as CommonJS.
await build({
  entryPoints: ['server/mcp-downloads.ts'], outfile: 'build/server/mcp-downloads.cjs',
  bundle: true, format: 'cjs', platform: 'node', target: 'node22',
});
