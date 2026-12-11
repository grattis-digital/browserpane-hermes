/** Collaborator contracts of the compact engine, as received by its constructors. Types only. */
import type { Dialog, Download, Page } from 'playwright-core';
import type { ElementGuard } from './element-guard.ts';
import type {
  CaptureInput, Continuation, CoverageRecord, ObservationView, ProjectionOptions, StateSource, StoredView,
} from './observation-types.ts';
import type {
  ActionOutcome, ActionStep, FlowOutcome, Observation, PaneFlowArgs, PaneViewArgs, TabMetadata, TabRecord, WaitCondition,
} from './tool-types.ts';

export type DownloadForwarder = (download: Download, directory: string) => Promise<string>;

export type SnapshotOptions = {
  readonly capture?: 'outline' | 'full'; readonly root?: string; readonly enterFrame?: boolean;
  readonly depth?: number; readonly target?: boolean;
};
/** `modal`: an observed dialog suspended the input. `error`: the input itself rejected. */
export type ActResult = { readonly modal?: true; readonly error?: unknown };

/** One shared browser tab with its document/mutation epochs. Implemented by TabState. */
export type PaneTab = {
  readonly id: string; readonly page: Page; readonly document: number; readonly mutation: number;
  readonly dialog: Dialog | undefined; readonly coverage: CoverageRecord | undefined;
  consume(): void;
  assert(document: number, mutation: number | undefined): void;
  snapshot(options?: SnapshotOptions): Promise<string>;
  metadata(): TabMetadata;
  handleDialog(accept: boolean, text?: string): Promise<void>;
  act(work: () => unknown): Promise<ActResult>;
  releaseWhenSettled(cleanup: () => unknown): Promise<void>;
};
export type TabAnchor = Pick<PaneTab, 'page'>;

/** The one shared Chromium context. Implemented by SharedBrowser. */
export type PaneBrowser = {
  readonly popupVersion: number;
  tab(id?: string): PaneTab;
  list(): Promise<TabRecord[]>;
  assertCanCreate(anchor?: TabAnchor): void;
  create(anchor?: TabAnchor): Promise<PaneTab>;
  closeTab(tab: TabAnchor): Promise<void>;
};

/** Focus emulation for the tabs one tool job works in. Implemented by FocusLease. */
export type PaneFocus = {
  /** Before the job captures, reads, screenshots or sends input to this page. */
  engage(page: Page): Promise<void>;
  /** When the job has ended, whatever its outcome. */
  settle(): void;
};

export type PaneExecutor = {
  run<Result>(work: (signal?: AbortSignal) => Result | PromiseLike<Result>, signal?: AbortSignal): Promise<Result>;
};
export type PaneLedger = {
  run<Result>(request: number, signature: string, work: () => Result | PromiseLike<Result>): Promise<Result>;
};

export type UploadFile = { readonly name: string; readonly mimeType: string; readonly buffer: Buffer };
export type PaneUploads = { resolve(paths: readonly string[]): Promise<UploadFile[]> };

/** Element guards pinned by ActionRunner for every ref of a batch before any input starts. */
export type StepGuards = ReadonlyMap<string, ElementGuard>;
export type PaneSteps = {
  perform(tab: PaneTab, step: ActionStep, guards: StepGuards, timeout: number, signal?: AbortSignal): Promise<void>;
  wait(tab: PaneTab, condition?: WaitCondition): Promise<void>;
};

/** What a batch is checked against: the observed document and the refs that view returned. */
export type GuardedObservation = {
  readonly document: number; readonly refs: ReadonlyMap<string, string>;
  readonly popupVersion?: number; readonly requiredSnapshot?: string;
};
export type ActionBatch = { readonly steps: readonly ActionStep[]; readonly wait?: WaitCondition | undefined };
export type PaneActions = {
  wait(tab: PaneTab, condition: WaitCondition, trace?: ToolTrace): Promise<void>;
  run(tab: PaneTab, args: ActionBatch, observation: GuardedObservation, signal?: AbortSignal, trace?: ToolTrace): Promise<ActionOutcome>;
};

export type ObserveTab = (tab: PaneTab, options: PaneViewArgs, trace?: ToolTrace) => Promise<Observation>;
export type PaneFlow = {
  run(args: PaneFlowArgs, signal: AbortSignal | undefined, trace: ToolTrace | undefined, observe: ObserveTab,
    guard?: StoredView): Promise<FlowOutcome>;
};

/** Per-client observation history. Implemented by ObservationStore. */
export type PaneObservations = {
  capture(input: CaptureInput): ObservationView;
  reproject(state: string, options?: ProjectionOptions): ObservationView;
  source(state: unknown): StateSource | undefined;
  continuation(cursor: string): Continuation | undefined;
  inspect(view: unknown): StoredView | undefined;
  clear(): void;
};

export type TraceCounter = 'replays' | 'stateMisses' | 'stateHits' | 'snapshots' | 'snapshotBytes' | 'snapshotNodes';
export type TraceSpan = 'snapshotMs' | 'projectionMs' | 'guardMs' | 'guardSnapshotMs' | 'inputMs' | 'waitMs' | 'imageMs' | 'readMs'
  | 'focusMs';
/** One content-free `bpane_mcp_timing` line. */
export type TimingRecord = { [Name in TraceCounter | TraceSpan]?: number } & {
  kind: 'bpane_mcp_timing'; v: 1; id: string; tool: string; queueMs?: number; totalMs?: number;
  outputBytes?: number; ok?: boolean; errorCode?: unknown;
};
/** The part of a tool result that timing inspects. */
export type TraceResult = {
  readonly isError?: boolean; readonly content?: readonly { readonly type?: string; readonly text?: string }[];
};
export type ToolTrace = {
  queueDone(): void;
  increment(name: TraceCounter, value?: number): void;
  span<Result>(name: TraceSpan, work: () => Result | Promise<Result>): Promise<Result>;
  finish(result: TraceResult): void;
};
export type PaneTimings = { start(tool: string): ToolTrace | undefined };

export type PaneSessionOptions = {
  readonly browser: PaneBrowser; readonly executor: PaneExecutor; readonly observations: PaneObservations;
  readonly ledger: PaneLedger; readonly actions: PaneActions; readonly flow: PaneFlow; readonly lease: string;
  readonly metrics?: PaneTimings | undefined;
  /** Absent when every tab stays visible for the whole attachment (BPANE_BACKGROUND_TABS=run). */
  readonly focus?: PaneFocus | undefined;
};
