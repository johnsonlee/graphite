import type { SourceGraph } from '../../src/analyzer.js';
import type { DefinitionId, FactRecord } from '../../src/fact-wire.js';

const family: DefinitionId = { namespace: 'third.party', name: 'Width', version: '1' };
export const expected: FactRecord = {
  reference: {scope: 'plugin:run', definition: family, id: 'a'},
  roles: {
    width: {kind: 'i64', value: '-9007199254740993'},
    sample: {kind: 'f64', value: '7ff8000000000001'},
    symbol: {kind: 'opaque', value: {grammar: 'third.party.uninterpreted', text: '😀 | /'}},
    tree: {kind: 'list_tree', value: [
      {op: 'begin_list'}, {op: 'leaf', variant: 'again', value: {kind: 'u64', value: '18446744073709551615'}}, {op: 'end_list'},
    ]},
  },
};
function* records() { yield expected; }
export const graph: SourceGraph = {
  version: 3, requiredCapabilities: ['graphite.dataset/2'], methods: [], nodes: [], edges: [], classOrigins: [],
  facts: {
    producerNodeScope: 'producer:custom',
    spec: {
      scope: 'plugin:run', base_binding: 'producer:custom', runs: [], coverage: [],
      families: [{ count: 1, definition: {
        id: family, meaning: 'An observation published by an independent producer', identity: [], dependencies: [],
        roles: {
          width: {required: true, value_type: {kind:'i64'}},
          sample: {required: true, value_type: {kind:'f64'}},
          symbol: {required: true, value_type: {kind:'opaque', grammar:'third.party.uninterpreted'}},
          tree: {required: true, value_type: {kind:'list_tree', variants:{again:{kind:'u64'}}}},
        },
      }}],
    },
    get records() { return records(); },
  },
};
