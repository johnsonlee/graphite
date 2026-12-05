// Source positions in this binding are zero-based UTF-16 offsets into the exact TypeScript SourceFile.text.
import ts from 'typescript';
import path from 'node:path';
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import type { SourceGraph } from './analyzer.js';
import { encodeInterchangeNode } from './graph-node.js';
import { distribution } from './distribution.js';
import { encodeArtifactString } from './strings.js';

import type { DefinitionId as Id, RecordRef as Ref, Value, ValueType, Role, FactRecord as Row,
  Definition, DatasetSpec, FactDataset, QualificationItem, Counts } from './fact-wire.js';
export type { Counts } from './fact-wire.js';

export const QUALIFIED_DATASET_CAPABILITY = 'graphite.dataset/2';
export const DATASET_CAPABILITY = 'graphite.dataset/1';
const namespace = 'graphite.web.emitted-js';
const family = (name: string) => ({ namespace, name, version: '1' });
export interface SelectedInput {
  source: ts.SourceFile;
  parsed: boolean;
  status: string;
}
type Call = ts.CallExpression | ts.NewExpression;
type Body = ts.FunctionLikeDeclaration & { body: ts.ConciseBody };
export interface DefaultEvaluation {
  index: number;
  applicability: 'always' | 'maybe';
  value: number;
}
export interface ExplicitOperand {
  form: 'ordinary' | 'fixed-spread' | 'unknown-spread';
  values: number[];
}

const fileId = family('InputFile'),
  declarationId = family('FunctionDeclaration'),
  siteId = family('CallSyntax'),
  evaluationId = family('CallEvaluation');
const str: ValueType = { kind: 'string' },
  u32: ValueType = { kind: 'u32' },
  bool: ValueType = { kind: 'bool' },
  nodeRef: ValueType = { kind: 'node_ref' };
const role = (value_type: ValueType, required = true): Role => ({ value_type, required });
const list = (element: ValueType): ValueType => ({ kind: 'list', element, ordered: true, allow_duplicates: true });
const record = (fields: Record<string, Role>): ValueType => ({ kind: 'record', fields });
const refType = (definition: Id): ValueType => ({ kind: 'record_ref', definition });
const spanFields = { start: role(u32), end: role(u32) };
const located = { file: role(refType(fileId)), ...spanFields, syntax_kind: role(str) };
const definitions: Definition[] = [
  {
    id: fileId,
    meaning: 'Selected emitted-JavaScript input within this run; content digest covers parser text encoded UTF-16LE.',
    roles: { path: role(str), text_sha256: role(str), analyzed: role(bool), status: role(str) },
    identity: ['path'],
    dependencies: [],
  },
  {
    id: declarationId,
    meaning: 'Function-like syntax with an implementation body in a parsed artifact, including unused declarations.',
    roles: {
      ...located,
      lexical_parent: role(refType(declarationId), false),
      name: role(str, false),
      parameters: role(
        list(record({ ...spanFields, rest: role(bool), default_expression: role(record(spanFields), false) }))
      ),
    },
    identity: ['file', 'start', 'end', 'syntax_kind'],
    dependencies: [fileId, declarationId],
  },
  {
    id: siteId,
    meaning: 'Call or new expression in parsed syntax, once per source occurrence, independent of evaluations.',
    roles: {
      ...located,
      enclosing_declaration: role(refType(declarationId), false),
      callee_expression: role(record({ ...spanFields, syntax_kind: role(str), literal_name: role(str, false) })),
      operands: role(
        list(record({ ...spanFields, syntax_kind: role(str), spread: role(bool), undefined_identifier: role(bool) }))
      ),
    },
    identity: ['file', 'start', 'end', 'syntax_kind'],
    dependencies: [fileId, declarationId],
  },
  {
    id: evaluationId,
    meaning:
      'One graph call-site evaluation, with explicit operands grouped before parameter defaults and the final modeled argument vector.',
    roles: {
      site: role(refType(siteId)),
      call_node: role(nodeRef),
      parameter_implementation: role(refType(declarationId), false),
      explicit_operands: role(list(record({ form: role(str), evaluated: role(list(nodeRef)) }))),
      evaluated_defaults: role(
        list(record({ parameter_index: role(u32), applicability: role(str), value: role(nodeRef) }))
      ),
      effective_arguments: role(list(nodeRef)),
    },
    identity: ['call_node'],
    dependencies: [siteId, declarationId],
  },
];
const string = (value: string): Value => ({ kind: 'string', value: encodeArtifactString(value) });
const uint = (value: number): Value => ({ kind: 'u32', value });
const flag = (value: boolean): Value => ({ kind: 'bool', value });
const values = (value: Value[]): Value => ({ kind: 'list', value });
const fields = (value: Record<string, Value>): Value => ({ kind: 'record', value });
const reference = (value: Ref): Value => ({ kind: 'record_ref', value });
const span = (node: ts.Node) => ({ start: uint(node.getStart()), end: uint(node.end) });
const kind = (node: ts.Node) => string(ts.SyntaxKind[node.kind]!);
const producerVersion: string =
  distribution?.version ?? JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')).version;
