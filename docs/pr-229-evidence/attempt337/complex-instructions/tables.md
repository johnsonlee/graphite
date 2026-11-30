| Case, 8 graphs, one request | base | a336 | a337b |
| --- | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | 4,229,881,718 | 4,233,033,380 (+0.075%) | 3,854,147,145 (-8.883%) |
| `bi-global-target-support` | 4,958,795,413 | 4,959,140,517 (+0.007%) | 4,557,476,793 (-8.093%) |
| `bi-two-hop-dataflow` | 8,375,672,765 | 8,358,768,055 (-0.202%) | 7,355,039,505 (-12.186%) |
| `bi-dataflow-degree-histogram` | 7,126,333,987 | 7,109,772,224 (-0.232%) | 6,398,399,880 (-10.215%) |
| `bi-dataflow-optional-sinks` | 13,031,510,059 | 10,877,420,833 (-16.530%) | 9,507,877,525 (-27.039%) |
| `bi-dependency-co-use` | 3,210,083,715 | 3,203,190,398 (-0.215%) | 3,042,957,217 (-5.206%) |

responses: 6 distinct bodies over 6 cases, 3 arms, two requests each
| `bi-caller-dependency-rollup` | `partition_node_offset` | 22,180,342 | 22,180,342 | 22,180,342 |
| `bi-caller-dependency-rollup` | `Graph::call_site_scalar_strings` | 11,090,464 | 11,090,464 | 11,090,464 |
| `bi-caller-dependency-rollup` | `memcmp (libc)` | 51,491,179 | 51,823,664 | 51,040,654 |
| `bi-two-hop-dataflow` | `Graph::node_tag` | 50,434,829 | 51,607,732 | 51,607,732 |
| `bi-two-hop-dataflow` | `memcmp (libc)` | 141,735,089 | 142,135,943 | 140,320,373 |
| `bi-dataflow-optional-sinks` | `Graph::node_tag` | 44,947,083 | 45,992,364 | 45,992,364 |
| `bi-dataflow-optional-sinks` | `memcmp (libc)` | 214,089,314 | 223,227,325 | 225,469,811 |
