import { BpaneSession } from '../upstream/code/web/bpane-client/js/bpane.js';
import { DisplayController } from './display-controller.js';
import { EnhancementController } from './enhancement/enhancement-controller.js';
import { ReconnectPolicy } from './reconnect-policy.js';
import { STATUS_PING_MS, TAKEN_RETRY_MS, ViewerStatus } from './viewer-status.js';

const screen = document.querySelector<HTMLElement>('#screen')!;
const status = document.querySelector<HTMLElement>('#status')!;
const connect = document.querySelector<HTMLButtonElement>('#connect')!;
const disconnect = document.querySelector<HTMLButtonElement>('#disconnect')!;
const fullscreen = document.querySelector<HTMLButtonElement>('#fullscreen')!;
const display = new DisplayController();
const enhancement = EnhancementController.mount();
Object.defineProperty(window, 'browserpaneEnhancement', {
  value: Object.freeze({ diagnostics: () => enhancement.diagnostics() }), configurable: true,
});
let session: BpaneSession | null = null;
let desired = true;
let generation = 0;
let retry: ReturnType<typeof setTimeout> | undefined;
// While a session is connected the status line follows it: no picture yet, or a picture that is behind.
let live: { readonly session: BpaneSession; readonly wokeMs: number } | null = null;
function showStatus(): void {
  if (!live || live.session !== session) return;
  const link = live.session.getLinkStats();
  const { text, busy } = ViewerStatus.of({ batches: live.session.getTileCacheStats().batchesQueued,
    overdueMs: link.overdueMs, wokeMs: live.wokeMs });
  if (status.textContent !== text) status.textContent = text;
  status.classList.toggle('busy', busy);
  status.title = link.roundTripMs === null ? '' : `Last answer from the browser took ${Math.round(link.roundTripMs)} ms`;
}
function idleStatus(text: string): void {
  live = null; status.textContent = text; status.classList.remove('busy'); status.title = '';
}
setInterval(showStatus, 250);
const pacing = new ReconnectPolicy();

function reconnect(current: number, delayMs?: number): void {
  if (!desired || current !== generation) return;
  clearTimeout(retry);
  retry = setTimeout(() => { void attach(); }, delayMs ?? pacing.nextDelay(performance.now()));
}

async function attach(): Promise<void> {
  const current = ++generation;
  clearTimeout(retry);
  session?.disconnect();
  session = null;
  display.attach(null);
  enhancement.attach(null);
  connect.disabled = true;
  disconnect.disabled = false;
  idleStatus('Connecting…');
  if (!display.hasDrawableSpace()) {
    idleStatus('Waiting for display space…');
    reconnect(current);
    return;
  }
  try {
    const response = await fetch(new URL('bootstrap', location.href), {
      method: 'POST', signal: AbortSignal.timeout(20000),
    });
    if (!response.ok) throw new Error('Browser gateway is starting');
    // `wokeMs`: how long the resting browser took to wake for this viewer; absent or 0 when it was awake.
    // `otherViewers`: the browser is shown to one viewer at a time and another is connected; no ticket came with it.
    const { wokeMs, otherViewers, ...access } = await response.json();
    if (current !== generation || !desired) return;
    if (ViewerStatus.taken(otherViewers)) {
      idleStatus(ViewerStatus.TAKEN); status.classList.add('busy'); status.title = ViewerStatus.TAKEN_HINT;
      connect.disabled = false;
      reconnect(current, TAKEN_RETRY_MS);
      return;
    }
    let connected = false, own: BpaneSession | null = null;
    const follow = (): void => {
      if (!own || !connected || current !== generation || session !== own) return;
      live = { session: own, wokeMs: typeof wokeMs === 'number' ? wokeMs : 0 }; showStatus();
    };
    const attached = await BpaneSession.connect({
      ...access, container: screen, pingIntervalMs: STATUS_PING_MS,
      // Chrome stays at DPR 1. The viewer explicitly owns physical capture
      // size and fits it locally; HiDPI never changes shared Chrome settings.
      hiDpi: false, resizeSource: 'container', resizeAlignment: { width: 8, height: 2 },
      ...display.getConnectOptions(),
      renderBackend: 'auto', scrollCopy: true,
      audio: true, clipboard: true, fileTransfer: true,
      onDisplayStateChange: (state) => { if (current === generation) display.onDisplayStateChange(state); },
      onConnect: () => {
        if (current !== generation) return;
        pacing.connected(performance.now()); connected = true;
        // The session object exists once connect() returns; until then say only that the link is up.
        if (!live) status.textContent = 'Connected · receiving the picture…';
        follow();
      },
      onDisconnect: () => {
        if (current === generation) {
          session = null; display.attach(null);
          enhancement.attach(null);
          idleStatus('Reconnecting…'); reconnect(current);
        }
      },
      onError: () => { if (current === generation) idleStatus('Connection interrupted'); },
    });
    if (current !== generation || !desired) { attached.disconnect(); return; }
    session = attached;
    own = attached; follow();
    display.attach(attached);
    enhancement.attach(screen.querySelector('canvas'));
    Object.defineProperty(window, 'browserpaneSession', { value: session, configurable: true });
  } catch (error) {
    if (current !== generation) return;
    idleStatus(`${error instanceof Error ? error.message : String(error)} · retrying…`);
    connect.disabled = false;
    reconnect(current);
  }
}

connect.addEventListener('click', () => { desired = true; pacing.reset(); void attach(); });
disconnect.addEventListener('click', () => {
  desired = false; ++generation; clearTimeout(retry);
  session?.disconnect(); session = null;
  display.attach(null);
  enhancement.attach(null);
  idleStatus('Disconnected'); connect.disabled = false; disconnect.disabled = true;
});
fullscreen.disabled = !document.fullscreenEnabled;
fullscreen.addEventListener('click', () => {
  const change = document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen();
  change.catch((error: Error) => { display.showNotice(`Full screen unavailable: ${error.message}`); });
});
document.addEventListener('fullscreenchange', () => {
  const active = Boolean(document.fullscreenElement);
  fullscreen.textContent = active ? 'Exit full screen' : 'Full screen';
  fullscreen.setAttribute('aria-pressed', String(active));
});
// pagehide, not beforeunload: a link that turns into a download (Source) fires
// beforeunload and then leaves this page in place, which must stay connected.
window.addEventListener('pagehide', () => {
  desired = false; ++generation; clearTimeout(retry);
  enhancement.destroy(); display.destroy(); session?.disconnect();
});
// A page restored from the back/forward cache has destroyed controllers; start clean.
window.addEventListener('pageshow', (event) => { if (event.persisted) location.reload(); });
// Connectivity returned: retry now instead of waiting out the current backoff step.
window.addEventListener('online', () => { if (desired && !session) { pacing.reset(); void attach(); } });
// Shown again without a connection (Chrome froze the hidden page, which ends
// its WebTransport session): reconnect now, not when a timer that Chrome
// throttled while the page was hidden finally fires.
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'visible' && desired && !session) { pacing.reset(); void attach(); }
});
void attach();
