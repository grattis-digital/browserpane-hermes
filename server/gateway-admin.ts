import { readFile } from 'node:fs/promises';

type BootstrapHeaders = Readonly<Record<string, string | string[] | undefined>>;
type GatewayRequest = {
  readonly method: 'GET' | 'POST'; readonly headers: Readonly<Record<string, string>>;
  readonly body?: string; readonly signal: AbortSignal;
};
type GatewayResponse = { readonly ok: boolean; readonly status: number; json(): Promise<unknown> };
export type GatewayFetch = (url: string, init: GatewayRequest) => Promise<GatewayResponse>;
export type GatewayAdminOptions = {
  readonly fetchFn?: GatewayFetch; readonly readToken?: () => Promise<string>; readonly api?: string;
  readonly gatewayUrl?: string; readonly certHashUrl?: string;
};
/** Loopback gateway API replies. The pinned gateway is trusted for these shapes; the ticket is still checked. */
type GatewaySession = { readonly id: string; readonly state?: string; readonly labels?: { readonly application?: string } };
type GatewayTicket = { readonly token_type?: string; readonly token?: string };
export type BootstrapTicket = {
  readonly gatewayUrl: string | undefined; readonly certHashUrl: string | undefined; readonly connectTicket: string;
};

export const trustedBootstrap = (headers: BootstrapHeaders, origin: string): boolean =>
  headers.origin === origin && headers['sec-fetch-site'] !== 'cross-site';

// Only adopt one static session and issue short-lived tickets; never expose the admin token.
export class GatewayAdmin {
  declare readonly fetchFn: GatewayFetch;
  declare readonly readToken: () => Promise<string>;
  declare readonly api: string;
  declare readonly gatewayUrl: string | undefined;
  declare readonly certHashUrl: string | undefined;
  declare queue: Promise<unknown>;
  declare token?: string;
  declare sessionId?: string | null;

  constructor({ fetchFn = fetch, readToken = () => readFile('/tmp/bpane/gateway/token', 'utf8'),
    api = 'http://127.0.0.1:8932', gatewayUrl, certHashUrl }: GatewayAdminOptions = {}) {
    Object.assign(this, { fetchFn, readToken, api, gatewayUrl, certHashUrl });
    this.queue = Promise.resolve();
  }
  /**
   * Viewers connected to the gateway right now, visible or hidden, from its loopback `/viewer-presence` (which takes no
   * token); undefined when the gateway cannot tell. Where the gateway admits one viewer, any count above 0 means that
   * the next one is refused. A viewer that reconnects closes its old connection a moment before it asks, and the
   * gateway may still count it: a count above 0 is read again, twice at most, before it is believed.
   */
  async connectedViewers(recheckMs = 250): Promise<number | undefined> {
    for (let attempt = 0; ; attempt++) {
      const viewers = await this.viewerCount();
      if (!viewers || attempt >= 2) return viewers;
      await new Promise(resolve => setTimeout(resolve, recheckMs));
    }
  }
  private async viewerCount(): Promise<number | undefined> {
    try {
      const response = await this.fetchFn(`${this.api}/viewer-presence`, { method: 'GET', headers: {}, signal: AbortSignal.timeout(2000) });
      if (!response.ok) return undefined;
      const reply = await response.json();
      const viewers: unknown = reply !== null && typeof reply === 'object' && 'viewers' in reply ? reply.viewers : undefined;
      return typeof viewers === 'number' && Number.isSafeInteger(viewers) && viewers >= 0 ? viewers : undefined;
    } catch { return undefined; }
  }
  bootstrap(): Promise<BootstrapTicket> {
    const operation = this.queue.then(() => this.issueTicket());
    this.queue = operation.catch(() => {});
    return operation;
  }
  async issueTicket(): Promise<BootstrapTicket> {
    const token = (await this.readToken()).trim();
    if (!token) throw new Error('Gateway is starting');
    const request = async <Reply>(path: string, body?: unknown): Promise<Reply> => {
      const response = await this.fetchFn(`${this.api}${path}`, {
        method: body === undefined ? 'GET' : 'POST',
        headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
        signal: AbortSignal.timeout(15000),
      });
      if (!response.ok) throw new Error(`Gateway request failed (${response.status})`);
      // Trusted-shape boundary: validating here would change the failure this code reports today.
      return response.json() as Promise<Reply>;
    };
    if (this.token !== token || !this.sessionId) {
      this.sessionId = null;
      this.token = token;
      const { sessions } = await request<{ readonly sessions: readonly GatewaySession[] }>('/api/v1/sessions');
      let session = sessions.find((item) => item.labels?.application === 'browserpane-hermes' && item.state !== 'stopped');
      if (!session) session = await request<GatewaySession>('/api/v1/sessions', {
        labels: { application: 'browserpane-hermes' }, idle_timeout_sec: 3153600000,
      });
      this.sessionId = session.id;
    }
    const ticket = await request<GatewayTicket>(`/api/v1/sessions/${this.sessionId}/access-tokens`, {});
    if (ticket.token_type !== 'session_connect_ticket' || !ticket.token) throw new Error('Invalid gateway ticket');
    return { gatewayUrl: this.gatewayUrl, certHashUrl: this.certHashUrl, connectTicket: ticket.token };
  }
}
