`input.abc` (O0) and `input-o2.abc` (O2) were generated from the adjacent JavaScript source with the DevEco es2abc compiler (ABC 13.0.1.0):

```sh
es2abc --module --target-api-version 13 --opt-level 0 --output input.abc input.js
es2abc --module --target-api-version 13 --opt-level 2 --output input-o2.abc input.js
```

The checked-in binaries keep regression tests independent of the compiler installation. `async_await.rs` decompiles each async function at both optimization levels and compares execution with this original source in Node, including rejection identity, user catch behavior, thenable assimilation and microtask ordering. `twice` at O2 exercises the compiler's hoisted THROW resume-mode constant; O0 emits an immediate constant at each await.

`optional` exercises shared null/undefined CFG leaves inside a user catch. Differential cases cover each nullish/boolean branch and getter, method-call and finish-call failures.
