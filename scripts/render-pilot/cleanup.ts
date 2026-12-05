type CleanupRpc = { call(op: 'finish'): Promise<unknown>; close(): Promise<{ readonly code: number | null }> };
type ViewerBrowser = { close(): Promise<unknown> };
export type CleanupResult = { cleanup?: unknown; cleanupError?: string; ownerExit?: { readonly code: number | null };
  ownerExitError?: string; viewerCleanupError?: string; ok?: boolean };
// The remote 'finish' reply is untrusted JSON: this optional field can be read from any non-nullish value.
type FinishReply = { readonly cleaned?: unknown };
const present = (value: unknown): value is FinishReply => value !== null && value !== undefined;
const message = (error: unknown): string => error instanceof Error ? error.message : String(error);

// Remote watchdog lifetime must not depend on local browser shutdown speed.
export class RenderPilotCleanup {
  static async run(rpc: CleanupRpc, browser: ViewerBrowser | undefined): Promise<CleanupResult> {
    const result: CleanupResult = {};
    try { result.cleanup = await rpc.call('finish'); }
    catch (error) { result.cleanupError = message(error); }
    try { result.ownerExit = await rpc.close(); }
    catch (error) { result.ownerExitError = message(error); }
    try { await browser?.close(); }
    catch (error) { result.viewerCleanupError = message(error); }
    result.ok = present(result.cleanup) && result.cleanup.cleaned === true && result.ownerExit?.code === 0
      && !result.cleanupError && !result.ownerExitError && !result.viewerCleanupError;
    return result;
  }
}
