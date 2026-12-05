import { PaneError } from './errors.ts';
import { RendererDeadline } from './renderer-deadline.ts';
import type { PaneBrowser, PaneSteps, PaneTab, PaneUploads, StepGuards } from './contract-types.ts';
import type { ActionStep, WaitCondition } from './tool-types.ts';

export class ActionSteps implements PaneSteps {
  readonly #browser: Pick<PaneBrowser, 'popupVersion' | 'closeTab'>;
  readonly #uploads: PaneUploads;
  constructor(browser: Pick<PaneBrowser, 'popupVersion' | 'closeTab'>, uploads: PaneUploads) { this.#browser = browser; this.#uploads = uploads; }

  async perform(tab: PaneTab, step: ActionStep, guards: StepGuards, timeout: number, signal?: AbortSignal): Promise<void> {
    // Bangs in this method: ActionRunner pins a guard for every ref of the batch before input starts, and every
    // element op below has a validated `ref`, so `handle` is that guard's element.
    const handle = step.ref ? guards.get(step.ref)!.handle : undefined;
    const options = { timeout };
    const document = tab.document, mutation = tab.mutation, popup = this.#browser.popupVersion;
    const ready = () => {
      if (signal?.aborted || tab.document !== document || tab.mutation !== mutation || tab.dialog || this.#browser.popupVersion !== popup) {
        throw new PaneError('INPUT_INTERRUPTED', 'Input sequence interrupted; no subsequent input was started.');
      }
    };
    ready();
    switch (step.op) {
      case 'navigate': await tab.page.goto(step.url, { ...options, waitUntil: 'domcontentloaded' }); break;
      case 'back': await tab.page.goBack({ ...options, waitUntil: 'domcontentloaded' }); break;
      case 'activate': await tab.page.bringToFront(); break;
      case 'close': await this.#browser.closeTab(tab); break;
      case 'click': await handle!.click(options); break;
      case 'hover': await handle!.hover(options); break;
      case 'fill': await handle!.fill(step.text, options); break;
      case 'type':
        await handle!.click(options);
        ready();
        await handle!.type(step.text, options);
        break;
      case 'press': await handle!.press(step.key, options); break;
      case 'select': await handle!.selectOption(step.values, options); break;
      case 'check': await handle!.setChecked(step.checked, options); break;
      case 'drag': {
        // Real pointer input, not JavaScript drag events. Both pinned nodes must
        // remain actionable; never re-resolve to a replacement element.
        // Raw mouse calls have no Playwright timeout: bound them by the step budget. A press that may still
        // land is always followed by its release.
        await handle!.hover(options);
        ready();
        try { await RendererDeadline.race(tab.page.mouse.down(), timeout); ready(); await guards.get(step.to)!.handle.hover(options); }
        finally { await RendererDeadline.race(tab.page.mouse.up(), timeout); }
        break;
      }
      case 'scroll':
        await handle!.hover(options);
        ready();
        await RendererDeadline.race(tab.page.mouse.wheel(step.dx ?? 0, step.dy), timeout);
        break;
      case 'upload': {
        const files = await this.#uploads.resolve(step.paths);
        ready(); await handle!.setInputFiles(files, options); break;
      }
      default: throw new PaneError('UNKNOWN_OPERATION', 'Unsupported browser input.');
    }
  }

  async wait(tab: PaneTab, condition?: WaitCondition): Promise<void> {
    if (!condition) return;
    const timeout = condition.timeoutMs ?? 5000;
    if (condition.url !== undefined) {
      const expected = new URL(condition.url).href; // validated input; the page reports its URL in this normalised form
      await tab.page.waitForURL(url => url.href === expected, { timeout, waitUntil: 'domcontentloaded' });
    } else {
      await tab.page.getByText(condition.text, { exact: false }).first().waitFor({ state: 'visible', timeout });
    }
  }
}
