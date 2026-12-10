import assert from 'node:assert/strict';
import type { Page } from 'playwright-core';
import { RenderOracle, type ResourceDelta } from './oracle.ts';
import { PilotTab } from './single-tab.ts';
import { VideoFixture, type VideoState } from './video-fixture.ts';

type WorkloadRpc = { call(op: 'sample' | 'inspect'): Promise<unknown> };
// `now` is the controller's clock in milliseconds; a test supplies its own.
type VideoOwner = { readonly token: string; readonly tabState: unknown; readonly now?: () => number };
type Counters = Readonly<Record<string, unknown>>;
/** The viewer's own video counters, read in the viewer page; what a viewer build does not report is null. */
export type ViewerVideoCounters = { session: Counters | null; presentation: Counters | null; drops: Counters | null };
/** Differences over the window: the page's two counters and every numeric viewer counter, prefixed by its group. */
export type VideoCounts = { page: { painted: number; presented: number }; viewer: Record<string, number | null> };
export type VideoPhase = { name: 'video'; key: string; stopKey: string; windowMs: number; scope: string;
  before?: ViewerVideoCounters; after?: ViewerVideoCounters; pageBefore?: VideoState; pageAfter?: VideoState;
  counts?: VideoCounts; perSecond?: Record<string, number | null>; resources?: ResourceDelta };
// Page-side view of the viewer's `window` inside the serialized function; erased at runtime.
type VideoSession = { getSessionStats?(): { video?: Counters }; getVideoPresentationStats?(): Counters; getVideoDropStats?(): Counters };
declare const window: Window & { browserpaneSession?: VideoSession };

const readable = (value: unknown): value is Counters => value !== null && typeof value === 'object';

// The opt-in video workload, after every other workload of a run: one synthetic video plays in the remote tab for a fixed
// window and the report holds what each end counted over it. It reads no host or worker log: those lines are the operator's.
export class VideoWorkload {
  static readonly WINDOW_MS = 30000;
  static readonly START_WAIT_MS = 5000;
  static readonly SCOPE = 'One synthetic 960x540 canvas-stream video at 30 frames a second in the remote tab, for windowMs after it '
    + 'started playing. counts.page: frames the remote page painted into the stream and frames its video element presented. counts.viewer: '
    + 'differences of the viewer\'s own counters over the same window: session.* (datagrams received, chunks submitted to the decoder as '
    + 'decodedFrames, droppedFrames), presentation.* (decoder outputs, texture commits, superseded and rejected frames) and, where the viewer '
    + 'build reports them, drops.* (NAL units reassembled or abandoned and why encoded video was dropped). perSecond divides counts by the '
    + 'window. The numbers say where frames were counted on this run; they carry no target and no verdict. Whether the video '
    + 'took the video path at all depends on the host\'s mode and settings, which the host and worker log, not this report.';

  static report(): VideoPhase {
    return { name: 'video', key: VideoFixture.KEYS.start, stopKey: VideoFixture.KEYS.stop, windowMs: VideoWorkload.WINDOW_MS, scope: VideoWorkload.SCOPE };
  }

  // Runs in the viewer page: every counter the viewer reports about video, as plain JSON.
  static counters = (): ViewerVideoCounters => {
    const session = window.browserpaneSession;
    const plain = (value: unknown): Counters | null => value && typeof value === 'object' ? JSON.parse(JSON.stringify(value)) : null;
    return { session: plain(session?.getSessionStats?.().video), presentation: plain(session?.getVideoPresentationStats?.()),
      drops: plain(session?.getVideoDropStats?.()) };
  };

  // The remote page's video record, checked; reports keep the same object.
  static state(value: unknown): VideoState {
    assert(readable(value) && typeof value.phase === 'string' && ['painted', 'presented', 'rejectedInputs', 'windowMs']
      .every(key => typeof value[key] === 'number'), 'Malformed video fixture state');
    return value as VideoState; // Every field read from VideoState was checked above.
  }

  // Numeric leaves of a counter group, flattened as `group.name` or `group.inner.name`.
  static flatten(prefix: string, value: unknown, into: Record<string, number> = {}): Record<string, number> {
    if (typeof value === 'number' && Number.isFinite(value)) into[prefix] = value;
    else if (readable(value)) for (const [key, inner] of Object.entries(value)) VideoWorkload.flatten(`${prefix}.${key}`, inner, into);
    return into;
  }

