| Task | Form | Tokens | Token characters | Depth | Bindings | Construct families |
|---|---|---:|---:|---:|---:|---|
| composite-demand-control | Expanded | 136 | 385 | 2 | 7 | comprehension, explicit reification, fallible action scope |
| composite-demand-control | Canonical | 136 | 358 | 2 | 7 | comprehension, explicit reification, fallible action scope |
| composite-effect | Expanded | 241 | 619 | 2 | 21 | explicit reification, fallible action scope, higher-order application, qualified library call |
| composite-effect | Canonical | 218 | 568 | 2 | 19 | applicative lift, bind pipeline, explicit reification, fallible action scope, higher-order application, tacit input |
| composite-model | Expanded | 164 | 448 | 2 | 15 | dense literal, explicit reification, fallible action scope, higher-order application, qualified library call |
| composite-model | Canonical | 122 | 322 | 2 | 11 | axis qualification, comprehension, dense literal, fallible action scope, mapped contraction, tacit input |
| composite-reconciliation | Expanded | 405 | 1078 | 3 | 20 | explicit reification, fallible action scope, higher-order application, seeded scan |
| composite-reconciliation | Canonical | 250 | 744 | 2 | 12 | comprehension, fallible action scope, higher-order application, immutable edit bundle, intrinsic inclusive scan, key qualification, projection path, tacit input |
| composite-stream | Expanded | 154 | 618 | 2 | 15 | explicit reification, fallible action scope |
| composite-stream | Canonical | 111 | 374 | 2 | 8 | comprehension, explicit reification, fallible action scope, seeded scan, tacit input |
| composite-symbol-control | Expanded | 56 | 112 | 1 | 6 | fallible action scope |
| composite-symbol-control | Canonical | 56 | 92 | 1 | 6 | fallible action scope, symbolic callable |

| Task | Phase | Expanded | Canonical | Saved |
|---|---|---:|---:|---:|
| composite-demand-control | inputs | 36 | 36 | 0 |
| composite-demand-control | bridge-demand | 72 | 72 | 0 |
| composite-demand-control | output | 28 | 28 | 0 |
| composite-effect | imports | 2 | 2 | 0 |
| composite-effect | inputs | 26 | 26 | 0 |
| composite-effect | bridge-lift | 7 | 6 | 1 |
| composite-effect | bridge-bind | 56 | 46 | 10 |
| composite-effect | contextual | 59 | 38 | 21 |
| composite-effect | bridge-result | 51 | 51 | 0 |
| composite-effect | output | 40 | 49 | -9 |
| composite-model | imports | 2 | 0 | 2 |
| composite-model | inputs | 33 | 33 | 0 |
| composite-model | tensor | 23 | 21 | 2 |
| composite-model | bridge-residuals | 33 | 11 | 22 |
| composite-model | loss | 44 | 28 | 16 |
| composite-model | output | 29 | 29 | 0 |
| composite-reconciliation | inputs | 91 | 91 | 0 |
| composite-reconciliation | bridge-join | 147 | 30 | 117 |
| composite-reconciliation | variance | 61 | 27 | 34 |
| composite-reconciliation | bridge-record | 55 | 51 | 4 |
| composite-reconciliation | output | 51 | 51 | 0 |
| composite-stream | inputs | 7 | 7 | 0 |
| composite-stream | transform | 54 | 24 | 30 |
| composite-stream | bridge-window | 44 | 32 | 12 |
| composite-stream | bridge-scan | 12 | 11 | 1 |
| composite-stream | output | 37 | 37 | 0 |
| composite-symbol-control | inputs | 14 | 14 | 0 |
| composite-symbol-control | bridge-callable | 26 | 26 | 0 |
| composite-symbol-control | output | 16 | 16 | 0 |

| Task | Expanded | Canonical | Saved | Bridge E | Bridge C |
|---|---:|---:|---:|---:|---:|
| composite-demand-control | 136 | 136 | 0 | 72 | 72 |
| composite-effect | 241 | 218 | 23 | 114 | 103 |
| composite-model | 164 | 122 | 42 | 33 | 11 |
| composite-reconciliation | 405 | 250 | 155 | 202 | 81 |
| composite-stream | 154 | 111 | 43 | 56 | 43 |
| composite-symbol-control | 56 | 56 | 0 | 26 | 26 |
| **Total** | 1156 | 893 | 263 | 503 | 336 |
