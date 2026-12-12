/**
 * The decode image pins Raspberry Pi's rebuild of one Chromium release, and its build refuses a base image that holds
 * another (docs/GPU_VIDEO_DECODE.md, "One profile for both images"). After a Debian security update the base image is
 * ahead of the pin until Raspberry Pi publishes its rebuild of the new release. This tells that wait apart from pins
 * that can and must be updated. It never makes a build with differing releases pass.
 *
 * - `check`: build the decode image and check it; its own guard fails on any difference.
 * - `waiting`: the base is ahead and Raspberry Pi has no rebuild of its release yet; the image cannot be built.
 * - `update`: the base is ahead and that rebuild is published; the pins must follow.
 */
export type GpuDecodePinState = 'check' | 'waiting' | 'update';

export class GpuDecodePin {
  /** The Chromium version the pin file names, as its package file spells it (no epoch). */
  static pinned(pinFile: string): string {
    const found = /^[0-9a-f]{64} {2}chromium_([^_\s]+)_arm64\.deb$/m.exec(pinFile);
    if (!found?.[1]) throw new Error('The pin file names no chromium package');
    return found[1];
  }

  /** Every version of the package `chromium` in a Debian `Packages` index. */
  static published(index: string): string[] {
    const versions: string[] = [];
    for (const stanza of index.split(/\n{2,}/)) {
      if (!/^Package: chromium$/m.test(stanza)) continue;
      const version = /^Version: (\S+)$/m.exec(stanza)?.[1];
      if (version) versions.push(version);
    }
    return versions;
  }

  /** `published` may be asked for only when the releases differ; it is not called when they agree. */
  static async state(base: string, pinned: string, published: () => Promise<readonly string[]>): Promise<GpuDecodePinState> {
    const baseRelease = GpuDecodePin.release(base);
    if (GpuDecodePin.release(pinned) === baseRelease) return 'check';
    if (GpuDecodePin.compare(GpuDecodePin.upstream(base), GpuDecodePin.upstream(pinned)) <= 0) return 'check';
    return (await published()).some(version => GpuDecodePin.release(version) === baseRelease) ? 'update' : 'waiting';
  }

  /** A version without its epoch and without Raspberry Pi's `+rptN` suffix: what the image's guard compares. */
  static release(version: string): string { return version.replace(/^\d+:/, '').replace(/\+rpt\d+$/, ''); }

  /** The four numbers of Chromium's own version. */
  private static upstream(version: string): readonly number[] {
    const found = /^(\d+)\.(\d+)\.(\d+)\.(\d+)-/.exec(GpuDecodePin.release(version));
    if (!found) throw new Error(`Not a Chromium package version: ${version}`);
    return found.slice(1).map(Number);
  }

  private static compare(left: readonly number[], right: readonly number[]): number {
    for (let index = 0; index < left.length; index++) {
      const difference = (left[index] ?? 0) - (right[index] ?? 0);
      if (difference !== 0) return difference;
    }
    return 0;
  }
}
