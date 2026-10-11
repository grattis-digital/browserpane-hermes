import assert from 'node:assert/strict';
import { CompactEngineFixture } from './compact-engine-fixture.mjs';

const fixture = new CompactEngineFixture();
try {
  await fixture.start({ maxTabs: 2 });
  const session = fixture.session();
  const anchor = await fixture.view(session);
  const created = await fixture.act(session, anchor, [{ op: 'new' }], { observe: 'none' });
  assert.equal(created.isError, false, JSON.stringify(created));
  assert.equal(created.completed, 1);
  assert.notEqual(created.tab, anchor.tab);
  await fixture.waitForTabs(2);
  const tabs = await fixture.call(session, 'pane_tabs');
  assert.equal(tabs.tabs.length, 2);
  assert.equal(tabs.tabs.find(tab => tab.default)?.tab, anchor.tab);
  const denied = await fixture.act(session, anchor, [{ op: 'new' }], { observe: 'none' });
  assert.equal(denied.error.code, 'TAB_LIMIT');
  await fixture.waitForTabs(2);
  const added = await fixture.view(session, { tab: created.tab });
  const closed = await fixture.act(session, added, [{ op: 'close' }], { observe: 'none' });
  assert.equal(closed.completed, 1, JSON.stringify(closed));
  await fixture.waitForTabs(1);
  console.log('Disposable Chromium: anchored same-window tab, cap, and close passed');
} finally {
  await fixture.close();
}
