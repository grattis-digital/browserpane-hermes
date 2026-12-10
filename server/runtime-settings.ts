import { isIP } from 'node:net';

type Environment = Readonly<Record<string, string | undefined>>;
export type RuntimeConfiguration = { readonly origin: string; readonly gatewayUrl: string; readonly base: string };

export class ConfigurationError extends Error {
  declare readonly code: 'INVALID_CONFIGURATION';
  constructor(setting: string, requirement: string) {
    super(`${setting} ${requirement}`);
    this.name = 'ConfigurationError';
    this.code = 'INVALID_CONFIGURATION';
  }
}

/** Validates public configuration only; never includes configured values in errors. */
export class RuntimeSettings {
  /** The image's BPANE_SOCKET_PATH (Dockerfile). Only a caller that names it falls back to it. */
  static readonly defaultAgentSocket = '/tmp/bpane/agent.sock';

  /** Host agent socket: one source for the gateway supervisor (required) and the health check (image default). */
  static agentSocket(env: Environment, fallback?: string): string {
    const path = env.BPANE_SOCKET_PATH ?? fallback;
    if (path === undefined || !path.startsWith('/')) {
      throw new ConfigurationError('BPANE_SOCKET_PATH', 'must be set to the absolute path of the host agent socket');
    }
    return path;
  }

  /**
   * Seconds without a viewer or an MCP tool call before Chromium is frozen; 0 (unset, empty or `0`) never freezes it.
   * Only the compact MCP engine wakes the browser for a tool call, so the Playwright backend refuses the setting.
   */
  static idleSuspendSeconds(env: Environment): number {
    const value = env.BPANE_IDLE_SUSPEND_AFTER_S ?? '';
    if (value === '' || value === '0') return 0;
    const seconds = /^[1-9][0-9]{1,4}$/.test(value) ? Number(value) : Number.NaN;
    if (!(seconds >= 10 && seconds <= 86400)) {
      throw new ConfigurationError('BPANE_IDLE_SUSPEND_AFTER_S', 'must be 0 (off) or whole seconds from 10 to 86400');
    }
    if ((env.BPANE_MCP_MODE ?? 'compact') !== 'compact') {
      throw new ConfigurationError('BPANE_IDLE_SUSPEND_AFTER_S', 'requires BPANE_MCP_MODE=compact, whose tool calls wake the browser');
    }
    return seconds;
  }

  static fromEnvironment(env: Environment): Readonly<RuntimeConfiguration> {
    const origin = this.#httpsOrigin(env.VIEWER_ORIGIN, 'VIEWER_ORIGIN', env.BPANE_PIPELINE_TEST === '1');
    const gateway = this.#httpsOrigin(env.GATEWAY_URL, 'GATEWAY_URL');
    if (origin.hostname !== gateway.hostname) {
      throw new ConfigurationError('GATEWAY_URL', 'must use the viewer hostname');
    }
    const base = (env.VIEWER_BASE ?? '/browser').replace(/\/+$/, '');
    if (base !== '' && !/^\/[A-Za-z0-9_-]+(?:\/[A-Za-z0-9_-]+)*$/.test(base)) {
      throw new ConfigurationError('VIEWER_BASE', 'must be a plain absolute path without traversal');
    }
    if (env.VIEWER_HOST !== undefined && env.VIEWER_HOST.toLowerCase() !== origin.hostname) {
      throw new ConfigurationError('VIEWER_HOST', 'must match the HTTPS hostname');
    }
    if (env.BIND_ADDRESS !== undefined &&
        (isIP(env.BIND_ADDRESS) !== 4 || env.BIND_ADDRESS === '0.0.0.0' ||
         Number(env.BIND_ADDRESS.split('.')[0]) >= 224)) {
      throw new ConfigurationError('BIND_ADDRESS', 'must be one explicit unicast IPv4 address');
    }
    return Object.freeze({ origin: origin.origin, gatewayUrl: gateway.href, base });
  }

  static #httpsOrigin(value: string | undefined, setting: string, loopbackTest = false): URL {
    let url; // An unset value stays the unparsable text that URL made of it before.
    try { url = new URL(String(value)); } catch { throw new ConfigurationError(setting, 'must be an HTTPS origin'); }
    const testOrigin = loopbackTest && url.protocol === 'http:' &&
      ['localhost', '127.0.0.1'].includes(url.hostname);
    if ((!testOrigin && url.protocol !== 'https:') || url.port === '0' || url.username || url.password || url.search || url.hash ||
        url.pathname !== '/' || !this.#hostname(url.hostname)) {
      throw new ConfigurationError(setting, 'must be an HTTPS origin without credentials, path or query');
    }
    return url;
  }

  static #hostname(value: string): boolean {
    if (isIP(value) === 4) return true;
    return value.length <= 253 && value.split('.').every(label =>
      /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label));
  }
}
