import assert from 'node:assert/strict';
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import type { Download, Page } from 'playwright';
import { WorkflowReportOracle, type ExpectedReport } from './workflow-report-oracle.ts';

export type ReportEvidence = {
  readonly csv: string; readonly completed: boolean; readonly filename: string; readonly requestedPeriod: string | undefined;
  readonly requests: number; readonly clicks: number; readonly trusted: boolean;
};
export type ReportDiagnostics = {
  readonly requestedPeriod: string | undefined; readonly serverRequests: number; readonly clicks: number; readonly trusted: boolean;
};
// Erased at runtime: names the state object written by the page script in #html() for the callbacks serialized by page.evaluate.
declare const window: Window & { __workflowFixture: { token: string; clicks: number; trusted: boolean; requestedPeriod?: string } };

/** Owned loopback-only report export, including deliberately misleading success cases. */
export class WorkflowReportFixture {
  readonly #token: string; #server: Server | undefined; #origin: string | undefined;
  #case: { readonly period: string; readonly fault: string } | undefined; #requests: string[] = [];
  constructor(token: string) { assert.match(token, /^[0-9a-f-]{36}$/); this.#token = token; }
  async start(): Promise<void> {
    this.#server = createServer((request, response) => this.#handle(request, response));
    // The two bangs: #server was assigned on the line above; only the closure loses that narrowing.
    await new Promise<void>((resolve, reject) => { this.#server!.once('error', reject); this.#server!.listen(0, '127.0.0.1', resolve); });
    // A listening TCP server reports an AddressInfo, never a pipe name or null.
    this.#origin = `http://127.0.0.1:${(this.#server.address() as AddressInfo).port}`;
  }
  origin(): string { assert(this.#origin); return this.#origin; }
  url(kind: string): string { assert.equal(kind, 'report'); return `${this.origin()}/${this.#token}/report`; }
  select(period: string, fault = 'none'): ExpectedReport {
    assert(WorkflowReportOracle.period(period));
    assert(['none', 'wrong-period', 'empty', 'wrong-schema', 'wrong-value'].includes(fault));
    this.#case = { period, fault }; this.#requests = [];
    return { period, rows: [1, 2, 3].map(index => ({ code: `ITEM-000${index}`, quantity: index * Number(period.slice(-2)) })) };
  }
  #handle(request: IncomingMessage, response: ServerResponse): void {
    // A request received by http.Server always carries its URL.
    const url = new URL(request.url!, 'http://fixture.invalid');
    if (request.method !== 'GET' || !this.#case) { response.writeHead(404).end(); return; }
    if (url.pathname === `/${this.#token}/report`) {
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store',
        'content-security-policy': "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'self'" });
      response.end(this.#html()); return;
    }
    if (url.pathname !== `/${this.#token}/export`) { response.writeHead(404).end(); return; }
    const period = url.searchParams.get('period');
    if (!WorkflowReportOracle.period(period)) { response.writeHead(400).end(); return; }
    this.#requests.push(period);
    const contentPeriod = this.#case.fault === 'wrong-period' ? '1999-12' : period;
    const header = this.#case.fault === 'wrong-schema' ? 'period,description,quantity' : 'period,code,quantity';
    // The bang: #case was checked at the top of this method; only the map callback loses that narrowing.
    const rows = [1, 2, 3].map(index => `${contentPeriod},ITEM-000${index},${index * Number(period.slice(-2)) + (this.#case!.fault === 'wrong-value' ? 1 : 0)}`);
    response.writeHead(200, { 'content-type': 'text/csv; charset=utf-8', 'cache-control': 'no-store',
      'content-disposition': `attachment; filename="report-${period}.csv"` });
    response.end(this.#case.fault === 'empty' ? '' : [header, ...rows, ''].join('\n'));
  }
  #html(): string {
    return `<!doctype html><meta charset="utf-8"><title>Synthetic report export</title>
      <body data-fixture="${this.#token}"><h1>Report export fixture</h1>
      <label>Reporting period<input id="period" value="2000-01"></label>
      <a id="export" href="#" download="report.csv">Export report</a><p role="status" id="status">Ready</p>
      <script>window.__workflowFixture={token:${JSON.stringify(this.#token)},clicks:0,trusted:false};
      document.getElementById('export').addEventListener('click',event=>{
        const state=window.__workflowFixture;state.clicks++;state.trusted=event.isTrusted;
        state.requestedPeriod=document.getElementById('period').value;
        document.getElementById('status').textContent='Report exported';
        event.currentTarget.href=${JSON.stringify(`/${this.#token}/export?period=`)}+encodeURIComponent(state.requestedPeriod);
      });</script>`;
  }
  async evidence(page: Page, download: Download, csv: string): Promise<ReportEvidence> {
    assert.equal(page.url(), this.url('report'));
    const state = await page.evaluate(() => ({ ...window.__workflowFixture, bodyToken: document.body.dataset.fixture }));
    assert.equal(state.token, this.#token); assert.equal(state.bodyToken, this.#token);
    return { csv, completed: await download.failure() === null, filename: download.suggestedFilename(),
      requestedPeriod: state.requestedPeriod, requests: this.#requests.length, clicks: state.clicks, trusted: state.trusted };
  }
  async diagnostics(page: Page): Promise<ReportDiagnostics> {
    assert.equal(page.url(), this.url('report'));
    const state = await page.evaluate(() => window.__workflowFixture);
    assert.equal(state.token, this.#token);
    return { requestedPeriod: state.requestedPeriod, serverRequests: this.#requests.length,
      clicks: state.clicks, trusted: state.trusted };
  }
  async close(): Promise<void> {
    if (!this.#server) return;
    const server = this.#server; this.#server = undefined;
    server.closeAllConnections(); await new Promise(resolve => server.close(resolve));
  }
}
