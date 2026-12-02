// Write the single interchange JSON document one record at a time.
import fs from 'node:fs';
import { DATASET_CAPABILITY, QUALIFIED_DATASET_CAPABILITY, datasetRecords, type Counts } from './dataset.js';
import type { SourceGraph } from './analyzer.js';
import { encodeInterchangeNode } from './graph-node.js';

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
  array('nodes', graph.nodes, encodeInterchangeNode);
  array('edges', graph.edges, JSON.stringify);
  array('classOrigins', graph.classOrigins, JSON.stringify);
  if (graph.version === 2 || graph.version === 3) {
    const capability = graph.version === 3 ? QUALIFIED_DATASET_CAPABILITY : DATASET_CAPABILITY;
    if (!graph.facts || graph.requiredCapabilities?.length !== 1 || graph.requiredCapabilities[0] !== capability)
      throw new Error(`Interchange v${graph.version} requires ${capability} and a facts dataset`);
    const inventory = graph.facts.spec.qualification;
    if (graph.version === 2 && (inventory || graph.facts.spec.projections?.length || graph.facts.spec.projection_applicability?.length || graph.facts.qualificationItems))
      throw new Error('Qualifications and projections require interchange v3');
    if ((inventory !== undefined) !== (graph.facts.qualificationItems !== undefined))
      throw new Error('Qualification inventory and item stream must appear together');
    emit(',"requiredCapabilities":');
    emit(JSON.stringify(graph.requiredCapabilities));
    emit(',"facts":{"producerNodeScope":');
    emit(JSON.stringify(graph.facts.producerNodeScope));
    emit(',"spec":');
    emit(JSON.stringify(graph.facts.spec));
    emit(',"records":[');
    let first = true;
    for (const row of datasetRecords(graph.facts)) {
      if (!first) emit(',');
      emit(JSON.stringify(row));
      first = false;
    }
    emit(']');
    if (inventory && graph.facts.qualificationItems) {
      const kinds = { run: 'runs', basis: 'bases', batch: 'batches', batch_member: 'batch_members',
        assignment: 'assignments', domain: 'domains', claim: 'claims' } as const;
      const remaining: Counts = { ...inventory.counts };
      if (inventory.version !== 1 || Object.values(kinds).some(k => !Number.isSafeInteger(remaining[k]) || remaining[k] < 0))
        throw new Error('Unsupported qualification inventory');
      emit(',"qualificationItems":[');
      first = true;
      for (const item of graph.facts.qualificationItems) {
        const key = kinds[item.kind];
        if (!Object.hasOwn(kinds, item.kind) || --remaining[key] < 0) throw new Error('Qualification exceeds its inventory');
        if (!first) emit(',');
        emit(JSON.stringify(item));
        first = false;
      }
      if (Object.values(remaining).some(n => n !== 0)) throw new Error('Incomplete qualification inventory');
      emit(']');
    }
    if (graph.completeness) {
    emit(',"completeness":{');
    array('classes', graph.completeness.classes, JSON.stringify, '');
    array('callSiteGaps', graph.completeness.callSiteGaps, JSON.stringify);
    emit('}');
  }
  emit('}');
  } else if (graph.facts || graph.requiredCapabilities) throw new Error('Facts require interchange v2');
  if (graph.completeness) {
    emit(',"completeness":{');
    array('classes', graph.completeness.classes, JSON.stringify, '');
    array('callSiteGaps', graph.completeness.callSiteGaps, JSON.stringify);
    emit('}');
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
