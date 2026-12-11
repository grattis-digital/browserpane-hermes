import { CompactRuntime } from './main.ts';
import { CDP_LOST_EXIT } from '../mcp-restart.ts';
import { RuntimeSettings } from '../runtime-settings.ts';
import { IdleSuspendClient } from '../idle-suspend/client.ts';

// Runtime/start.sh has already verified loopback CDP readiness. No separate
// browser is launched and no operator-controlled endpoint is accepted here.
let stopping = false;
// A lost CDP link never recovers in this process, e.g. after the host script relaunched Chromium in place. Exit
// with a dedicated status instead of answering DISCONNECTED forever: mcp-process.js starts a new engine once CDP
// answers again, without disturbing the viewer; repeated losses end the container for a full restart.
// BPANE_IDLE_SUSPEND_AFTER_S: tool calls, downloads and the attach wake a resting browser (start.sh validated it).
const idleSuspend = RuntimeSettings.idleSuspendSeconds(process.env) > 0 ? new IdleSuspendClient() : undefined;
const runtime = await CompactRuntime.create({ idleSuspend, onDisconnected: () => {
  if (stopping) return;
  console.error('Compact MCP lost its Chromium CDP connection; exiting so the supervisor restarts it.');
  process.exit(CDP_LOST_EXIT);
} });
try { await runtime.start(); }
catch (error) { await runtime.close(); throw error; }
const stop = async () => {
  if (stopping) return;
  stopping = true;
  try { await runtime.close(); process.exitCode = 0; }
  catch { console.error('Compact MCP shutdown failed'); process.exitCode = 1; }
};
process.once('SIGTERM', () => { void stop(); });
process.once('SIGINT', () => { void stop(); });
console.log('Compact MCP v1 ready on private port 8931; Chromium is shared, not owned.');
