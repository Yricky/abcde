# Nested array initialization fixtures

Public synthetic source; no private HAP bytecode is included. Generated with DevEco es2abc (ABC 13.0.1.0):

```sh
es2abc --module --merge-abc --opt-level 0 --record-name '&nested_array&1' --output o0.abc source.js
es2abc --module --merge-abc --opt-level 2 --record-name '&nested_array&1' --output o2.abc source.js
```

Tests compare raw and simplified recovered functions with the original source in Node: private nested object definitions, closure creation without execution, descriptor flags, inferred function name/length, function identity, getter count and exception identity through a catch. Mutated instruction tests keep unknown receivers and escaped aliases rejected.

The failing real pattern is `createemptyarray; createobjectwithbuffer; ...; definepropertybyname routeName; definefunc; definepropertybyname builder; lda object; stownbyindex array`. The old tracker cleared every allocation at each named definition and at function creation.

OHOS evidence: `/opt/ohos/arkcompiler/ets_runtime/ecmascript/interpreter/interpreter-inl.cpp`, DEFINEPROPERTYBYNAME/DEFINEFIELDBYNAME call `SlowRuntimeStub::DefineField` with a constant string key and preserve ACC; DEFINEFUNC creates the closure with the current environment without executing it. Fixed-name own data definitions on proven private ordinary objects cannot call inherited setters or object-key coercion. Unknown receivers and computed definitions remain conservative barriers; storing an allocation still invalidates its aliases. Capturing an allocation through a lexical store already invalidates it before closure creation.

The tests are Node source comparisons, not Ark VM differential execution. Standard Object/Reflect intrinsics are assumed unchanged, as in the existing property lowering.

Array receivers stay conservative because fixed-name array length definitions can coerce the stored value. Regression checks preserve coercion and thrown-value identity and reject later own stores after such a definition.