  // After minus before for every counter either side reports; a counter one side lacks is null. Times are not counters.
  static delta(before: ViewerVideoCounters, after: ViewerVideoCounters): Record<string, number | null> {
    const flat = (counters: ViewerVideoCounters): Record<string, number> => ({ ...VideoWorkload.flatten('session', counters.session),
      ...VideoWorkload.flatten('presentation', counters.presentation), ...VideoWorkload.flatten('drops', counters.drops) });
    const start = flat(before), end = flat(after), out: Record<string, number | null> = {};
    for (const key of [...new Set([...Object.keys(start), ...Object.keys(end)])].sort()) {
      if (/AtMs$|GapMs$/.test(key)) continue;
      out[key] = key in start && key in end ? end[key]! - start[key]! : null;
    }
    return out;
  }

  static rates(counts: VideoCounts, seconds: number): Record<string, number | null> {
    assert(seconds > 0);
    const rate = (value: number | null): number | null => value === null ? null : Math.round(value / seconds * 100) / 100;
    return Object.fromEntries([['page.painted', counts.page.painted], ['page.presented', counts.page.presented],
      ...Object.entries(counts.viewer)].map(([key, value]) => [key, rate(value as number | null)]));
  }

  static async inspect(rpc: WorkloadRpc, owner: VideoOwner): Promise<VideoState> {
    const fixture = RenderOracle.fixture(await rpc.call('inspect'));
    PilotTab.assertSame(owner.tabState, fixture.tabState);
    // An owned directory from before this workload installs no video fixture and reports none.
    assert(fixture.video !== undefined && fixture.video !== null,
      'The remote tab has no video fixture: copy video-fixture.ts, cdp.ts, fixture.ts and owner.py into the owned code/ directory');
    return VideoWorkload.state(fixture.video);
  }

  static async until(page: Page, rpc: WorkloadRpc, owner: VideoOwner, done: (state: VideoState) => boolean, what: string): Promise<VideoState> {
    const now = owner.now ?? ((): number => performance.now());
    for (const started = now(); ;) {
      const state = await VideoWorkload.inspect(rpc, owner);
      if (done(state)) return state;
      assert(now() - started < VideoWorkload.START_WAIT_MS, 'The remote video did not ' + what);
      await page.waitForTimeout(100);
    }
  }

  static async run(page: Page, rpc: WorkloadRpc, owner: VideoOwner, phase: VideoPhase = VideoWorkload.report()): Promise<VideoPhase> {
    assert.equal((await VideoWorkload.inspect(rpc, owner)).phase, 'idle', 'The video fixture is not idle');
    await page.keyboard.press(phase.key);
    // A second of playing lets the host find the region and the viewer receive its first keyframe before the window opens.
    await VideoWorkload.until(page, rpc, owner, state => state.phase !== 'idle' && state.painted > 0, 'start playing');
    await page.waitForTimeout(1000);
    phase.pageBefore = await VideoWorkload.inspect(rpc, owner);
    phase.before = await page.evaluate(VideoWorkload.counters);
    const start = RenderOracle.sample(await rpc.call('sample'));
    await page.waitForTimeout(phase.windowMs);
    phase.after = await page.evaluate(VideoWorkload.counters);
    phase.resources = RenderOracle.delta(start, RenderOracle.sample(await rpc.call('sample')));
    phase.pageAfter = await VideoWorkload.inspect(rpc, owner);
    await page.keyboard.press(phase.stopKey);
    await VideoWorkload.until(page, rpc, owner, state => state.phase === 'stopped', 'stop');
    assert.equal(phase.pageAfter.phase, 'playing', 'The remote video ended inside the window: ' + String(phase.pageAfter.end));
    phase.counts = { page: { painted: phase.pageAfter.painted - phase.pageBefore.painted, presented: phase.pageAfter.presented - phase.pageBefore.presented },
      viewer: VideoWorkload.delta(phase.before, phase.after) };
    phase.perSecond = VideoWorkload.rates(phase.counts, phase.resources.seconds);
    console.log(JSON.stringify({ stage: 'video', counts: phase.counts, perSecond: phase.perSecond }));
    return phase;
  }
}
