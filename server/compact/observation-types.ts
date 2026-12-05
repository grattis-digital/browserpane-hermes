/** Observation records of the compact engine: capture input, stored state and the wire view. Types only. */

export type ViewDetail = 'full' | 'controls';

/** Role/name selector as supplied by a client; `exact` defaults to true. */
export type SemanticQuery = { readonly role?: string; readonly name?: string; readonly exact?: boolean };
export type ResolvedQuery = { readonly role?: string; readonly name?: string; readonly exact: boolean };

/** Scope provenance of a bounded snapshot, independent of output pagination. */
export type CoverageRecord = {
  readonly scope: string; readonly enterFrame?: boolean; readonly depth?: number; readonly nodeLimit: number;
  readonly visitedNodes: number; readonly depthLimited: boolean; readonly nodeLimited: boolean;
  readonly framesDeferred: number; readonly complete: boolean;
};

/** Fully defaulted line projection; compared structurally to decide whether a delta is permitted. */
export type Projection = {
  readonly detail: ViewDetail; readonly filter: string; readonly query?: ResolvedQuery;
  readonly offset: number; readonly limit: number; readonly maxChars: number;
};

export type ProjectionOptions = {
  readonly detail?: ViewDetail; readonly filter?: string; readonly query?: SemanticQuery;
  readonly offset?: number; readonly limit?: number; readonly maxChars?: number; readonly since?: string;
};

/** One raw browser capture offered to ObservationStore.capture; ObservationInput validates every field. */
export type CaptureInput = ProjectionOptions & {
  readonly tab: string; readonly document: number; readonly mutation?: number; readonly url: string;
  readonly title: string; readonly snapshot: string; readonly coverage?: CoverageRecord | undefined;
};

/** A validated capture: raw lines plus its defaulted projection. */
export type Capture = {
  readonly tab: string; readonly document: number; readonly mutation: number; readonly url: string; readonly title: string;
  readonly snapshot: string; readonly lines: string[]; readonly since: string | undefined;
  readonly coverage?: CoverageRecord | undefined; readonly projection: Projection;
};

/** Immutable raw snapshot retained for reprojection. */
export type StoredState = {
  readonly state: string; readonly tab: string; readonly document: number; readonly mutation: number;
  readonly url: string; readonly title: string; readonly snapshot: string; readonly coverage: CoverageRecord | undefined;
};
export type StateSource = Omit<StoredState, 'snapshot' | 'coverage'>;
export type Continuation = Projection & { readonly state: string };

/** Result of projecting raw lines: the rendered text and the refs it authorizes. */
export type Projected = {
  readonly text: string; readonly refs: Map<string, string>; readonly total: number; readonly matches?: number;
  readonly next: number | undefined; readonly truncated: boolean; readonly truncatedLines: number[];
};

/** Per-client stored view: the delta base and ref scope behind one wire view. */
export type StoredView = Projected & {
  readonly view: string; readonly state: string; readonly tab: string; readonly document: number; readonly url: string;
  readonly title: string; readonly snapshot: string; readonly projection: Projection; readonly coverage?: CoverageRecord;
};

export type Splice = { readonly start: number; readonly deleteCount: number; readonly lines: string[] };

/** Wire view returned by pane_view. `mode: 'full'` carries `text`; `mode: 'delta'` carries `base` and `splice`. */
export type ObservationView = {
  view: string; state: string; tab: string; document: number; url: string; title: string; total: number;
  mode: 'full' | 'delta'; text?: string; coverage?: CoverageRecord; detail?: ViewDetail; filter?: string;
  matches?: number; offset?: number; limit?: number; maxChars?: number; next?: number; cursor?: string;
  truncated?: true; truncatedLines?: number[]; reset?: true; base?: string; splice?: Splice;
};
