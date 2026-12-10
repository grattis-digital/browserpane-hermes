import { readFile } from 'node:fs/promises';
import { Agent, get } from 'node:http';

type PresenceResponse = { readonly ok: boolean; json(): Promise<unknown> };
export type PresenceFetch = (url: string, init: { readonly headers: Readonly<Record<string, string>>; readonly signal: AbortSignal }) =>
  Promise<PresenceResponse>;
export type GatewayPresenceOptions = {
  readonly fetchFn?: PresenceFetch; readonly readToken?: () => Promise<string>; readonly api?: string;
  /** Monotonic milliseconds, for how long the session list is reused. */
  readonly now?: () => number;
};

const agent = new Agent({ keepAlive: true, maxSockets: 1 });
/**
 * One loopback GET with a kept-alive connection. Asked every two seconds while the browser rests, so cheaper than the
 * global fetch; the reply is a small JSON document and is capped at 1 MiB.
 */
const loopbackGet: PresenceFetch = (url, { headers, signal }) => new Promise((resolve, reject) => {
  const request = get(url, { agent, headers, signal }, response => {
    const chunks: Buffer[] = [];
    let size = 0;
    response.on('data', (chunk: Buffer) => {
      size += chunk.length;
      if (size > 1 << 20) request.destroy(new Error('Gateway presence reply too large')); else chunks.push(chunk);
    });
    response.on('error', reject);
    response.on('end', () => {
      const status = response.statusCode ?? 0;
      resolve({ ok: status >= 200 && status < 300, json: async () => JSON.parse(Buffer.concat(chunks).toString('utf8')) });
    });
  });
  request.on('error', reject);
});

/**
 * How many viewers the gateway has connected right now, from its loopback admin API with the token the gateway
 * supervisor writes. Undefined whenever the gateway cannot tell (starting, rotating its certificate, an unexpected
 * reply): the controller then neither rests nor wakes on presence.
 *
 * This is the one place that decides what counts as a present viewer: one whose tab is visible, or which was sent
 * sound in the last seconds (`present` of the gateway's loopback `/viewer-presence`). A gateway without that route
 * is asked for every connected client of this bundle's session instead (`browser_clients`), visible or not.
 */
export class GatewayPresence {
  /** The bundle's session normally lives as long as the container; the list is still read again this often. */
  static readonly listMs = 30_000;
  readonly #fetch: PresenceFetch;
  readonly #readToken: () => Promise<string>;
  readonly #api: string;
  readonly #now: () => number;
  #sessions: { readonly ids: readonly string[]; readonly at: number } | undefined;
  /** When `/viewer-presence` last gave no count; it is then not asked again for listMs. */
  #noRouteAt: number | undefined;

  constructor({ fetchFn = loopbackGet, readToken = () => readFile('/tmp/bpane/gateway/token', 'utf8'),
    api = 'http://127.0.0.1:8932', now = () => performance.now() }: GatewayPresenceOptions = {}) {
    this.#fetch = fetchFn; this.#readToken = readToken; this.#api = api; this.#now = now;
  }

  async viewers(): Promise<number | undefined> {
    try {
      const token = (await this.#readToken()).trim();
      if (!token) return undefined;
      return await this.#present(token) ?? await this.#connectedClients(token);
    } catch { return undefined; }
  }

  /** Viewers that can see or hear the browser; undefined where the gateway has no such route or cannot tell. */
  async #present(token: string): Promise<number | undefined> {
    const now = this.#now();
    if (this.#noRouteAt !== undefined && now - this.#noRouteAt < GatewayPresence.listMs) return undefined;
    const count = await this.#count(token, '/viewer-presence', 'present').catch(() => undefined);
    this.#noRouteAt = count === undefined ? now : undefined;
    return count;
  }

  /** Connected clients over the bundle's sessions. The list is reused for a while; any doubt reads it again. */
  async #connectedClients(token: string): Promise<number | undefined> {
    const now = this.#now();
    if (!this.#sessions || now - this.#sessions.at >= GatewayPresence.listMs) {
      this.#sessions = undefined;
      const ids = await this.#bundleSessions(token);
      if (ids === undefined) return undefined;
      if (!ids.length) return 0; // none yet: the first bootstrap creates it, and the next call must see it
      this.#sessions = { ids, at: now };
    }
    let total = 0;
    for (const id of this.#sessions.ids) {
      const count = await this.#count(token, `/api/v1/sessions/${id}/status`, 'browser_clients').catch(() => undefined);
      if (count === undefined) { this.#sessions = undefined; return undefined; }
      total += count;
    }
    return total;
  }

  /** The bundle's sessions as GatewayAdmin adopts them: its label, not stopped. Normally exactly one, or none yet. */
  async #bundleSessions(token: string): Promise<string[] | undefined> {
    const list = await this.#get(token, '/api/v1/sessions');
    const sessions = list !== null && typeof list === 'object' && 'sessions' in list && Array.isArray(list.sessions) ? list.sessions : undefined;
    if (sessions === undefined || sessions.length > 64) return undefined;
    const ids: string[] = [];
    for (const session of sessions) {
      const id = this.#bundleSession(session);
      if (id === undefined) return undefined;
      if (id !== null) ids.push(id);
    }
    return ids;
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
