import WebSocket from 'ws';
import { GpuStatus } from './gpu-status.ts';
import { GpuStatusError } from './gpu-status-error.ts';
import { GpuCaptureHealth } from './gpu-capture-health.ts';

try {
  const decode = process.env.BPANE_GPU_DECODE ?? 'off';
  GpuStatusError.require(['off', 'v4l2'].includes(decode), 'GPU_VIDEO_MODE_INVALID');
  const pacing = process.env.BPANE_GPU_PRESENT_PACING ?? '0';
  GpuStatusError.require(['0', '1'].includes(pacing), 'GPU_PRESENT_PACING_INVALID');
  await new GpuStatus(fetch, WebSocket).check({ requireVideoDecode: decode === 'v4l2', requireVsync: pacing === '1' });
  if (process.env.BPANE_GPU_TAIL === '1') await new GpuCaptureHealth().check();
} catch (error) {
  console.error(`GPU readiness check failed code=${GpuStatusError.code(error)}; refusing silent software fallback`);
  process.exitCode = 1;
}
