/** Compact MCP wire contract: tool schemas, validated arguments and JSON results. Types only. */
import type { ObservationView, SemanticQuery, ViewDetail } from './observation-types.ts';

export type { SemanticQuery, ViewDetail };

export type PaneToolName = 'pane_view' | 'pane_act' | 'pane_flow' | 'pane_tabs' | 'pane_read' | 'pane_image';

/** JSON-schema subset emitted by PaneSchemas and walked by PaneValidation. Every node exposes `type` and `enum`. */
export type StringSchema = { readonly type: 'string'; readonly maxLength: number; readonly description?: string; readonly enum?: never };
export type IntegerSchema = { readonly type: 'integer'; readonly minimum: number; readonly maximum: number; readonly enum?: never };
export type BooleanSchema = { readonly type: 'boolean'; readonly enum?: never };
export type EnumSchema = { readonly enum: readonly unknown[]; readonly type?: never };
export type ArraySchema = {
  readonly type: 'array'; readonly items: SchemaNode; readonly minItems: number; readonly maxItems: number; readonly enum?: never;
};
/** `required` stays a mutable array type because the MCP SDK tool type demands one. */
export type ObjectSchema = {
  readonly type: 'object'; readonly properties: Readonly<Record<string, SchemaNode>>; readonly required: string[];
  readonly additionalProperties: false; readonly enum?: never;
};
export type SchemaNode = StringSchema | IntegerSchema | BooleanSchema | EnumSchema | ArraySchema | ObjectSchema;

export type PaneToolSpec = { readonly name: PaneToolName; readonly description: string; readonly inputSchema: ObjectSchema };
export type PaneTool = PaneToolSpec & { readonly annotations: {
  readonly readOnlyHint: boolean; readonly destructiveHint: boolean; readonly idempotentHint: boolean; readonly openWorldHint: boolean;
} };

type StepFields = {
  ref: string; to: string; url: string; text: string; key: string; checked: boolean; values: readonly string[];
  dx: number; dy: number; accept: boolean; paths: readonly string[];
};
/** One step variant. Fields outside `Required | Optional` are `never`, so any field can be read before narrowing on `op`. */
type Step<Op extends string, Required extends keyof StepFields = never, Optional extends keyof StepFields = never> =
  { readonly op: Op } & { readonly [Field in Required]: StepFields[Field] } & { readonly [Field in Optional]?: StepFields[Field] } &
  { readonly [Field in Exclude<keyof StepFields, Required | Optional>]?: never };

/** pane_act step, discriminated on `op`; mirrors the required/optional table in PaneValidation. */
export type ActionStep =
  | Step<'new', never, 'url'> | Step<'navigate', 'url'> | Step<'back' | 'activate' | 'close'>
  | Step<'click' | 'hover', 'ref'> | Step<'fill' | 'type', 'ref' | 'text'> | Step<'press', 'ref' | 'key'>
  | Step<'select', 'ref' | 'values'> | Step<'check', 'ref' | 'checked'> | Step<'scroll', 'ref' | 'dy', 'dx'>
  | Step<'drag', 'ref' | 'to'> | Step<'upload', 'ref' | 'paths'> | Step<'dialog', 'accept', 'text'>;
export type StepOp = ActionStep['op'];

export type FlowOp = 'navigate' | 'click' | 'hover' | 'fill' | 'type' | 'press' | 'select' | 'check' | 'scroll' | 'upload';
type Targeted<Variant> = Variant extends { readonly ref: string } ? Omit<Variant, 'ref'> & { readonly target: SemanticQuery } : never;
/** pane_flow step: the element steps of ActionStep with a semantic `target` in place of `ref`. */
export type FlowStep = (Step<'navigate', 'url'> & { readonly target?: never }) | Targeted<Extract<ActionStep, { readonly op: FlowOp }>>;

/** Postcondition: exactly one of literal text or exact URL. */
export type WaitCondition = { readonly timeoutMs?: number } &
  ({ readonly text: string; readonly url?: never } | { readonly url: string; readonly text?: never });

