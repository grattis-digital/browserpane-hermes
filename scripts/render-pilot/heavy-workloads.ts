import assert from 'node:assert/strict';
import type { Page } from 'playwright-core';
import { RenderOracle, type FixtureState, type OracleMatch, type ResourceDelta } from './oracle.ts';
import { ViewerPipelineMetrics } from '../viewer-pipeline-metrics.ts';
import { ViewerInputProbe } from '../viewer-input-probe.ts';
import { PilotTab } from './single-tab.ts';
import { BatchCadence } from './batch-cadence.ts';
import { HeavySummary, type HeavyDelivery, type HeavyProducer, type HeavyRates, type HeavyRaw } from './heavy-summary.ts';
import type { Frame } from './frame-size.ts';

type WorkloadRpc = { call(op: 'sample' | 'inspect' | 'pixels'): Promise<unknown> };
type HeavyOwner = { readonly token: string; readonly tabState: unknown; readonly frame: Frame };
// Filled in as the workload proceeds, so a failed workload keeps what it had recorded.
export type HeavyPhase = { name: string; key: string; before?: FixtureState; after?: FixtureState; resources?: ResourceDelta;
  pipeline?: ReturnType<ViewerPipelineMetrics['observe']>; cadence?: unknown; producer?: HeavyProducer; producerRaw?: HeavyRaw; delivery?: HeavyDelivery;
  rates?: HeavyRates; oracle?: OracleMatch; staticFrameRestored?: boolean; scope: string };

// Finite workloads that are expensive for a software renderer, started by real viewer keys on the one synthetic tab.
// They report how many frames the remote page produced and how many tile batches reached the viewer: no latency.
export class HeavyWorkloads {
  static readonly WORKLOADS = [{ name: 'layers', key: 'h' }, { name: 'canvas', key: 'j' },
    { name: 'repaint', key: 'k' }, { name: 'scroll', key: 'l' }] as const;
  static readonly WINDOW_MS = 3000; // The page-side window of the three timed workloads.
  static readonly TAIL_MS = 600; // Input travel, page preparation and removal, inside the resource interval.
  static readonly SCROLL_LEAD_MS = 1000; // The page builds and decodes its content before the first wheel input.
  static readonly SCROLL_TAIL_MS = 900; // The page waits 700 ms without movement before it restores itself.
  static readonly WHEEL_STEPS = 100;
  static readonly SCOPE = 'One finite heavy workload. resources spans the start key (scroll: the first wheel input) to under a second '
    + 'after the input ends, so mean CPU is diluted by preparation and removal and memory is an endpoint, not a peak. pipeline spans the '
    + 'whole workload and its settling. producer is the remote page\'s own frame record. The oracle runs after the page removed the workload.';

  // Sustained wheel input for about three seconds: down, down, back up, down. The viewer turns every 60 px into one
  // scroll step, so these deltas give an irregular but fixed series of zero, one or two steps per input.
  static wheelDelta(step: number): number {
    assert(Number.isInteger(step) && step >= 0 && step < HeavyWorkloads.WHEEL_STEPS);
    // The index is always within the eight entries.
    return [60, 120, 30, 90, 60, 150, 30, 60][step % 8]! * (Math.floor(step / 25) % 3 === 2 ? -1 : 1);
  }

  // Reads the page's record into the phase. A record that cannot be read is kept as bounded text, so the failure can be diagnosed.
  static producer(phase: HeavyPhase, heavy: unknown): HeavyProducer {
    try { return phase.producer = HeavySummary.producer(HeavySummary.run(heavy, phase.name)); }
    catch (error) { phase.producerRaw = HeavySummary.raw(heavy, phase.name); throw error; }
  }

