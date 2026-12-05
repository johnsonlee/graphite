// Public generic dataset member of the versioned frontend JSON interchange.
export interface DefinitionId { namespace: string; name: string; version: string }
export interface RecordRef { scope: string; definition: DefinitionId; id: string }
export interface NodeRef { scope: string; id: number }
export interface Role { required: boolean; value_type: ValueType }
export type ValueType =
  | { kind: 'null' | 'bool' | 'i32' | 'u32' | 'i64' | 'u64' | 'f32' | 'f64' | 'string' | 'node_ref' }
  | { kind: 'nullable'; inner: ValueType }
  | { kind: 'opaque'; grammar: string }
  | { kind: 'record_ref'; definition: DefinitionId }
  | { kind: 'record'; fields: Record<string, Role> }
  | { kind: 'list'; element: ValueType; ordered: boolean; allow_duplicates: boolean }
  | { kind: 'list_tree'; variants: Record<string, ValueType> };

export type TreeToken =
  | { op: 'begin_list' | 'end_list' }
  | { op: 'leaf'; variant: string; value: Value };

export type Value =
  | { kind: 'null' }
  | { kind: 'bool'; value: boolean }
  | { kind: 'i32' | 'u32'; value: number }
  // i64/u64 use canonical decimal strings; f32/f64 use lowercase fixed-width IEEE bits.
  | { kind: 'i64' | 'u64' | 'f32' | 'f64' | 'string'; value: string }
  | { kind: 'opaque'; value: { grammar: string; text: string } }
  | { kind: 'record_ref'; value: RecordRef }
  | { kind: 'node_ref'; value: NodeRef }
  | { kind: 'list'; value: Value[] }
  | { kind: 'record'; value: Record<string, Value> }
  | { kind: 'list_tree'; value: TreeToken[] };

export interface FactRecord { reference: RecordRef; roles: Record<string, Value> }
export interface Definition {
  id: DefinitionId;
  meaning: string;
  roles: Record<string, Role>;
  identity: string[];
  dependencies: DefinitionId[];
}
export interface Run {
  run_id?: string | null;
  producer?: string | null;
  version?: string | null;
  inputs?: string[] | null;
  options?: Record<string, string> | null;
}
export interface CoverageClaim {
  definition: DefinitionId; scope: string; domain: string; conditions: Record<string, string>;
  coverage?: { kind: 'complete' | 'unknown' } | { kind: 'partial'; gaps: string[] };
}
export type Counts = Record<'runs' | 'bases' | 'batches' | 'batch_members' | 'assignments' | 'domains' | 'claims', number>;
export type QualificationItem = { kind: 'run' | 'basis' | 'batch' | 'batch_member' | 'assignment' | 'domain' | 'claim' } & Record<string, unknown>;
export interface DatasetSpec {
  scope: string;
  base_binding: string;
  dependencies?: { scope: string; base_binding: string; catalog_sha256: string }[];
  families: { definition: Definition; count: number }[];
  runs: Run[];
  coverage: CoverageClaim[];
  qualification?: { version: number; counts: Counts };
  projections?: readonly object[];
  projection_applicability?: readonly object[];
}
export interface FactDataset {
  producerNodeScope: string;
  spec: DatasetSpec;
  records: Iterable<FactRecord>;
  qualificationItems?: Iterable<QualificationItem>;
}
