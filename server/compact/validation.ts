import { PaneError } from './errors.ts';
import { PaneSchemas } from './schemas.ts';
import type { FlowOp, PaneArgs, PaneToolArgs, PaneToolName, SchemaNode, SemanticQuery, StepOp } from './tool-types.ts';

/** What the closed input schemas alone guarantee once #validate returned; the per-tool rules prove the exported types. */
type StepShape = {
  readonly op: StepOp; readonly ref?: string; readonly to?: string; readonly url?: string; readonly text?: string;
  readonly key?: string; readonly checked?: boolean; readonly values?: readonly string[]; readonly dx?: number;
  readonly dy?: number; readonly accept?: boolean; readonly paths?: readonly string[];
};
type FlowStepShape = Omit<StepShape, 'op' | 'ref' | 'to' | 'accept'> & { readonly op: FlowOp; readonly target?: SemanticQuery };
type WaitShape = { readonly text?: string; readonly url?: string; readonly timeoutMs?: number };
type ActShape = {
  readonly tab?: string; readonly view?: string; readonly steps: readonly [StepShape, ...StepShape[]]; readonly wait?: WaitShape;
};
type FlowShape = {
  readonly tab?: string; readonly view?: string;
  readonly stages: readonly { readonly steps: readonly FlowStepShape[]; readonly wait?: WaitShape }[];
};
type InputShape = { readonly [Key in 'tab' | 'view' | 'cursor' | 'state' | 'since' | 'root' | 'capture' | 'mode' | 'ref']?: string } & {
  readonly query?: SemanticQuery; readonly enterFrame?: boolean; readonly depth?: number; readonly column?: number;
  readonly offset?: number; readonly limit?: number;
};

const fields: Readonly<Record<StepOp, readonly [required: readonly string[], optional: readonly string[]]>> = {
  new: [[], ['url']], navigate: [['url'], []], back: [[], []], activate: [[], []], close: [[], []],
  click: [['ref'], []], hover: [['ref'], []], fill: [['ref', 'text'], []], type: [['ref', 'text'], []],
  press: [['ref', 'key'], []], select: [['ref', 'values'], []], check: [['ref', 'checked'], []],
  scroll: [['ref', 'dy'], ['dx']], drag: [['ref', 'to'], []], upload: [['ref', 'paths'], []],
  dialog: [['accept'], ['text']],
};

export class PaneValidation {
  /** Trust boundary for MCP input: returns a clone that satisfies the named tool's argument type, or throws. */
  static parse<Name extends PaneToolName>(name: Name, input: unknown): PaneToolArgs[Name];
  static parse(name: string, input: unknown): PaneArgs;
  static parse(name: string, raw: unknown): PaneArgs {
    const tool = PaneSchemas.tools().find(value => value.name === name);
    if (!tool) throw new PaneError('UNKNOWN_TOOL', 'Unknown compact browser tool.');
    this.#validate(tool.inputSchema, raw, 'arguments');
    // Every cast in this method follows the schema walk above and restates only what that schema proved.
    const input = raw as InputShape;
    if (name === 'pane_act') this.#actions(raw as ActShape);
    if (name === 'pane_flow') this.#flow(raw as FlowShape);
    if (name === 'pane_view') {
      if (input.cursor !== undefined && Object.keys(input).some(key => !['cursor', 'limit', 'maxChars'].includes(key))) this.#fail('cursor options');
      if (input.query) this.#query(input.query);
      if (input.state !== undefined && input.since !== undefined) this.#fail('state/since');
      if (input.root !== undefined && (!/^f?\d*e\d+$/.test(input.root) || !input.tab || !input.view)) this.#fail('root requires tab/view and an observed ref');
      if (input.view !== undefined && input.root === undefined) this.#fail('view requires root');
      if (input.enterFrame !== undefined && input.root === undefined) this.#fail('enterFrame requires root');
      if (input.depth !== undefined && input.capture !== 'outline') this.#fail('depth requires outline capture');
      if (input.state !== undefined && (['root', 'view', 'capture', 'depth', 'enterFrame'] as const).some(key => input[key] !== undefined)) this.#fail('cached state cannot change capture scope');
    }
    if (name === 'pane_read') {
      if (input.mode === 'summary' && (input.column === undefined || input.offset !== undefined || input.limit !== undefined)) this.#fail('summary column/pagination');
      if (input.mode !== 'summary' && input.column !== undefined) this.#fail('column');
      if (input.mode === 'table' && input.limit !== undefined && input.limit > 100) this.#fail('table limit (max 100)');
    }
    if (input.ref !== undefined && !/^f?\d*e\d+$/.test(input.ref)) this.#fail('ref');
    return structuredClone(raw) as PaneArgs; // every rule of the named tool passed
  }

