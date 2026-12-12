import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';

const composeAvailable = spawnSync('docker', ['compose', 'version'], { encoding: 'utf8' }).status === 0;

// The parts of `docker compose config --format json` these checks read. Values
// that are only compared by an assertion stay unknown.
type ComposePort = Readonly<{ target?: unknown; published?: unknown; host_ip?: unknown; protocol?: unknown }>;
type ComposeVolume = Readonly<{ type?: unknown; source: string; target?: unknown }>;
type ComposeService = Readonly<{
  ports?: readonly ComposePort[]; volumes?: readonly ComposeVolume[]; devices?: readonly unknown[];
  security_opt?: readonly string[]; cap_drop?: unknown; cap_add?: unknown; privileged?: unknown; network_mode?: unknown;
  environment?: Readonly<Record<string, unknown>>;
}>;
type ComposeConfig = Readonly<{ services: Readonly<Record<string, ComposeService>> }>;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const isOptionalList = (value: unknown, item: (entry: unknown) => boolean): boolean =>
  value === undefined || (Array.isArray(value) && value.every(item));
const isService = (value: unknown): value is ComposeService => isRecord(value)
  && isOptionalList(value.ports, isRecord) && isOptionalList(value.devices, () => true)
  && isOptionalList(value.volumes, volume => isRecord(volume) && typeof volume.source === 'string')
  && isOptionalList(value.security_opt, option => typeof option === 'string')
  && (value.environment === undefined || isRecord(value.environment));
const isComposeConfig = (value: unknown): value is ComposeConfig =>
  isRecord(value) && isRecord(value.services) && Object.values(value.services).every(isService);

function withoutViewerHost(environment: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const { VIEWER_HOST: _ignored, ...rest } = environment;
  return rest;
}

test('rendered default Compose publishes only loopback HTTPS and direct QUIC', {
  skip: !composeAvailable && 'Docker Compose CLI required for interpolation checks',
}, () => {
  const config: unknown = JSON.parse(execFileSync('docker', [
    'compose', '--env-file', '.env.example', 'config', '--format', 'json',
  // The viewer host is not overridden: this checks the default that .env.example ships.
  ], { encoding: 'utf8', env: { ...withoutViewerHost(process.env), BIND_ADDRESS: '127.0.0.1',
    HTTPS_PORT: '8443', GATEWAY_PORT: '4433', TZ: 'UTC' } }));
  assert(isComposeConfig(config), 'Unexpected rendered Compose layout');
  assert.deepEqual(Object.keys(config.services).sort(), ['browserpane', 'hermes', 'web']);
  const ports = Object.entries(config.services).flatMap(([service, value]) =>
    (value.ports ?? []).map(port => ({ service, target: port.target, published: String(port.published),
      host: port.host_ip, protocol: port.protocol })));
  assert.deepEqual(ports, [
    { service: 'browserpane', target: 4433, published: '4433', host: '127.0.0.1', protocol: 'udp' },
    { service: 'web', target: 8443, published: '8443', host: '127.0.0.1', protocol: 'tcp' },
  ]);
  for (const [name, service] of Object.entries(config.services)) {
    assert(!service.privileged && service.network_mode !== 'host');
    assert(!service.devices?.length);
    assert.deepEqual(service.cap_drop, ['ALL']);
    assert.deepEqual(service.cap_add ?? [], name === 'web' ? ['NET_BIND_SERVICE'] : []);
    assert((service.security_opt ?? []).some(value => value.startsWith('no-new-privileges')));
    for (const volume of service.volumes ?? []) assert(!volume.source.includes('docker.sock'));
  }
  const mounts = (name: string) => (config.services[name]?.volumes ?? []).filter(volume => volume.type === 'volume')
    .map(volume => `${volume.source}:${volume.target}`).sort();
  assert.deepEqual(mounts('browserpane'), ['browser-data:/data', 'shared-files:/shared']);
  assert.deepEqual(mounts('hermes'), ['hermes-data:/opt/data', 'shared-files:/shared']);
  const environment = config.services.browserpane?.environment;
  assert(environment, 'Expected the browser service environment');
  // An IPv4 literal: `localhost` reaches the IPv4-only UDP port over IPv6 in browsers and fails.
  assert.equal(environment.VIEWER_ORIGIN, 'https://127.0.0.1:8443');
  assert.equal(environment.GATEWAY_URL, 'https://127.0.0.1:4433');
  assert.equal(environment.BPANE_PIPELINE_TEST, undefined);
  assert.equal(environment.BPANE_CHROMIUM_SANDBOX_MODE, 'strict');
  assert.equal(environment.BPANE_CDP_PROXY_ENABLE, '0');
  assert.equal(environment.BPANE_MCP_TIMINGS, '0');
  assert.equal(environment.BPANE_MCP_MAX_TABS, '1');
  assert.equal(environment.BPANE_IDLE_SUSPEND_AFTER_S, '0', 'Idle suspend is opt-in');
  assert.equal(environment.BPANE_BACKGROUND_TABS, 'throttle');
});

test('tracked capture defaults match pinned upstream, but for the capture rate, without copying its initial browsing URL', async () => {
  const defaults = await readFile('runtime/host-runtime.env', 'utf8');
  const upstream = await readFile('upstream/deploy/host-runtime.env', 'utf8');
  const assignments = (text: string) => new Map(text.split('\n').filter(line => /^[A-Z_]+=/.test(line))
    .map(line => [line.slice(0, line.indexOf('=')), line.slice(line.indexOf('=') + 1)]));
  // The bundle's one deliberate difference: the software video encoder grabs 30 pictures a second, not 60.
  const differs = new Map([['BPANE_FPS', { bundle: '30', upstream: '60' }]]);
  for (const [key, value] of assignments(defaults)) {
    const known = differs.get(key);
    assert.equal(value, known?.bundle ?? assignments(upstream).get(key), key);
    if (known) assert.equal(assignments(upstream).get(key), known.upstream, `${key} upstream`);
  }
  assert(!defaults.includes('BPANE_URL='));
  assert(!defaults.includes('RUST_LOG='));
});

test('Caddy proxy routes are exclusive and never expose a generic internal upstream', async () => {
  const file = await readFile('config/Caddyfile', 'utf8');
  assert.match(file, /admin off/);
  assert.match(file, /tls internal/);
  assert.match(file, /protocols h1 h2/);
  // Browsers send no server name for an IP address; without this the default host gets a TLS alert.
  assert.match(file, /default_sni \{\$VIEWER_HOST\}/);
  assert.match(file, /@viewer path \/browser \/browser\/\*/);
  assert.match(file, /handle @viewer\s*\{\s*reverse_proxy browserpane:8090/);
  assert.match(file, /handle\s*\{\s*respond 404/);
  assert(!/8931|8932|9222|9223/.test(file));
});
