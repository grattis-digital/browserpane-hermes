import assert from 'node:assert/strict';

export type TabState = { readonly count: 1; readonly targetId: string };
// Untrusted CDP/RPC JSON: these optional fields can be read from any non-nullish value.
type TabEvidence = { readonly type?: unknown; readonly url?: unknown; readonly targetId?: unknown; readonly count?: unknown };
const present = (value: unknown): value is TabEvidence => value !== null && value !== undefined;

// Read-only policy: reuse the sole startup fixture tab, never create a fallback
// or close unexpected tabs to hide their resource impact on a measurement.
export class PilotTab {
  static inspect(targetInfos: unknown): TabState {
    assert(Array.isArray(targetInfos) && targetInfos.every(present), 'Missing browser targets');
    const pages = targetInfos.filter(target => target.type === 'page');
    assert.equal(pages.length, 1, 'Test must retain one browser tab');
    assert.equal(pages[0]?.url, 'about:blank', 'Never operate on a website');
    assert(typeof pages[0]?.targetId === 'string' && pages[0].targetId.length > 0, 'Missing tab identity');
    return { count: 1, targetId: pages[0].targetId };
  }

  static assertSame(expected: unknown, actual: unknown): void {
    assert(present(expected) && expected.count === 1 && typeof expected.targetId === 'string' && expected.targetId.length > 0, 'Missing initial tab evidence');
    assert.deepEqual(actual, expected, 'The sole test tab changed');
  }
}
