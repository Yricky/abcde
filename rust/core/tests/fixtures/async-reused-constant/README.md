# Reused async resume constant fixtures

Public JavaScript compiled with DevEco es2abc, ABC 13.0.1.0:

```sh
es2abc --module --merge-abc --opt-level 0 --record-name '&async-reused-constant&1' --output o0.abc source.js
es2abc --module --merge-abc --opt-level 2 --record-name '&async-reused-constant&1' --output o2.abc source.js
```

O2 keeps numeric THROW mode 1 in a local register across three awaits, then reuses that register for the final method call and catch logging. A whole-function unique-write check wrongly rejects this pattern. Recovery proves definite numeric-one at each comparison (including definitions after guards and early exits) over normal and exceptional control flow, including backedges and failed-write prestates.

Raw/simplified Node source comparisons cover successful thenables, each await rejection, synchronous final-call failure, catch logging, rejected catch and suspension order. A decoded instruction mutation clobbers the constant before its use and must be rejected. Unit tests distinguish harmless future clobbers from clobbers flowing back to the query, and prove exceptional edges use prestates. Existing async tests retain carrier/scratch/dispatch and skipped-prefix negatives.

These tests compare public source behavior in Node, not Ark VM execution. The change does not authorize carrier aliases or async finally completion protocols.
