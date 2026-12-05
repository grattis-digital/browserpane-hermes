import { GpuStatusError } from './gpu-status-error.ts';

/** Untrusted CDP SystemInfo.getInfo().gpu. Any JSON value can be read through these optional fields; every leaf is checked before use. */
export type GpuInfo = {
  readonly auxAttributes?: { readonly glRenderer?: unknown; readonly sandboxed?: unknown; readonly processCrashCount?: unknown } | null;
  readonly featureStatus?: { readonly gpu_compositing?: unknown; readonly rasterization?: unknown; readonly video_decode?: unknown } | null;
  readonly videoDecoding?: unknown;
} | null | undefined;
type Resolution = { readonly width?: unknown; readonly height?: unknown } | null;
type VideoProfile = { readonly profile?: unknown; readonly minResolution?: Resolution; readonly maxResolution?: Resolution } | null | undefined;
type Size = { readonly width: number; readonly height: number };
export type GpuVideoReadiness = { readonly h264Profiles: 'unreported' | 'advertised'; readonly playbackVerified: false };

/** Backend readiness only: actual playback needs per-player Media evidence. */
export class GpuVideoStatus {
  static validate(gpu: GpuInfo): GpuVideoReadiness {
    const decode = gpu?.featureStatus?.video_decode;
    GpuStatusError.require(typeof decode === 'string' && ['enabled', 'enabled_force'].includes(decode),
      'GPU_VIDEO_DECODE_DISABLED');
    const profiles = gpu?.videoDecoding;
    GpuStatusError.require(Array.isArray(profiles) && profiles.length <= 256,
      'GPU_VIDEO_H264_UNAVAILABLE');
    // Pi's modern V4L2 pipeline can decode H.264 while the legacy CDP profile
    // list is empty. Treat this as unreported, never as verified support.
    if (profiles.length === 0) return { h264Profiles: 'unreported', playbackVerified: false };
    const usable = profiles.some((profile: VideoProfile) => {
      if (!profile || typeof profile.profile !== 'string') return false;
      const name = profile.profile.replace(/[^a-z0-9]/gi, '').toLowerCase();
      if (!['h264baseline', 'h264main', 'h264high', 'h264profilebaseline',
        'h264profilemain', 'h264profilehigh'].includes(name)) return false;
      const min = profile.minResolution, max = profile.maxResolution;
      return [min?.width, min?.height, max?.width, max?.height]
        .every(value => typeof value === 'number' && Number.isSafeInteger(value) && value > 0) &&
        // every() above proved both resolutions and their positive integer sizes.
        (min as Size).width <= 1280 && (min as Size).height <= 720 && (max as Size).width >= 1280 && (max as Size).height >= 720;
    });
    GpuStatusError.require(usable, 'GPU_VIDEO_H264_UNAVAILABLE');
    return { h264Profiles: 'advertised', playbackVerified: false };
  }
}
