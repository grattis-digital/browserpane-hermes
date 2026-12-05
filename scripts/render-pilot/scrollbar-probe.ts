import assert from 'node:assert/strict';

type ViewerSession = { readonly connected?: boolean; getRenderDiagnostics(): { readonly backend: string } };
// Page-side view of `window` inside the serialized function; erased at runtime.
declare const window: Window & { browserpaneSession?: ViewerSession };

// Synthetic native light-theme scrollbar only. Inspect one viewer pixel column
// OUTSIDE measurement, rather than guessing platform-dependent arrow/thumb sizes.
export class ScrollbarProbe {
  static column = ({ x, top, height }: { readonly x: number; readonly top: number; readonly height: number }): number[] => {
    const session = window.browserpaneSession, canvas = document.querySelector<HTMLCanvasElement>('#screen canvas');
    if (!session?.connected || canvas?.width !== 1280 || canvas.height !== 720 ||
      ![x, top, height].every(Number.isInteger) || x < 0 || x >= 1280 || top < 0 || height <= 0 || top + height > 720) {
      throw new Error('Invalid scrollbar observation');
    }
    // The viewer reports which backend draws this canvas, so the matching context already exists.
    if (session.getRenderDiagnostics().backend !== 'webgl2') {
      return [...canvas.getContext('2d')!.getImageData(x, top, 1, height).data];
    }
    const gl = canvas.getContext('webgl2')!, raw = new Uint8Array(height * 4), pixels = new Uint8Array(raw.length);
    gl.readPixels(x, 720 - top - height, 1, height, gl.RGBA, gl.UNSIGNED_BYTE, raw);
    for (let y = 0; y < height; y++) pixels.set(raw.subarray((height - 1 - y) * 4, (height - y) * 4), y * 4);
    return [...pixels];
  };

  static locate(pixels: readonly number[], height: number): { top: number; height: number; center: number } {
    assert(Number.isInteger(height) && height > 0 && height <= 720 && pixels.length === height * 4);
    const runs: { top: number; height: number }[] = [];
    let start = -1;
    for (let y = 0; y <= height; y++) {
      const [r = NaN, g = NaN, b = NaN, a = NaN] = pixels.slice(y * 4, y * 4 + 4); // Past the last row every channel is NaN, so no comparison holds.
      const thumb = y < height && a === 255 && r >= 30 && r <= 220 && Math.abs(r - g) < 3 && Math.abs(r - b) < 3;
      if (thumb && start < 0) start = y;
      if (!thumb && start >= 0) {
        if (y - start >= 12 && y - start <= height / 4) runs.push({ top: start, height: y - start });
        start = -1;
      }
    }
    assert.equal(runs.length, 1, 'Ambiguous/missing native scrollbar thumb');
    // Exactly one run exists (asserted on the line above).
    return { ...runs[0]!, center: runs[0]!.top + runs[0]!.height / 2 };
  }
}
