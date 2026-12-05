import type { ElementHandle } from 'playwright-core';
import { PaneError } from './errors.ts';
import { RendererDeadline } from './renderer-deadline.ts';

type GuardedHandle = ElementHandle<SVGElement | HTMLElement>;

export class ElementGuard {
  readonly #handle: GuardedHandle;
  readonly #signature: string;

  constructor(handle: GuardedHandle, signature: string) { this.#handle = handle; this.#signature = signature; }
  get handle(): GuardedHandle { return this.#handle; }

  static describe = (element: Element): string | null => {
    if (!element.isConnected) return null;
    return JSON.stringify([element.tagName, element.getAttribute('role'), element.getAttribute('aria-label'),
      element.getAttribute('aria-labelledby'), element.getAttribute('href'), element.getAttribute('type'),
      element.getAttribute('name'), element.getAttribute('title'), element.textContent?.slice(0, 4096)]);
  };

  async assert(): Promise<void> {
    const current = await RendererDeadline.race(this.#handle.evaluate(ElementGuard.describe));
    if (current === null || current !== this.#signature) throw new PaneError('TARGET_CHANGED', 'Observed element changed; batch stopped. Observe again.');
  }

  async dispose(): Promise<void> { await this.#handle.dispose(); }
}
