# Query path matrix v1

All queries target real64. See [trigger conditions and limits](README.md), [exact texts and fingerprints](catalog.json) and [dispatch receipts](dispatch.tsv). Equal text keys identify the same UTF-8 query on this fixture. Dispatch sets describe successful executor-thread probes. They do not encode execution order.

R = regular, C = complex, W = wide distinct, D = dense distinct, M = mixed. Hosted values are [base observations](hosted.tsv) in milliseconds (20 pressure samples each). M identifies [local load evidence](pilot/results.md). A dash means no hosted result in this snapshot.

| Case | Suites | Text key | Operators | Observed dispatch | Rows | Hosted p50 / p95 |
|---|---|---|---|---|---:|---:|
| zero/global-wide-four-properties | RM | `a62e2ed9c8` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 1.793 / 5.419 |
| zero/global-wide-class-pair | R | `ef4c26381e` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 1.730 / 4.903 |
| zero/global-wide-name-pair | R | `4a48b6deb2` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 1.428 / 5.679 |
| zero/global-wide-caller-class | R | `5f32ffe3fb` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 1.090 / 5.553 |
| zero/global-wide-callee-class | R | `b412eba1d5` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 0.940 / 2.709 |
| zero/global-wide-provenance | R | `3053f76c30` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 0.745 / 2.923 |
| zero/global-wide-aliased | R | `527ad441f0` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 0.841 / 3.993 |
| zero/global-wide-parameterized-as-literal | R | `a62e2ed9c8` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 1.272 / 3.120 |
| zero/global-wide-wrapped-case-insensitive | R | `2e7f93cc0c` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-empty, compact, fused-return | 0 | 0.806 / 3.889 |
| zero/global-wide-wrapped-case-insensitive-distinct | R | `622509a701` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN DISTINCT LIMIT | bitmap-empty, fused-return, scan | 0 | 0.981 / 3.099 |
| targeted/global-wide-four-properties | RM | `7aeaa1dfea` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 45.547 / 82.618 |
| targeted/global-wide-class-pair | R | `c33e6c0c08` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 2.241 / 5.927 |
| targeted/global-wide-name-pair | R | `de8626633e` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 2.452 / 4.954 |
| targeted/global-wide-caller-class | R | `c9c91490c1` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 1.540 / 6.411 |
| targeted/global-wide-callee-class | R | `8f4498c2ad` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 1.231 / 5.692 |
| targeted/global-wide-provenance | R | `5aa97e0c61` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 1.392 / 2.733 |
| targeted/global-wide-aliased | R | `83c20a970d` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 1.126 / 2.677 |
| targeted/global-wide-parameterized-as-literal | R | `7aeaa1dfea` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 1.294 / 4.380 |
| targeted/global-wide-wrapped-case-insensitive | R | `edebb9d712` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 11 | 1.171 / 3.860 |
| targeted/global-wide-wrapped-case-insensitive-distinct | R | `bf01a2a49c` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN DISTINCT LIMIT | bitmap-multiple, fused-return, scan | 11 | 1.780 / 6.784 |
| dense/global-wide-four-properties | RM | `7a41ab8af7` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 4.383 / 15.106 |
| dense/global-wide-class-pair | R | `df6505ac90` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 4.857 / 11.774 |
| dense/global-wide-name-pair | R | `9bee68d137` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 3.904 / 6.912 |
| dense/global-wide-caller-class | R | `7c55514c67` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 4.313 / 8.165 |
| dense/global-wide-callee-class | R | `a90ae1b807` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 5.948 / 12.256 |
| dense/global-wide-provenance | R | `e7c1d4089c` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 3.786 / 5.500 |
| dense/global-wide-aliased | R | `9ff0b9a621` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 4.941 / 7.038 |
| dense/global-wide-parameterized-as-literal | R | `7a41ab8af7` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 3.674 / 9.028 |
| dense/global-wide-wrapped-case-insensitive | R | `c694284650` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 5.037 / 9.014 |
| dense/global-wide-wrapped-case-insensitive-distinct | R | `f12c63bd02` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN DISTINCT LIMIT | bitmap-multiple, fused-return, scan | 200 | 11.171 / 16.501 |
| localized-early/global-wide-four-properties | R | `607aa55d80` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 1.695 / 3.519 |
| localized-middle/global-wide-four-properties | R | `4302637c07` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 2.710 / 5.087 |
| localized-late/global-wide-four-properties | RM | `3f2bfcd26d` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 3.191 / 6.146 |
| broad-all-64/global-wide-four-properties | R | `7a41ab8af7` | MATCH WHERE CONTAINS CONTAINS CONTAINS CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 4.299 / 10.624 |
| schema-label-histogram | R | `07ae98d5ad` | MATCH RETURN count ORDER BY LIMIT | partition, type-walk | 13 | 1.679 / 3.368 |
| schema-key-histogram | R | `aac00c0011` | MATCH UNWIND RETURN count ORDER BY LIMIT | partition, type-walk | 28 | 1.989 / 7.820 |
| schema-relationship-histogram | R | `f3363bdea1` | MATCH RETURN count ORDER BY LIMIT | edge-slots, partition | 40 | 135.328 / 246.986 |
| shape-wide-contains | R | `93876fd68d` | MATCH WHERE CONTAINS RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 6.860 / 13.189 |
| shape-label-scan-callsite | R | `ef3fc90c8f` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 2.724 / 8.682 |
| shape-label-scan-method | R | `a4ab145c29` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 3.587 / 9.226 |
| shape-label-scan-constant | R | `36eb396d87` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 2.904 / 7.171 |
| shape-label-scan-field | R | `61c28d1270` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 2.738 / 9.087 |
| shape-all-nodes | R | `ffa35341b8` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 4.363 / 9.042 |
| shape-equality | R | `c43182394f` | MATCH WHERE RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 93.485 / 120.668 |
| shape-inequality | R | `220a040b7e` | MATCH WHERE RETURN LIMIT | fused-return, matcher | 200 | 3.489 / 6.839 |
| shape-id-lookup | R | `169f3d9eab` | MATCH WHERE RETURN | fused-return, id-seek | 64 | 5.188 / 10.219 |
| shape-in-list | R | `ee43ec3315` | MATCH WHERE RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 2.304 / 6.644 |
| shape-null-check | R | `7600ed7733` | MATCH WHERE RETURN LIMIT | fused-return, matcher | 200 | 2.795 / 6.337 |
| shape-regex | R | `dbb2006f6e` | MATCH WHERE RETURN LIMIT | bitmap-multiple, compact, fused-return | 200 | 2.116 / 7.095 |
| shape-one-hop | R | `fe48eaa25c` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 2.590 / 6.373 |
| shape-one-hop-typed | R | `bf6f5042d8` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 2.403 / 6.375 |
| shape-two-hop | R | `2fc5555611` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 3.096 / 8.535 |
| shape-incoming | R | `7fa551be7b` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 1.866 / 5.997 |
| shape-var-length | R | `bbca77bd13` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 2.278 / 5.506 |
| shape-path | R | `3f07a69042` | MATCH RETURN LIMIT | fused-return, matcher | 50 | 2.971 / 9.195 |
| shape-traverse-filtered | R | `115eee701b` | MATCH WHERE RETURN LIMIT | bitmap-multiple, fused-return, hop | 200 | 38.012 / 81.500 |
| shape-count-all | RM | `586fa3f5cb` | MATCH RETURN count | count-index | 1 | 1.236 / 3.461 |
| shape-count-label | R | `c610b36404` | MATCH RETURN count | count-index | 1 | 1.569 / 4.349 |
| shape-group-count | R | `7f71983908` | MATCH RETURN count ORDER BY LIMIT | bounded-groups, callsite-groups | 20 | 213.271 / 264.187 |
| shape-distinct | R | `d61e543f7f` | MATCH RETURN DISTINCT LIMIT | bounded-distinct, distinct-index | 200 | 20.810 / 35.966 |
| shape-collect | R | `920a011a3f` | MATCH WITH collect RETURN | collect-prefix, fused-with | 1 | 1.861 / 3.574 |
| shape-count-traversal | R | `0c0eb528ce` | MATCH RETURN count | edge-slots, partition | 1 | 127.988 / 152.752 |
| shape-order-by | R | `88cb04da13` | MATCH RETURN ORDER BY LIMIT | ordered-property | 200 | 4.433 / 10.819 |
| shape-order-by-desc | R | `5027d879d5` | MATCH RETURN ORDER BY LIMIT | ordered-property | 200 | 3.511 / 8.761 |
| shape-skip | R | `2a7f57057d` | MATCH RETURN SKIP LIMIT | fused-return, matcher | 200 | 3.825 / 9.444 |
| shape-function-calls | R | `7cc12fdd15` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 4.463 / 9.509 |
| shape-case-expr | R | `a239e4bd5c` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 4.012 / 6.546 |
| shape-coalesce | R | `059f17f974` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 3.542 / 6.392 |
| shape-labels-fn | R | `958b0c85ff` | MATCH RETURN LIMIT | fused-return, matcher | 200 | 4.010 / 7.857 |
| shape-with-filter | R | `1100d048a0` | MATCH WITH WHERE RETURN LIMIT | matcher, with-stream | 200 | 3.091 / 8.435 |
| shape-with-aggregate | R | `be7b22e552` | MATCH WITH count WHERE RETURN LIMIT | grouped-with | 50 | 236.596 / 265.839 |
| shape-cartesian | R | `c4e256ff0c` | MATCH RETURN LIMIT | fused-return, matcher | 50 | 2.986 / 7.511 |
| shape-union | R | `a61e7b84e4` | MATCH RETURN LIMIT UNION MATCH RETURN LIMIT | fused-return, matcher | 101 | 2.483 / 6.027 |
| bi-caller-dependency-rollup | CWD | `1a9bb9aa2d` | MATCH WITH count RETURN sum count ORDER BY LIMIT | pair-columns, partition | 100 | — |
| bi-global-target-support | CWD | `192087fc7f` | MATCH WITH count RETURN count DISTINCT count sum ORDER BY LIMIT | pair-columns, partition | 100 | — |
| bi-two-hop-dataflow | CWD | `bbe89d9951` | MATCH RETURN count count DISTINCT count DISTINCT ORDER BY LIMIT | fused-return, matcher, two-hop-groups | 64 | — |
| bi-dataflow-degree-histogram | CWD | `28fa6c54b5` | MATCH WITH count RETURN count ORDER BY LIMIT | degree-histogram, matcher | 64 | — |
| bi-dataflow-optional-sinks | CWD | `9de5d31214` | MATCH OPTIONAL MATCH WITH count RETURN count sum sum ORDER BY LIMIT | eager-match, optional-groups | 64 | — |
| bi-dependency-co-use | C | `36a1532bfe` | MATCH WITH collect DISTINCT UNWIND UNWIND WITH WHERE RETURN count count DISTINCT ORDER BY LIMIT | inline-mask, pair-columns, pair-unwind, partition | 100 | — |
| bi-dependency-co-use-wide-distinct | W | `5a36f647cc` | MATCH WITH collect DISTINCT UNWIND UNWIND WITH WHERE RETURN count count DISTINCT ORDER BY LIMIT | pair-columns, pair-unwind, partition, sparse-mask | 100 | — |
| bi-dependency-co-use-dense-distinct | D | `f82d42d60f` | MATCH WITH collect DISTINCT WITH UNWIND UNWIND WITH WHERE RETURN count count DISTINCT ORDER BY LIMIT | dense-mask, pair-columns, pair-unwind, partition | 100 | — |
| mixed-fanout | M | `37bc6230e4` | MATCH WITH count RETURN max ORDER BY LIMIT | fused-with, matcher, stream-aggregate | 64 | — |
| mixed-deep | M | `0f5f99d53f` | MATCH WHERE CONTAINS RETURN count ORDER BY LIMIT | fused-return, source-scan, stream-aggregate, string-seed | 58 | — |
| mixed-skew | M | `7204bd180d` | MATCH RETURN count ORDER BY LIMIT | partition, scalar-columns | 20 | — |