const options = {
  compiler: 'typescript',
  compiler_version: ts.version,
  target: 'ESNext',
  module: 'NodeNext',
  moduleResolution: 'NodeNext',
  moduleDetection: 'Force',
  allowJs: 'true',
  noEmit: 'true',
  strictNullChecks: 'true',
  types: '[]',
  input_contract: 'emitted-js/1',
  analysis: 'flow-insensitive/1',
  positions: 'UTF-16 code units [start,end)',
};

const modelInputId = family('EvaluationInputs');
const modelRuleId = family('CallArgumentModel');
const modelInputs: Definition = {
  id: modelInputId,
  meaning: 'The selected input domain and effective options of this call modeling run. Reconstruct the manifest from all InputFile rows ' +
    'in this scope ordered by decoded original path in UTF-16 code-unit order. Hash each UTF-8 JSON.stringify([original path,text_sha256,status]) followed by LF. ' +
    'run_id identifies the published run carrying the producer, compiler options and selected input digests.',
  roles: {
    run_id: role(str), input_count: role(u32), input_manifest_sha256: role(str),
    options: role(record(Object.fromEntries(Object.keys(options).map(key => [key, role(str)])))),
  },
  identity: ['run_id'], dependencies: [],
};
const modelRule: Definition = {
  id: modelRuleId,
  meaning: 'Evaluate explicit operands and spread expressions, resolve parameter implementations when available, and model defaults ' +
    'using the selected program and compiler options. The derivation applies to the complete model run. Each CallEvaluation retains ' +
    'its observed site and selected implementation when known; these bindings do not enumerate all per-evaluation dependencies.',
  roles: { inputs: role(refType(modelInputId)) }, identity: [], dependencies: [modelInputId],
};

