// Write the single interchange JSON document one record at a time.
import fs from 'node:fs';
import type { CallArguments, GraphNode, SourceGraph } from './analyzer.js';

function encodeNode(node: GraphNode): string {
  // JSON.stringify(-0) would change the value the Rust importer receives.
  if (node.kind === 'DoubleConstant') {
    if (!Number.isFinite(node.value)) throw new Error('Non-finite DoubleConstant in interchange');
    if (Object.is(node.value, -0)) return `${JSON.stringify({ ...node, value: undefined }).slice(0, -1)},"value":-0}`;
  }
  return JSON.stringify(node);
}

// These are the roles the JavaScript producer supplies in the shared FactInventory JSON.
const argumentRoles = [
  { name: 'call_site', type: 'FACT_TYPE_NODE', isKey: true, isRequired: true },
  { name: 'explicit_arguments', type: 'FACT_TYPE_NODE', isRepeated: true, isOrdered: true },
  { name: 'effective_arguments', type: 'FACT_TYPE_NODE', isRepeated: true, isOrdered: true },
];
function encodeArguments(observation: CallArguments): string {
  const field = (role: number, nodes: number[]) => ({
    role, value: { listValue: { values: nodes.map(nodeValue => ({ nodeValue })) } },
  });
  return JSON.stringify({
    fields: [
      { role: 0, value: { nodeValue: observation.callSite } },
      ...(observation.explicit === undefined ? [] : [field(1, observation.explicit)]),
      ...(observation.effective === undefined ? [] : [field(2, observation.effective)]),
    ],
  });
}

function writeRecords(fd: number, graph: SourceGraph): void {
  const buffer = Buffer.allocUnsafe(64 * 1024);
  const encoder = new TextEncoder();
  const windowUnits = Math.floor(buffer.length / 3);
  let used = 0;
  function flush(): void {
    let offset = 0;
    while (offset < used) {
      const n = fs.writeSync(fd, buffer, offset, used - offset);
      if (n <= 0) throw new Error('Interchange write made no progress');
      offset += n;
    }
    used = 0;
  }
  function emit(text: string): void {
    let pos = 0;
    while (pos < text.length) {
      // Each UTF-16 code unit takes at most three UTF-8 bytes (a pair takes four).
      // Thus an entire window fits after a flush, and each unit is offered at most twice.
      let end = Math.min(text.length, pos + windowUnits);
      if (end < text.length) {
        const last = text.charCodeAt(end - 1), next = text.charCodeAt(end);
        if (last >= 0xd800 && last <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) end--;
      }
      const window = text.slice(pos, end);
      const { read, written } = encoder.encodeInto(window, buffer.subarray(used));
      pos += read;
      used += written;
      if (read < window.length || used === buffer.length) flush();
    }
  }
  function array<T>(field: string, values: readonly T[], encode: (value: T) => string, separator = ','): void {
    emit(`${separator}"${field}":[`);
    for (const [i, value] of values.entries()) {
      if (i) emit(',');
      emit(encode(value));
    }
    emit(']');
  }
  emit(`{"version":${graph.version}`);
  array('methods', graph.methods, JSON.stringify);
  array('nodes', graph.nodes, encodeNode);
  if (graph.callSiteColumns?.length) array('callSiteColumns', graph.callSiteColumns, JSON.stringify);
  array('edges', graph.edges, JSON.stringify);
  array('classOrigins', graph.classOrigins, JSON.stringify);
  emit(',"completeness":{');
  array('classes', graph.completeness.classes, JSON.stringify, '');
  array('callSiteGaps', graph.completeness.callSiteGaps, JSON.stringify);
  emit('}');
  if (graph.callArguments?.length) {
    const identity = { namespace: 'javascript', name: 'call-arguments', version: 1 };
    emit(`,"facts":{"contractVersion":1,"families":[{"identity":${JSON.stringify(identity)},"roles":${JSON.stringify(argumentRoles)}`);
    array('records', graph.callArguments, encodeArguments);
    emit('}]}');
  }
  emit('}');
  flush();
}

export function writeInterchange(output: string, graph: SourceGraph): void {
  const fd = fs.openSync(output, 'wx');
  let created: fs.BigIntStats | undefined;
  try {
    try {
      created = fs.fstatSync(fd, { bigint: true });
      writeRecords(fd, graph);
    } finally {
      fs.closeSync(fd);
    }
  } catch (error) {
    // A failed write normally owns this private staging path; a replacement does not belong to us.
    const live = fs.lstatSync(output, { bigint: true, throwIfNoEntry: false });
    if (created && live && live.dev === created.dev && live.ino === created.ino) fs.unlinkSync(output);
    throw error;
  }
}
