// What the remote page reports about its synthetic video. Times are milliseconds on the page's clock from the start key.
export type VideoState = { phase: 'idle' | 'playing' | 'stopped'; end: 'stopped' | 'deadline' | 'error' | null; rejectedInputs: number;
  width: number; height: number; fps: number; windowMs: number; painted: number; presented: number; visibilityChanges: number };
// Page-side view of `window` inside the serialized function; erased at runtime.
// RenderFixture installs __renderPilot first; only the fields read here are named.
declare const window: Window & { __renderPilot?: { readonly token: string; video?: VideoState } };

// The opt-in video workload's page: on one trusted viewer key (`v`) a 960x540 <video> element plays a canvas stream that the
// page paints at 30 frames a second from a frame counter, a moving square and a changing hue; `b` (or a two-minute deadline)
// removes it again. No file, network or randomness. `painted` counts the frames the page drew into the stream and `presented`
// the frames the video element showed (requestVideoFrameCallback), both on the remote browser.
export class VideoFixture {
  static readonly KEYS = { start: 'v', stop: 'b' } as const;

  static install = ({ token }: { readonly token: string }): boolean => {
    const state = window.__renderPilot;
    if (state?.token !== token || state.video) throw new Error('Unowned/occupied video fixture');
    const WIDTH = 960, HEIGHT = 540, FPS = 30, DEADLINE_MS = 120000;
    const video: VideoState = { phase: 'idle', end: null, rejectedInputs: 0, width: WIDTH, height: HEIGHT, fps: FPS, windowMs: 0,
      painted: 0, presented: 0, visibilityChanges: 0 };
    state.video = video;
    let stop: ((end: 'stopped' | 'deadline' | 'error') => void) | null = null;
    const start = (): void => {
      const canvas = document.createElement('canvas'), context = canvas.getContext('2d');
      if (!context) throw new Error('No 2D canvas');
      canvas.width = WIDTH; canvas.height = HEIGHT;
      const stream = canvas.captureStream(FPS), element = document.createElement('video');
      element.id = 'pilot-video'; element.muted = true; element.autoplay = true; element.playsInline = true;
      element.style.cssText = `position:fixed;left:80px;top:120px;width:${WIDTH}px;height:${HEIGHT}px;z-index:9;background:#000`;
      element.srcObject = stream;
      document.body.append(element);
      const origin = performance.now();
      const visibility = (): void => { video.visibilityChanges++; };
      document.addEventListener('visibilitychange', visibility);
      let handle = 0;
      const shown = (): void => { video.presented++; handle = element.requestVideoFrameCallback(shown); };
      handle = element.requestVideoFrameCallback(shown);
      // Painted on a timer at the stream's rate, not on animation frames: the display's rate is not the video's.
      const timer = setInterval(() => {
        const n = video.painted++;
        context.fillStyle = `hsl(${n * 7 % 360} 55% 38%)`;
        context.fillRect(0, 0, WIDTH, HEIGHT);
        context.fillStyle = '#fff';
        context.fillRect(40 + n * 12 % (WIDTH - 240), 190, 160, 160);
        context.font = '48px monospace';
        context.fillText(String(n), 24, 64);
        video.windowMs = Math.round(performance.now() - origin);
        if (video.windowMs > DEADLINE_MS) stop?.('deadline');
      }, 1000 / FPS);
      stop = (end): void => {
        clearInterval(timer);
        element.cancelVideoFrameCallback(handle);
        document.removeEventListener('visibilitychange', visibility);
        for (const track of stream.getTracks()) track.stop();
        element.srcObject = null;
        element.remove();
        video.phase = 'stopped'; video.end = end; stop = null;
      };
      video.phase = 'playing';
      element.play().catch(() => stop?.('error'));
    };
    document.addEventListener('keydown', event => {
      if ((event.key !== 'v' && event.key !== 'b') || event.repeat) return;
      event.preventDefault();
      // Only a real, focused viewer key press counts; the video plays once.
      if (!event.isTrusted || !document.hasFocus()) video.rejectedInputs++;
      else if (event.key === 'v' && video.phase === 'idle') {
        try { start(); } catch { video.phase = 'stopped'; video.end = 'error'; }
      } else if (event.key === 'b' && stop) stop('stopped');
      else video.rejectedInputs++;
    });
    return true;
  };
}