  static async run(page: Page, rpc: WorkloadRpc, owner: HeavyOwner, output: HeavyPhase[] = []): Promise<HeavyPhase[]> {
    const rect = await page.locator('#screen canvas').first().boundingBox();
    assert(rect && Math.abs(rect.width - owner.frame.width) < .1 && Math.abs(rect.height - owner.frame.height) < .1,
      'The viewer does not show the frame at one CSS pixel per frame pixel');
    const geometry = RenderOracle.fixture(await rpc.call('inspect'));
    PilotTab.assertSame(owner.tabState, geometry.tabState);
    // The pointer rests over page content for every workload, so the static frame can be compared before and after.
    await page.mouse.move(rect.x + 600, rect.y + geometry.top + 300);
    await page.evaluate(ViewerInputProbe.flushHostInput);
    let settled = (await RenderOracle.checkpoint(page, rpc, owner.frame)).sha256;
    const changed: string[] = [];
    for (const { name, key } of HeavyWorkloads.WORKLOADS) {
      const phase: HeavyPhase = { name, key, scope: HeavyWorkloads.SCOPE };
      output.push(phase);
      const initial = RenderOracle.fixture(await rpc.call('inspect'));
      phase.before = initial;
      PilotTab.assertSame(owner.tabState, initial.tabState);
      HeavySummary.settled(initial.heavy, name);
      assert(initial.focused, 'Heavy workload needs the focused fixture');
      const metrics = new ViewerPipelineMetrics();
      metrics.observe(await page.evaluate(RenderOracle.snapshot));
      await page.evaluate(BatchCadence.arm, owner.token);
      let before = RenderOracle.sample(await rpc.call('sample'));
      await page.keyboard.press(key);
      if (name === 'scroll') {
        // Wheel input that precedes the page's window would deliver batches the window does not count.
        await page.waitForTimeout(HeavyWorkloads.SCROLL_LEAD_MS);
        before = RenderOracle.sample(await rpc.call('sample'));
        for (let step = 0; step < HeavyWorkloads.WHEEL_STEPS; step++) {
          await page.mouse.wheel(0, HeavyWorkloads.wheelDelta(step));
          await page.waitForTimeout(24);
        }
      } else await page.waitForTimeout(HeavyWorkloads.WINDOW_MS);
      await page.waitForTimeout(name === 'scroll' ? HeavyWorkloads.SCROLL_TAIL_MS : HeavyWorkloads.TAIL_MS);
      phase.resources = RenderOracle.delta(before, RenderOracle.sample(await rpc.call('sample')));
      await page.evaluate(ViewerInputProbe.flushHostInput);
      await page.waitForTimeout(550);
      phase.cadence = await page.evaluate(BatchCadence.collect, owner.token);
      phase.pipeline = metrics.observe(await page.evaluate(RenderOracle.snapshot));
      const after = RenderOracle.fixture(await rpc.call('inspect'));
      phase.after = after;
      PilotTab.assertSame(owner.tabState, after.tabState);
      const producer = HeavyWorkloads.producer(phase, after.heavy);
      phase.delivery = HeavySummary.delivery(phase.cadence);
      assert.deepEqual([...producer.invalid, ...phase.delivery.invalid], [], name + ' workload is not a valid sample');
      phase.rates = HeavySummary.rates(producer, phase.pipeline);
      assert(after.scrollY === initial.scrollY && after.sequence === initial.sequence && after.trusted === initial.trusted,
        name + ' workload changed the static fixture state');
      phase.oracle = await RenderOracle.checkpoint(page, rpc, owner.frame);
      // The settled frame must equal the one before this workload. Later workloads still run, so their records are kept.
      phase.staticFrameRestored = phase.oracle.sha256 === settled;
      if (!phase.staticFrameRestored) changed.push(name);
      settled = phase.oracle.sha256;
      console.log(JSON.stringify({ stage: 'heavy-workload', name, rates: phase.rates, producer: { ...producer, scroll: undefined },
        resources: phase.resources, staticFrameRestored: phase.staticFrameRestored }));
    }
    assert.deepEqual(changed, [], 'Heavy workloads did not return to the previous static frame');
    return output;
  }
}
