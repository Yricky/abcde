# Await constant after guards and early returns

Public JavaScript; generated with the current DevEco es2abc, explicitly targeting ABC 13.0.1.0:

```sh
es2abc --module --merge-abc --target-api-version 18 --opt-level 0 --record-name '&async-late-constant&1' --output o0.abc source.js
es2abc --module --merge-abc --target-api-version 18 --opt-level 2 --record-name '&async-late-constant&1' --output o2.abc source.js
```

The installed compiler now defaults to ABC 24, which the decompiler does not accept; do not regenerate these fixtures without the explicit target. The compiler SHA-256 is recorded in the validation report.

O2 initializes the await THROW-mode constant after observable setup and early-return guards. At each comparison, all reachable normal/exceptional paths must still prove numeric 1; there is no entry-prefix requirement. A mutated existing async fixture adds a genuine user exception edge bypassing the definition and must fail. Existing clobber, branch-join and backedge tests remain in place.

The guards also exercise shared branch-free getter/call/return tails split by exception tracking. Recovered raw and simplified functions are compared with the original in Node at O0/O2: missing/empty inputs, early returns, preparation failures, successful and rejected thenables, catch behavior, propagation from getters/calls, and exact effect order. This is not Ark VM execution.