/** pane_view arguments; also the capture scope and projection options of one observation. */
export type PaneViewArgs = {
  readonly tab?: string; readonly since?: string; readonly detail?: ViewDetail; readonly capture?: 'outline' | 'full';
  readonly root?: string; readonly view?: string; readonly enterFrame?: boolean; readonly depth?: number; readonly state?: string;
  readonly cursor?: string; readonly filter?: string; readonly query?: SemanticQuery; readonly offset?: number;
  readonly limit?: number; readonly maxChars?: number;
};
export type PaneActArgs = {
  readonly tab?: string; readonly view?: string; readonly lease: string; readonly request: number;
  readonly steps: readonly [ActionStep, ...ActionStep[]]; readonly wait?: WaitCondition; readonly observe?: 'none' | 'delta' | 'full';
};
export type FlowStage = { readonly steps: readonly [FlowStep, ...FlowStep[]]; readonly wait?: WaitCondition };
export type PaneFlowArgs = {
  readonly tab?: string; readonly view?: string; readonly lease: string; readonly request: number;
  readonly stages: readonly [FlowStage, ...FlowStage[]]; readonly observe?: 'none' | 'full';
};
export type PaneTabsArgs = { readonly [key: string]: never };
export type ReadRequest =
  | { readonly mode: 'text' | 'table'; readonly offset?: number; readonly limit?: number; readonly column?: never }
  | { readonly mode: 'summary'; readonly column: number; readonly offset?: never; readonly limit?: never };
export type PaneReadArgs = { readonly tab: string; readonly view: string; readonly ref: string } & ReadRequest;
export type PaneImageArgs = { readonly tab: string; readonly view: string; readonly ref?: string };

/** Return type of PaneValidation.parse for each tool name. */
export type PaneToolArgs = {
  readonly pane_view: PaneViewArgs; readonly pane_act: PaneActArgs; readonly pane_flow: PaneFlowArgs;
  readonly pane_tabs: PaneTabsArgs; readonly pane_read: PaneReadArgs; readonly pane_image: PaneImageArgs;
};
export type PaneArgs = PaneToolArgs[PaneToolName];

export type ErrorInfo = { readonly code: string; readonly message: string };
export type DownloadRecord = { file: string; status: 'pending' | 'complete' | 'failed' };
export type TabMetadata = {
  readonly dialog?: { readonly type: string; readonly message: string }; readonly downloads?: DownloadRecord[];
  /** The renderer crashed (Playwright's `crash` event): observation and input on this tab fail. */
  readonly crashed?: true;
};
/** One pane_tabs entry. */
export type TabRecord = TabMetadata & { readonly tab: string; readonly url: string; readonly title: string; readonly default?: boolean };
export type Observation = ObservationView & TabMetadata;

export type StopReason = 'new_tab' | 'navigation' | 'dialog' | 'tab_closed' | 'close_requested';
/** Exact applied prefix of one input batch. */
export type ActionOutcome = {
  completed: number; stopped?: StopReason; pendingStep?: number; failedStep?: number; mayHaveActed?: boolean; error?: ErrorInfo;
};
export type ActOutcome = ActionOutcome & {
  request: number; tab?: string; observation?: Observation; observationError?: ErrorInfo; recovery?: string;
};
export type FlowOutcome = {
  request: number; completed: number; stages: number; stopped?: StopReason | 'partial_stage'; failedStage?: number;
  failedStep?: number; pendingStep?: number; mayHaveActed?: boolean; error?: ErrorInfo; tab?: string;
  observation?: Observation; observationError?: ErrorInfo; recovery?: string;
};

export type ReadErrorCode = 'TARGET_DETACHED' | 'TARGET_NOT_VISIBLE' | 'NOT_HTML_TABLE' | 'TABLE_LIMIT' | 'COLUMN_LIMIT' |
  'READ_LIMIT' | 'NUMERIC_OVERFLOW';
export type ReadFailure = { readonly error: ReadErrorCode; readonly rows?: number };
export type TextRead = {
  readonly text: string; readonly total: number; readonly next?: number; readonly truncated?: boolean; readonly error?: never;
};
export type TableRead = { headers: string[]; rows: string[][]; total: number; next?: number; truncated?: boolean; error?: never };
export type SummaryRead = {
  readonly headers: string[]; readonly rows: number; readonly first: string[]; readonly last: string[]; readonly error?: never;
  readonly numeric: { readonly column: number; readonly count: number; readonly nonNumeric: number; readonly sum: number;
    readonly min: number | null; readonly max: number | null };
};
export type ReadData = TextRead | TableRead | SummaryRead;

export type PaneContent = { readonly type: 'text'; readonly text: string } |
  { readonly type: 'image'; readonly data: string; readonly mimeType: string };
/** MCP tool result; the first content item is always the JSON envelope. */
export type PaneToolResult = { readonly content: PaneContent[]; readonly isError?: boolean };
