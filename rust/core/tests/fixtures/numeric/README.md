# ToNumeric fixtures

Public JavaScript compiled with DevEco es2abc, ABC 13.0.1.0:

```sh
es2abc --module --merge-abc --opt-level 0 --record-name '&numeric&1' --output o0.abc source.js
es2abc --module --merge-abc --opt-level 2 --record-name '&numeric&1' --output o2.abc source.js
```

Raw/simplified Node comparisons cover numeric postfix results, BigInt, -0, NaN/infinities, null/undefined/booleans/strings, Symbol rejection, object coercion once with hint `number`, getter/coercion/setter order, thrown identity and no property write after failure. Replacing global Number cannot affect lowering.

OHOS evidence: `/opt/ohos/arkcompiler/ets_runtime/ecmascript/interpreter/interpreter-inl.cpp:4860`, TONUMERIC preserves Number/BigInt or invokes SlowRuntimeStub::ToNumeric and checks abrupt completion before SET_ACC. Native `-(-value)` performs ToNumeric on its inner operand exactly once; outer negation restores the numeric result, including negative zero and BigInt. No Number global or custom conversion hook is introduced.

These tests compare public source behavior in Node, not Ark VM execution.
