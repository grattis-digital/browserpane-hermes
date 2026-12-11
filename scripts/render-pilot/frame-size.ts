import assert from 'node:assert/strict';

// The config file is untrusted JSON: any field of a non-nullish value can be read as unknown.
type Fields = Readonly<Record<string, unknown>>;
export type Frame = { readonly name: string; readonly width: number; readonly height: number };

// The remote frame the pilot selects in the viewer and compares in full. Two sizes only; an absent setting is 1280x720.
export class FrameSize {
  static readonly DEFAULT: Frame = { name: '1280x720', width: 1280, height: 720 };
  static readonly LARGE: Frame = { name: '1920x1080', width: 1920, height: 1080 };
  // Their workloads, traces and summaries assert 1280x720 geometry and are not generalised.
  static readonly DEFAULT_ONLY = ['stockGpuWorkloads', 'stockGpuTrace', 'nativeDamageTrace'] as const;

  // Reads the local config. The owner validates its own copy the same way and reports a size other than the default.
  static from(config: Fields): Frame {
    const { frameSize = FrameSize.DEFAULT.name } = config;
    const frame = [FrameSize.DEFAULT, FrameSize.LARGE].find(entry => entry.name === frameSize);
    assert(frame, 'frameSize must be "1280x720" or "1920x1080"');
    const bound = FrameSize.DEFAULT_ONLY.filter(key => config[key]);
    assert(frame.name === FrameSize.DEFAULT.name || bound.length === 0, `frameSize ${frame.name} cannot mix with ${bound.join(', ')} (1280x720 only)`);
    return frame;
  }

  // The local viewer scales its canvas down unless the area under its header and status bar holds the whole frame.
  // Those take about 83 px, or about 124 px where the header wraps into two rows, so this leaves the canvas at one CSS pixel per frame pixel.
  static viewport(frame: Frame): { width: number; height: number } {
    return { width: frame.width + 120, height: frame.height + 180 };
  }

  // The resizes of the GPU lifecycle check: a 4:3 size, the other supported size, then the configured size again.
  static lifecycle(frame: Frame): [number, number][] {
    const other = frame.name === FrameSize.DEFAULT.name ? FrameSize.LARGE : FrameSize.DEFAULT;
    return [[1024, 768], [other.width, other.height], [frame.width, frame.height]];
  }
}
