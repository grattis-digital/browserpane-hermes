import assert from 'node:assert/strict';
import { spawn, type ChildProcess } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { McpBaselineSession } from './mcp-baseline-session.ts';
import type { WorkflowReportFixture } from './workflow-report-fixture.ts';
import type { ExpectedReport } from './workflow-report-oracle.ts';

/** JSON printed by the workflow_runner CLI and the warm worker. Process output: every field is optional until a check asserts it. */
export type WorkflowReply = {
  readonly runId?: string; readonly digest?: string; readonly state?: string; readonly code?: string | null; readonly error?: string;
  readonly verified?: boolean; readonly cancelRequested?: boolean; readonly policyWaitMs?: number; readonly mcpCalls?: number;
  readonly pacing?: { readonly admissions?: number }; readonly active?: boolean; readonly pollAfterMs?: number;
  readonly ready?: boolean; readonly executions?: unknown[]; readonly opened?: number;
  readonly metrics?: { readonly closed?: number; readonly sameTask?: boolean };
};
/** One finished CLI process: `result` is its parsed stdout, absent exactly when a `signal` ended it. */
export type CommandOutcome = {
  readonly exitCode: number | null; readonly wallMs: number; readonly result?: WorkflowReply; readonly signal?: NodeJS.Signals;
};
export type PrepareOptions = { readonly store?: string; readonly catalog?: string; readonly pacing?: object | null };

/** Invokes the actual Python/SDK CLI against owned fixture resources only. */
export class WorkflowReplayDriver {
  readonly #python: string; readonly #root: string; readonly #session: McpBaselineSession; readonly #fixture: WorkflowReportFixture;
  readonly #signal: AbortSignal | undefined; #paths: string[] | undefined; #child: ChildProcess | undefined;
  constructor(python: string, root: string, session: McpBaselineSession, fixture: WorkflowReportFixture, signal?: AbortSignal) {
    assert(python); this.#python = python; this.#root = root; this.#session = session;
    this.#fixture = fixture; this.#signal = signal;
  }
  async prepare(expected: ExpectedReport, suffix = 'run', endpoint = this.#session.endpoint(), { store, catalog, pacing = null }: PrepareOptions = {}): Promise<string> {
    assert(/^[a-z0-9-]{1,32}$/.test(suffix));
    const directory = join(this.#root, suffix);
    await mkdir(directory, { mode: 0o700 });
    const recipe = { schema: 1, id: 'report-export', version: 1, url: this.#fixture.url('report'),
      marker: { role: 'heading', name: 'Report export fixture' }, periodTarget: { role: 'textbox', name: 'Reporting period' },
      exportTarget: { role: 'link', name: 'Export report' }, readyText: 'Report exported', verifier: 'report-csv-v1' };
    const recipePath = join(directory, 'recipe.json'), bindingsPath = join(directory, 'bindings.json');
    await writeFile(recipePath, JSON.stringify(recipe), { flag: 'wx', mode: 0o600 });
    await writeFile(bindingsPath, JSON.stringify(expected), { flag: 'wx', mode: 0o600 });
    this.#paths = ['--recipe', recipePath, '--bindings', bindingsPath, '--endpoint', endpoint,
      '--downloads', this.#session.artifactDirectory(), '--store', store ?? join(directory, 'journal'), '--pacing', 'off'];
    if (pacing !== null) {
      const pacingPath = join(directory, 'pacing.json');
      await writeFile(pacingPath, JSON.stringify(pacing), { flag: 'wx', mode: 0o600 });
      this.#paths[this.#paths.length - 1] = pacingPath;
    }
    // Test-owned review acknowledgement only. Never run this auto-approval helper on operator inputs.
    const review = await this.command('review');
    assert.equal(review.exitCode, 0);
    // The bangs below: exit code 0 (asserted) means no signal ended the CLI, so its stdout was parsed. A successful review
    // prints its digest and an approved run its ID; without them spawn() still rejects the missing argument, as before.
    assert.equal('pacing' in review.result!, pacing !== null);
    const approved = await this.command('approve', ['--digest', review.result!.digest!]);
    assert.equal(approved.exitCode, 0); assert.equal(approved.result?.state, 'approved');
    if (catalog) {
      const registered = await this.command('register', ['--run-id', approved.result.runId!, '--catalog', catalog]);
      assert.equal(registered.exitCode, 0, JSON.stringify(registered));
    }
    return approved.result.runId!;
  }
  command(op: string, args: readonly string[] = []): Promise<CommandOutcome> {
    assert(this.#paths && ['review', 'approve', 'register', 'run', 'status', 'cancel', 'reconcile', 'abandon'].includes(op));
    this.#signal?.throwIfAborted();
    return new Promise<CommandOutcome>((resolve, reject) => {
      const started = performance.now();
      // #paths was asserted on entry; only this executor closure loses that narrowing.
      const child = spawn(this.#python, ['-m', 'workflow_runner.cli', op, ...this.#paths!, ...args], {
        env: { PATH: process.env.PATH, LANG: 'C.UTF-8', PYTHONDONTWRITEBYTECODE: '1',
          PYTHONPATH: fileURLToPath(new URL('../hermes', import.meta.url)) }, stdio: ['ignore', 'pipe', 'pipe'],
      });
      this.#child = child;
      let stdout = '', stderr = '', failure: Error | undefined;
      const stop = (): void => { failure = new Error('Owned recipe CLI interrupted'); child.kill('SIGKILL'); };
      const timer = setTimeout(stop, 60000);
      this.#signal?.addEventListener('abort', stop, { once: true });
      child.stdout.on('data', chunk => { stdout += chunk; if (stdout.length > 65536) stop(); });
      child.stderr.on('data', chunk => { stderr = (stderr + chunk).slice(-4000); });
      child.once('error', error => { failure = error; });
      child.once('close', (exitCode, signal) => {
        clearTimeout(timer); this.#signal?.removeEventListener('abort', stop); this.#child = undefined;
        if (failure) { reject(failure); return; }
        if (signal) { resolve({ exitCode, signal, wallMs: performance.now() - started }); return; }
        try { resolve({ exitCode, result: JSON.parse(stdout), wallMs: performance.now() - started }); }
        catch (error) { reject(new Error(`Owned recipe CLI returned no JSON: ${stderr}`, { cause: error })); }
      });
    });
  }
  interruptOwnedChild(): void { assert(this.#child && this.#child.exitCode === null); this.#child.kill('SIGKILL'); }
}
