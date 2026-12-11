import WebSocket from 'ws';
import { GpuStatus } from './gpu-status.ts';
import { GpuStatusError } from './gpu-status-error.ts';
import { GpuCaptureHealth } from './gpu-capture-health.ts';
import { GpuFallback } from './gpu-fallback.ts';

try {
  // A session that started the CPU pipeline on a stalled GPU device is healthy, and is never a GPU session.
  GpuStatusError.require(await GpuFallback.reason() === undefined, 'GPU_FALLBACK_ACTIVE');
  const decode = process.env.BPANE_GPU_DECODE ?? 'off';
  GpuStatusError.require(['off', 'v4l2'].includes(decode), 'GPU_VIDEO_MODE_INVALID');
  const pacing = process.env.BPANE_GPU_PRESENT_PACING ?? '0';
  GpuStatusError.require(['0', '1'].includes(pacing), 'GPU_PRESENT_PACING_INVALID');
  await new GpuStatus(fetch, WebSocket).check({ requireVideoDecode: decode === 'v4l2', requireVsync: pacing === '1' });
  if (process.env.BPANE_GPU_TAIL === '1') await new GpuCaptureHealth().check();
} catch (error) {
  const code = GpuStatusError.code(error);
  console.error(code === 'GPU_FALLBACK_ACTIVE'
    ? `GPU readiness check failed code=${code}; this session runs in software rendering (BPANE_GPU_FALLBACK in the container log)`
    : `GPU readiness check failed code=${code}; refusing silent software fallback`);
  process.exitCode = 1;
}
