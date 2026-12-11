/** Stable, content-free readiness reasons. Never include raw CDP data or URLs. */
export class GpuStatusError extends Error {
  static codes = Object.freeze(['GPU_STATUS_MISSING', 'GPU_RENDERER_MISMATCH', 'GPU_SANDBOX_INACTIVE',
    'GPU_PROCESS_CRASHED', 'GPU_COMPOSITING_DISABLED', 'GPU_RASTERIZATION_DISABLED',
    'GPU_CDP_HTTP_TIMEOUT', 'GPU_CDP_HTTP_UNAVAILABLE', 'GPU_CDP_HTTP_STATUS',
    'GPU_CDP_METADATA_INVALID', 'GPU_CDP_ENDPOINT_NOT_PRIVATE', 'GPU_CDP_SOCKET_FAILED',
    'GPU_CDP_SOCKET_CLOSED', 'GPU_CDP_QUERY_TIMEOUT', 'GPU_CDP_QUERY_REJECTED',
    'GPU_CDP_RESPONSE_INVALID', 'GPU_VIDEO_DECODE_DISABLED', 'GPU_VIDEO_H264_UNAVAILABLE',
    'GPU_VIDEO_MODE_INVALID', 'GPU_PRESENT_PACING_INVALID', 'GPU_VSYNC_DISABLED', 'GPU_CHECK_FAILED', 'GPU_CAPTURE_HEALTH_SOCKET_INVALID',
    'GPU_CAPTURE_HEALTH_TIMEOUT', 'GPU_CAPTURE_UNHEALTHY', 'GPU_CAPTURE_UNAVAILABLE',
    'GPU_CAPTURE_HEALTH_TRUNCATED', 'GPU_FALLBACK_ACTIVE']);

  declare readonly code: string;
  constructor(code: string) { super(code); this.code = code; }
  static code(error: unknown): string {
    const code = typeof error === 'object' && error !== null && 'code' in error ? error.code : undefined;
    return typeof code === 'string' && this.codes.includes(code) ? code : 'GPU_CHECK_FAILED';
  }
  static require(condition: unknown, code: string): asserts condition { if (!condition) throw new GpuStatusError(code); }
}
