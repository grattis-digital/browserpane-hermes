import { readFile } from 'node:fs/promises';

type PresenceResponse = { readonly ok: boolean; json(): Promise<unknown> };
export type PresenceFetch = (url: string, init: { readonly headers: Readonly<Record<string, string>>; readonly signal: AbortSignal }) =>
  Promise<PresenceResponse>;
export type GatewayPresenceOptions = { readonly fetchFn?: PresenceFetch; readonly readToken?: () => Promise<string>; readonly api?: string };

/**
 * How many viewers the gateway has connected right now, from its loopback admin API with the token the gateway
 * supervisor writes. Undefined whenever the gateway cannot tell (starting, rotating its certificate, an unexpected
 * reply): the controller then neither rests nor wakes on presence.
 *
 * This is the one place that decides what counts as a present viewer. Today it is every connected client of this
 * bundle's session (`browser_clients` in the gateway's session status), visible or not.
 */
export class GatewayPresence {
  readonly #fetch: PresenceFetch;
  readonly #readToken: () => Promise<string>;
  readonly #api: string;

  constructor({ fetchFn = fetch, readToken = () => readFile('/tmp/bpane/gateway/token', 'utf8'),
    api = 'http://127.0.0.1:8932' }: GatewayPresenceOptions = {}) {
    this.#fetch = fetchFn; this.#readToken = readToken; this.#api = api;
  }

  async viewers(): Promise<number | undefined> {
    try {
      const token = (await this.#readToken()).trim();
      if (!token) return undefined;
      return await this.#connectedClients(token);
    } catch { return undefined; }
  }

  /** The bundle's sessions as GatewayAdmin adopts them: its label, not stopped. Normally exactly one, or none yet. */
  async #connectedClients(token: string): Promise<number | undefined> {
    const list = await this.#get(token, '/api/v1/sessions');
    const sessions = list !== null && typeof list === 'object' && 'sessions' in list && Array.isArray(list.sessions) ? list.sessions : undefined;
    if (sessions === undefined || sessions.length > 64) return undefined;
    let total = 0;
    for (const session of sessions) {
      const id = this.#bundleSession(session);
      if (id === null) continue;
      if (id === undefined) return undefined;
      const count = await this.#count(token, `/api/v1/sessions/${id}/status`, 'browser_clients');
      if (count === undefined) return undefined;
      total += count;
    }
    return total;
  }

  /** A non-negative integer field of one loopback reply. */
  async #count(token: string, path: string, field: string): Promise<number | undefined> {
    const reply = await this.#get(token, path);
    const value: unknown = reply !== null && typeof reply === 'object' && field in reply ? (reply as Record<string, unknown>)[field] : undefined;
    return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
  }

  /** The session ID of a running session of this bundle, null for any other session, undefined for a malformed entry. */
  #bundleSession(session: unknown): string | null | undefined {
    if (session === null || typeof session !== 'object' || !('id' in session) || typeof session.id !== 'string') return undefined;
    const labels = 'labels' in session ? session.labels : undefined;
    const application = labels !== null && typeof labels === 'object' && labels !== undefined && 'application' in labels ? labels.application : undefined;
    if (application !== 'browserpane-hermes' || ('state' in session && session.state === 'stopped')) return null;
    return /^[0-9a-f-]{36}$/.test(session.id) ? session.id : undefined;
  }

  async #get(token: string, path: string): Promise<unknown> {
    const response = await this.#fetch(`${this.#api}${path}`, {
      headers: { Authorization: `Bearer ${token}` }, signal: AbortSignal.timeout(2000),
    });
    if (!response.ok) throw new Error('Gateway presence request failed');
    return response.json();
  }
}
