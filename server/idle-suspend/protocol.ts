/** Why a client asks for the browser: an MCP tool call, a download, the MCP engine's attach, or a viewer about to connect. */
export type WakeReason = 'tool' | 'download' | 'attach' | 'viewer';
/** One request line on the controller's socket. */
export type IdleSuspendRequest =
  | { readonly kind: 'hold'; readonly reason: WakeReason }
  | { readonly kind: 'wake'; readonly reason: WakeReason }
  | { readonly kind: 'status' };
/** One reply line: the browser runs (with the milliseconds a resume took, 0 when it was awake) or rests. */
export type IdleSuspendReply = { readonly kind: 'awake'; readonly resumedMs: number } | { readonly kind: 'resting' };

/**
 * The line protocol between the idle-suspend controller and its clients (the viewer server and the compact MCP
 * engine) on a private Unix socket. `hold` keeps the browser awake for as long as the client keeps the connection
 * open, so a client that dies releases its hold; `wake` and `status` are answered and closed.
 */
export class IdleSuspendProtocol {
  /** Created by the controller with the container's umask 077: only the browser user can connect. */
  static readonly socket = '/tmp/bpane/idle-suspend.sock';
  /** Present while Chromium is frozen; one frozen process ID per line, read by start.sh to resume it at shutdown. */
  static readonly marker = '/tmp/bpane/browser-resting';
  static readonly maxLine = 64;
  static readonly #reasons: readonly WakeReason[] = ['tool', 'download', 'attach', 'viewer'];

  static request(request: IdleSuspendRequest): string {
    return request.kind === 'status' ? 'status\n' : `${request.kind} ${request.reason}\n`;
  }

  /** The request in one line without its newline; undefined for anything else. */
  static parseRequest(line: string): IdleSuspendRequest | undefined {
    if (line === 'status') return { kind: 'status' };
    const [kind, reason, extra] = line.split(' ');
    if (extra !== undefined || (kind !== 'hold' && kind !== 'wake')) return undefined;
    const known = this.#reasons.find(value => value === reason);
    return known === undefined ? undefined : { kind, reason: known };
  }

  static reply(reply: IdleSuspendReply): string {
    return reply.kind === 'awake' ? `awake ${Math.max(0, Math.round(reply.resumedMs))}\n` : 'resting\n';
  }

  /** The reply in one line without its newline; undefined for anything else. */
  static parseReply(line: string): IdleSuspendReply | undefined {
    if (line === 'resting') return { kind: 'resting' };
    const match = /^awake (0|[1-9][0-9]{0,8})$/.exec(line);
    return match?.[1] === undefined ? undefined : { kind: 'awake', resumedMs: Number(match[1]) };
  }
}
