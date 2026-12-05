import assert from 'node:assert/strict';
import type { AddressInfo } from 'node:net';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
import type { Transport } from '@modelcontextprotocol/sdk/shared/transport.js';
import { CompactMcpHttpServer } from '../server/compact/http-server.ts';
import type { CompactEngineFixture, CompactTextReply, CompactValues } from './compact-engine-fixture.ts';

// Erased at runtime: a counter the synthetic page defines for the callback serialized by page.evaluate.
declare const window: Window & { httpFlowClicks?: number };

/** Actual HTTP/MCP clients against only the caller-owned disposable Chromium. */
export class CompactTabChecks {
  static async run(fixture: CompactEngineFixture): Promise<void> {
    const clients: Client[] = [];
    const server = new CompactMcpHttpServer({ host: '127.0.0.1', port: 0, allowedHosts: [],
      createSession: () => fixture.session().engine });
    try {
      // A listening TCP server reports an AddressInfo, never a pipe name or null.
      const { port } = await server.start() as AddressInfo;
      server.allowedHosts.add(`127.0.0.1:${port}`);
      const connect = async () => {
        const client = new Client({ name: 'synthetic-tab-reuse', version: '1' });
        clients.push(client);
        const transport = new StreamableHTTPClientTransport(new URL(`http://127.0.0.1:${port}/mcp`));
        // The SDK class declares `get sessionId(): string | undefined`, which exactOptionalPropertyTypes
        // rejects against Transport's `sessionId?: string`; it is the SDK's own Transport implementation.
        await client.connect(transport as Transport);
        assert.equal((await client.listTools()).tools.length, 6);
        return { client, transport };
      };
      // The one place an MCP result is typed here: the SDK client returns a union with its legacy result shape, and
      // the engine's JSON (always the first content item, hence the bang) is read as the success envelope of the
      // called tool. Reading a field that a failed call lacks fails the check, as before.
      const call = async <Name extends keyof CompactValues>(client: Client, name: Name, args: Record<string, unknown> = {}): Promise<CompactValues[Name]> =>
        JSON.parse((await client.callTool({ name, arguments: args }) as CompactTextReply).content[0]!.text);
      const a = await connect(), b = await connect();
      const initial = await call(a.client, 'pane_view');
      assert(initial.view && initial.tab);
      const page = await fixture.reset('<button id="http-flow">HTTP flow</button><p role="status"></p><script>window.httpFlowClicks=0;document.getElementById("http-flow").onclick=()=>{window.httpFlowClicks++;document.querySelector("[role=status]").textContent="HTTP done";};</script>');
      const flow = await call(a.client, 'pane_flow', { lease: initial.lease, request: 1, observe: 'none',
        stages: [{ steps: [{ op: 'click', target: { role: 'button', name: 'HTTP flow' } }],
          wait: { text: 'HTTP done', timeoutMs: 1000 } }] });
      assert.equal(flow.completed, 1); assert.equal(flow.stages, 1);
      assert.equal(await page.evaluate(() => window.httpFlowClicks), 1);
      await fixture.waitForTabs(1);
      const refused = await call(a.client, 'pane_act', { lease: initial.lease, request: 2,
        steps: [{ op: 'new', url: 'about:blank' }] });
      assert.equal(refused.error?.code, 'TAB_REQUIRED'); assert.equal(refused.completed, 0);
      assert.equal(refused.mayHaveActed, undefined); await fixture.waitForTabs(1);
      const anchor = await call(a.client, 'pane_view');
      const capped = await call(a.client, 'pane_act', { lease: anchor.lease, request: 3,
        tab: anchor.tab, view: anchor.view, steps: [{ op: 'new' }] });
      assert.equal(capped.error?.code, 'TAB_LIMIT'); await fixture.waitForTabs(1);
      const created = await fixture.openPage(); // Existing human tabs remain manageable.
      assert.notEqual(created.tab, initial.tab);
      await fixture.waitForTabs(2);
      for (let request = 4; request <= 6; request++) {
        const view = await call(a.client, 'pane_view');
        assert.equal(view.tab, initial.tab);
        const navigated = await call(a.client, 'pane_act', { lease: view.lease, request, tab: view.tab, view: view.view,
          steps: [{ op: 'navigate', url: 'about:blank' }] });
        assert.equal(navigated.completed, 1); assert.equal(navigated.tab, initial.tab);
        assert.equal((await call(b.client, 'pane_view')).tab, initial.tab);
        await fixture.waitForTabs(2);
      }
      const listed = (await call(b.client, 'pane_tabs')).tabs;
      assert.deepEqual(listed.filter(tab => tab.default).map(tab => tab.tab), [initial.tab]);
      await a.transport.terminateSession();
      const replacement = await connect(), fresh = await call(replacement.client, 'pane_view');
      assert.equal(fresh.tab, initial.tab); assert.notEqual(fresh.lease, initial.lease);
      await fixture.waitForTabs(2);
      const expired = await call(replacement.client, 'pane_act', { lease: initial.lease, request: 1,
        steps: [{ op: 'new' }] });
      assert.equal(expired.error?.code, 'STALE_SESSION');
      const closed = await call(replacement.client, 'pane_act', { lease: fresh.lease, request: 1,
        tab: fresh.tab, view: fresh.view, steps: [{ op: 'close' }] });
      assert.equal(closed.completed, 1); await fixture.waitForTabs(1);
      assert.equal((await call(replacement.client, 'pane_view')).tab, created.tab);
      assert.equal((await call(b.client, 'pane_view')).tab, created.tab);
      const stale = await call(replacement.client, 'pane_act', { lease: fresh.lease, request: 2,
        tab: fresh.tab, view: fresh.view, steps: [{ op: 'navigate', url: 'about:blank' }] });
      assert.equal(stale.error?.code, 'UNKNOWN_TAB');
      await fixture.waitForTabs(1);
    } finally {
      await Promise.all(clients.map(client => client.close()));
      await server.close();
    }
  }
}
