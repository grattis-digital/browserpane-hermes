import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

// These entry points start listeners and child processes on fixed image paths when imported, so their wiring is
// asserted on the source text, as test/listener-status.test.ts does; the behaviour behind each line is unit-tested.
test('compact MCP exits with its own status when its CDP link is lost, and the wrapper restarts only the engine', async () => {
  const entry = await readFile('server/compact/entry.ts', 'utf8');
  assert.match(entry, /CompactRuntime\.create\(\{ onDisconnected: \(\) => \{[^}]*process\.exit\(CDP_LOST_EXIT\);\s*\} \}\)/);
  assert(entry.indexOf('let stopping') < entry.indexOf('CompactRuntime.create'), 'The handler may run before start() returns');
  const runtime = await readFile('server/compact/main.ts', 'utf8');
  assert.match(runtime, /browser\.start\(onDisconnected\)/);
  // The wrapper restarts the engine only for that status, outside a container stop, once CDP answers again. Any
  // other exit is forwarded; start.sh stops the container when any child exits; compose restarts it.
  const wrapper = await readFile('server/mcp-process.ts', 'utf8');
  assert.match(wrapper, /if \(mode !== 'compact' \|\| !restarts\.allow\(code, Date\.now\(\), stopping\(\)\)\) process\.exit\(code \?\? 1\);/);
  assert.match(wrapper, /browserReady\(\)\.then\(\(ready\) => \{\s*if \(!ready\) process\.exit\(code \?\? 1\);/);
  assert.match(wrapper, /existsSync\('\/tmp\/bpane\/shutdown'\)/);
  assert.match(await readFile('runtime/start.sh', 'utf8'), /touch \/tmp\/bpane\/shutdown\n[\s\S]*node \/app\/server\/close-browser\.js/);
  assert.match(await readFile('runtime/start.sh', 'utf8'), /node \/app\/server\/mcp-process\.js &\nchildren\+=\("\$!"\)[\s\S]*\nwait -n "\$\{children\[@\]\}"\nexit 1\n/);
  assert.match(await readFile('compose.yaml', 'utf8'), /browserpane:\n(?: {4}.*\n)*? {4}restart: unless-stopped\n/);
});

test('compact MCP gives its first attach time for a browser that restores and loads its tabs', async () => {
  // Playwright waits for every open page; a slow attach would otherwise end the container and restore them again.
  const runtime = await readFile('server/compact/main.ts', 'utf8');
  assert.match(runtime, /static readonly attachTimeoutMs = 60_000;/);
  assert.match(runtime, /chromium\.connectOverCDP\(endpoint, \{ timeout: CompactRuntime\.attachTimeoutMs \}\)/);
  assert.doesNotMatch(runtime, /connectOverCDP\([^)]*timeout: \d/);
});

test('static files release their descriptor when the client disconnects mid-transfer', async () => {
  const source = await readFile('server/main.ts', 'utf8');
  assert.match(source, /const stream = createReadStream\(file\[0\]\);\n(?:.*\n)?\s*response\.once\('close', \(\) => \{? ?stream\.destroy\(\);? ?\}?\);/);
});

test('gateway supervisor and health check take the agent socket from one validated setting', async () => {
  const gateway = await readFile('server/gateway-process.ts', 'utf8'), viewer = await readFile('server/main.ts', 'utf8');
  assert.match(gateway, /const agentSocket = RuntimeSettings\.agentSocket\(process\.env\);/);
  assert.match(gateway, /'--agent-socket', agentSocket,/);
  assert.doesNotMatch(gateway, /String\(process\.env/);
  assert(gateway.indexOf('RuntimeSettings.agentSocket') < gateway.indexOf('await mkdir'), 'An unset socket fails before any side effect');
  assert.match(viewer, /RuntimeSettings\.agentSocket\(process\.env, RuntimeSettings\.defaultAgentSocket\)/);
  assert.match(viewer, /await access\(agentSocket\);/);
  assert.doesNotMatch(viewer, /agent\.sock/);
});
