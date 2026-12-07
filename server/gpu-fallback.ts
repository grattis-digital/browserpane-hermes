import { readFile } from 'node:fs/promises';

type MarkerRead = (path: string) => Promise<string>;
export type GpuFallbackReason = 'device-stalled' | 'unknown';

/**
 * Whether this session is a GPU-configured container that started the CPU pipeline.
 * runtime/start.sh writes the marker before anything runs and removes it at every start.
 * The marker never makes a session count as a GPU session: readiness still inspects the renderer.
 */
export class GpuFallback {
  static readonly marker = '/tmp/bpane/gpu-fallback';

  /** The stable reason; `unknown` for any marker that cannot be read as one; undefined without a marker. */
  static async reason(read: MarkerRead = path => readFile(path, 'utf8')): Promise<GpuFallbackReason | undefined> {
    let text;
    try { text = await read(GpuFallback.marker); } catch (error) {
      return error instanceof Error && 'code' in error && error.code === 'ENOENT' ? undefined : 'unknown';
    }
    return text.trim() === 'device-stalled' ? 'device-stalled' : 'unknown';
  }

  /** The `/healthz` body: the usual one, with the reason appended for a fallback session. */
  static health(reason: GpuFallbackReason | undefined): string {
    return reason === undefined ? 'browserpane-hermes' : `browserpane-hermes gpu-fallback=${reason}`;
  }
}