  static #fail(path: string): never { throw new PaneError('INVALID_ARGUMENT', `Invalid ${path}. See the tool schema.`); }

  static #validate(schema: SchemaNode, value: unknown, path: string): void {
    if (schema.enum && !schema.enum.includes(value)) this.#fail(path);
    if (schema.type === 'object') {
      if (!value || Array.isArray(value) || typeof value !== 'object') this.#fail(path);
      for (const key of Object.keys(value)) {
        if (!Object.hasOwn(schema.properties, key)) this.#fail(`${path}.${key}`);
        this.#validate(schema.properties[key]!, (value as Record<string, unknown>)[key], `${path}.${key}`); // own key, plain object
      }
      for (const key of schema.required) if (!Object.hasOwn(value, key)) this.#fail(`${path}.${key}`);
    } else if (schema.type === 'array') {
      if (!Array.isArray(value) || value.length < schema.minItems || value.length > schema.maxItems) this.#fail(path);
      value.forEach((item: unknown, index) => this.#validate(schema.items, item, `${path}[${index}]`));
    } else if (schema.type === 'string') {
      if (typeof value !== 'string' || value.length > schema.maxLength || value.includes('\0')) this.#fail(path);
    } else if (schema.type === 'integer') {
      if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < schema.minimum || value > schema.maximum) this.#fail(path);
    } else if (schema.type === 'boolean' && typeof value !== 'boolean') this.#fail(path);
  }

  static #actions(input: ActShape): void {
    for (const step of input.steps) {
      const [required, optional] = fields[step.op];
      for (const key of required) if (!Object.hasOwn(step, key)) this.#fail(`step.${key}`);
      for (const key of Object.keys(step)) if (key !== 'op' && !required.includes(key) && !optional.includes(key)) this.#fail(`step.${key}`);
      for (const key of ['ref', 'to'] as const) if (step[key] !== undefined && !/^f?\d*e\d+$/.test(step[key])) this.#fail(`step.${key}`);
      if (step.url !== undefined) this.url(step.url);
      if (['new', 'navigate', 'back', 'activate', 'close', 'dialog'].includes(step.op) && input.steps.length !== 1) this.#fail('standalone step');
    }
    if (input.steps[0].op === 'new') {
      if ((input.tab === undefined) !== (input.view === undefined) || input.tab === '' || input.view === '') this.#fail('new tab/view pair');
    } else if (!input.tab || !input.view) this.#fail('tab/view');
    if (input.wait) this.#wait(input.wait);
  }

  static #flow(input: FlowShape): void {
    if (input.view !== undefined && (!input.view || !input.tab)) this.#fail('flow tab/view');
    let count = 0;
    for (const [stageIndex, stage] of input.stages.entries()) {
      count += stage.steps.length;
      if (stageIndex < input.stages.length - 1 && !stage.wait) this.#fail(`stages[${stageIndex}].wait`);
      for (const step of stage.steps) {
        if (step.op === 'navigate') {
          if (stage.steps.length !== 1 || step.target !== undefined || step.url === undefined ||
            Object.keys(step).some(key => !['op', 'url'].includes(key))) this.#fail('flow navigate step');
          this.url(step.url); continue;
        }
        if (!step.target) this.#fail('flow target');
        this.#query(step.target);
        const [required, optional] = fields[step.op];
        const withoutRef = required.filter(key => key !== 'ref');
        for (const key of withoutRef) if (!Object.hasOwn(step, key)) this.#fail(`flow step.${key}`);
        const allowed = new Set(['op', 'target', ...optional, ...withoutRef]);
        for (const key of Object.keys(step)) if (!allowed.has(key)) this.#fail(`flow step.${key}`);
      }
      if (stage.wait) this.#wait(stage.wait);
    }
    if (count > 8) this.#fail('flow action limit');
  }

  static #query(query: SemanticQuery): void {
    if (query.role === undefined && query.name === undefined) this.#fail('query');
    if (query.role !== undefined && !/^[a-z][a-z0-9-]{0,39}$/.test(query.role)) this.#fail('query.role');
    if (query.name !== undefined && query.name.length === 0) this.#fail('query.name');
    if (query.name === undefined && query.exact !== undefined) this.#fail('query.exact');
  }

  static #wait(wait: WaitShape): void {
    if ((wait.text === undefined) === (wait.url === undefined)) this.#fail('wait (exactly one of text/url)');
    if (wait.text === '') this.#fail('wait.text');
    if (wait.url !== undefined) this.url(wait.url);
  }

  static url(value: string): string {
    let url;
    try { url = new URL(value); } catch { this.#fail('URL'); }
    if (!['http:', 'https:'].includes(url.protocol) && value !== 'about:blank') this.#fail('URL scheme');
    if (url.username || url.password) this.#fail('URL credentials');
    return value;
  }
}