export class WebDataset {
  private scope: string;
  private get producerNodeScope(): string {
    return 'producer:' + this.scope;
  }
  private inputs: { path: string; digest: string; parsed: boolean; status: string; source: ts.SourceFile }[];
  private fileRefs = new Map<ts.SourceFile, Ref>();
  private declarations = new Map<Body, { ref: Ref; parent?: Body; defaults: ReadonlyMap<number, ts.Expression> }>();
  private sites = new Map<Call, { ref: Ref; parent?: Body }>();
  private evaluations: {
    call: Call;
    node: number;
    explicit: ExplicitOperand[];
    defaults: DefaultEvaluation[];
    effective: number[];
    implementation?: Body;
  }[] = [];
  constructor(root: string, selected: SelectedInput[]) {
    this.inputs = selected
      .map(({ source, parsed, status }) => ({
        path: path.relative(root, source.fileName).split(path.sep).join('/'),
        digest: createHash('sha256').update(source.text, 'utf16le').digest('hex'),
        parsed,
        status,
        source,
      }))
      .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    const hash = createHash('sha256').update(JSON.stringify([namespace, producerVersion, options]));
    this.inputs.forEach(({ path, digest, status }) => hash.update(JSON.stringify([path, digest, status])));
    this.scope = 'web:' + hash.digest('hex');
    this.inputs.forEach(({ source }, i) => this.fileRefs.set(source, this.ref(fileId, i)));
  }
  private ref(definition: Id, id: number): Ref {
    return { scope: this.scope, definition, id: String(id) };
  }
  declaration(node: Body, parent: Body | undefined, defaults: ReadonlyMap<number, ts.Expression>): void {
    this.declarations.set(node, { ref: this.ref(declarationId, this.declarations.size), parent, defaults });
  }
  site(node: Call, parent?: Body): void {
    this.sites.set(node, { ref: this.ref(siteId, this.sites.size), parent });
  }
  evaluation(
    call: Call,
    node: number,
    explicit: ExplicitOperand[],
    defaults: DefaultEvaluation[],
    effective: number[],
    implementation?: Body
  ): void {
    this.evaluations.push({ call, node, explicit, defaults, effective, implementation });
  }
  get spec() {
    const inventory = [this.inputs.length, this.declarations.size, this.sites.size, this.evaluations.length];
    const partial = this.inputs.some((file) => !file.parsed);
    const domains = [
      'all selected emitted inputs',
      'function-like nodes with bodies in selected emitted inputs',
      'call and new syntax in selected emitted inputs',
      'modeled call-site evaluations of selected emitted inputs',
    ];
    return {
      scope: this.scope,
      base_binding: this.producerNodeScope,
      families: definitions.map((definition, i) => ({ definition, count: inventory[i]! })),
      runs: [
        {
          run_id: this.scope,
          producer: 'graphite-frontend-js',
          version: producerVersion,
          inputs: this.inputs.map((file) => JSON.stringify([file.path, file.digest])),
          options,
        },
      ],
      coverage: definitions.map(({ id }, i) => ({
        scope: this.scope,
        definition: id,
        domain: domains[i]!,
        conditions: { input_inventory: 'InputFile/1', analysis: options.analysis },
        coverage:
          i && partial
            ? {
                kind: 'partial',
                gaps: [
                  'Inputs with analyzed=false were excluded. Each InputFile status identifies syntax errors or loss of reachability after skipped roots.',
                ],
              }
            : { kind: 'complete' },
      })),
    } satisfies DatasetSpec;
  }
  private *sourceRecords(): Iterable<Row> {
    const location = (node: ts.Node) => ({
      file: reference(this.fileRefs.get(node.getSourceFile())!),
      ...span(node),
      syntax_kind: kind(node),
    });
    for (const file of this.inputs)
      yield {
        reference: this.fileRefs.get(file.source)!,
        roles: {
          path: string(file.path),
          text_sha256: string(file.digest),
          analyzed: flag(file.parsed),
          status: string(file.status),
        },
      };
    for (const [node, { ref, parent, defaults }] of this.declarations) {
      const roles: Record<string, Value> = {
        ...location(node),
        parameters: values(
          node.parameters.map((p, i) => {
            const init = defaults.get(i);
            return fields({
              ...span(p),
              rest: flag(!!p.dotDotDotToken),
              ...(init && { default_expression: fields(span(init)) }),
            });
          })
        ),
      };
      if (parent) roles.lexical_parent = reference(this.declarations.get(parent)!.ref);
      if (node.name) roles.name = string(node.name.getText());
      yield { reference: ref, roles };
    }
    for (const [node, { ref, parent }] of this.sites) {
      const callee = node.expression;
      const literal = ts.isIdentifier(callee)
        ? callee.text
        : ts.isPropertyAccessExpression(callee)
          ? callee.name.text
          : ts.isElementAccessExpression(callee) && ts.isStringLiteralLike(callee.argumentExpression)
            ? callee.argumentExpression.text
            : undefined;
      const roles: Record<string, Value> = {
        ...location(node),
        callee_expression: fields({
          ...span(callee),
          syntax_kind: kind(callee),
          ...(literal !== undefined && { literal_name: string(literal) }),
        }),
        operands: values(
          (node.arguments ?? []).map((arg) =>
            fields({
              ...span(arg),
              syntax_kind: kind(arg),
              spread: flag(ts.isSpreadElement(arg)),
              undefined_identifier: flag(ts.isIdentifier(arg) && arg.text === 'undefined'),
            })
          )
        ),
      };
      if (parent) roles.enclosing_declaration = reference(this.declarations.get(parent)!.ref);
      yield { reference: ref, roles };
    }
  }
  finish(graph: SourceGraph): WebDatasetResult {
    const evaluations = this.evaluations.map(({ call, node, explicit, defaults, effective, implementation }) => ({
      site: this.sites.get(call)!.ref,
      node,
      explicit,
      defaults,
      effective,
      implementation: implementation && this.declarations.get(implementation)!.ref,
    }));
    const sourceRows = [...this.sourceRecords()];
    // Library declarations, module-resolution settings or adapter changes can alter results for byte-identical JS.
    // Hash actual output in addition to inputs. Each line is one JSON value, so record boundaries are unambiguous.
    const hash = createHash('sha256').update(this.scope);
    if (graph.version === 3) hash.update(JSON.stringify(['graphite.web.emitted-js/qualification/2', modelInputs, modelRule]));
    function hashRows<T>(name: string, rows: readonly T[], encode: (row: T) => string = JSON.stringify): void {
      hash.update(JSON.stringify([name, rows.length]) + '\n');
      for (const row of rows) hash.update(encode(row) + '\n');
    }
    hashRows('methods', graph.methods);
    hashRows('nodes', graph.nodes, encodeInterchangeNode);
    hashRows('edges', graph.edges);
    hashRows('classOrigins', graph.classOrigins);
    hashRows('definitions', definitions);
    hashRows('source', sourceRows);
    hashRows('evaluations', evaluations);
    this.scope = 'web:' + hash.digest('hex');
    for (const row of sourceRows) row.reference.scope = this.scope; // All intra-dataset refs share these objects.
    const spec = this.spec,
      producerNodeScope = this.producerNodeScope;
    const stream = () => streamRows(producerNodeScope, spec.scope, sourceRows, evaluations);
    const qualified = graph.version === 3 ? qualifyDataset(spec, this.ref(modelInputId, 0)) : undefined;
    if (qualified) {
      const digest = createHash('sha256');
      for (const file of this.inputs) digest.update(JSON.stringify([file.path, file.digest, file.status]) + '\n');
      sourceRows.push({
        reference: qualified.input,
        roles: {
          run_id: string(this.scope), input_count: uint(this.inputs.length), input_manifest_sha256: string(digest.digest('hex')),
          options: fields(Object.fromEntries(Object.entries(options).map(([key, value]) => [key, string(value)]))),
        },
      });
    }
    const result = {
      producerNodeScope,
      spec: qualified ? { ...spec, families: [...spec.families, { definition: modelInputs, count: 1 }, { definition: modelRule, count: 0 }],
        qualification: qualified.inventory } : spec,
      ...(qualified && { qualificationItems: qualified.items }),
      get records() {
        return [...stream()];
      },
    };
    streams.set(result, stream);
    return result;
  }
}

interface Evaluation {
  site: Ref;
  node: number;
  explicit: ExplicitOperand[];
  defaults: DefaultEvaluation[];
  effective: number[];
  implementation?: Ref;
}

function qualifyDataset(spec: WebDataset['spec'], input: Ref) {
  const run = { scope: spec.scope, id: 'extract' };
  const basis = { scope: spec.scope, id: 'extracted' };
  const items: QualificationItem[] = [
    { kind: 'run', id: run.id, source: { kind: 'legacy_index', index: 0 } },
    { kind: 'basis', id: basis.id, source: { kind: 'direct', run, locator: null } },
    ...[fileId, declarationId, siteId, modelInputId].map((definition): QualificationItem => ({
      kind: 'assignment', target: { kind: 'family', definition }, mode: 'append', bases: [basis],
    })),
    { kind: 'basis', id: 'model', source: { kind: 'derived', rule: modelRuleId, run,
      premises: [{ kind: 'record', reference: input }, { kind: 'coverage', reference: { scope: spec.scope, id: fileId.name } }],
      context: { definition: modelRuleId, roles: { inputs: reference(input) } } } },
    { kind: 'assignment', target: { kind: 'family', definition: evaluationId }, mode: 'replace',
      bases: [{ scope: spec.scope, id: 'model' }] },
    { kind: 'domain', id: 'selected-inputs', key: { kind: 'scope' }, parent: null, split: null },
    ...spec.coverage.map((c, index): QualificationItem => ({
      kind: 'claim', id: c.definition.name, domain: 'selected-inputs', definition: c.definition,
      conditions: c.conditions, coverage: c.coverage, bases: [basis], legacy_index: index, legacy_domain: c.domain,
    })),
  ];
  const counts: Counts = { runs: 1, bases: 2, batches: 0, batch_members: 0, assignments: 5, domains: 1, claims: spec.coverage.length };
  return { items, input, inventory: { version: 1, counts } };
}

// Keep compact evaluation IDs until encoding, and release TypeScript's AST/program after analysis.
export interface WebDatasetResult extends FactDataset {
  spec: WebDataset['spec'] & Pick<DatasetSpec, 'qualification' | 'projections' | 'projection_applicability'>;
  records: Row[];
}
const streams = new WeakMap<FactDataset, () => Iterable<Row>>();
export function datasetRecords(dataset: FactDataset): Iterable<Row> {
  return streams.get(dataset)?.() ?? dataset.records;
}
function* streamRows(
  producerNodeScope: string,
  scope: string,
  sources: Row[],
  evaluations: Evaluation[]
): Iterable<Row> {
  yield* sources;
  const nodeRef = (id: number): Value => ({ kind: 'node_ref', value: { scope: producerNodeScope, id } });
  for (const { site, node, explicit, defaults, effective, implementation } of evaluations) {
    const roles: Record<string, Value> = {
      site: reference(site),
      call_node: nodeRef(node),
      explicit_operands: values(
        explicit.map((arg) => fields({ form: string(arg.form), evaluated: values(arg.values.map(nodeRef)) }))
      ),
      evaluated_defaults: values(
        defaults.map((d) =>
          fields({
            parameter_index: uint(d.index),
            applicability: string(d.applicability),
            value: nodeRef(d.value),
          })
        )
      ),
      effective_arguments: values(effective.map(nodeRef)),
    };
    if (implementation) roles.parameter_implementation = reference(implementation);
    yield { reference: { scope, definition: evaluationId, id: String(node) }, roles };
  }
}
