# Property recovery compiler fixtures

`source.ts` is JavaScript-compatible TypeScript. `O0.abc` and `O2.abc` were generated with DevEco Studio's bundled es2abc (ABC version 13.0.1.0), without Gradle:

```sh
ES2ABC=/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/ets/build-tools/ets-loader/bin/ark/build-mac/bin/es2abc
"$ES2ABC" --module --merge-abc --opt-level 0 --record-name '&property&1' --output O0.abc source.ts
"$ES2ABC" --module --merge-abc --opt-level 2 --record-name '&property&1' --output O2.abc source.ts
```

`property_recovery.rs` compares decompiled methods with this original source in Node. It covers unrelated getters during fresh-array initialization, protected getter throws, paired computed accessors, string/numeric/symbol keys, undefined versus empty symbol descriptions, getter/setter names and lengths, non-constructability, native `this`, missing-counterpart preservation, class constructor/prototype enumerability. Synthetic and mutated instructions check static `prototype` rejection, false DefineOwnProperty results on frozen targets, aliases, nested stores, local lexical captures, call arguments, self-key coercion, descriptor redefinition, unknown operand proofs, and exception-handler state boundaries.

Runtime evidence was inspected in `/opt/ohos/arkcompiler/ets_runtime`:

- `ecmascript/interpreter/interpreter-inl.cpp`, `DEFINEGETTERSETTERBYVALUE_V8_V8_V8_V8`: four register inputs, ACC's ToBoolean name flag; ACC changes to the returned receiver only on successful completion.
- `ecmascript/stubs/runtime_stubs-inl.h`, `RuntimeDefineGetterSetterByValue`: ToPropertyKey precedes static `prototype` validation, optional SetFunctionName, function-kind updates, and DefineOwnProperty. Undefined get/set fields are omitted. Class constructors/prototypes use enumerable=false. The DefineOwnProperty boolean result is ignored (it is not DefinePropertyOrThrow).
- `ecmascript/js_function.cpp`, `JSFunctionBase::SetFunctionName`: `get `/`set ` prefixes, symbol `[description]`, and no-description empty names.
- `ecmascript/js_function.cpp`, `JSFunction::NameGetter`: flag=false still changes lazy names through the updated GETTER_FUNCTION/SETTER_FUNCTION kind. Nonempty serialized names gain a prefix; empty names stay empty.
- `ecmascript/js_object.h`, `PropertyDescriptor`: with both get/set absent the runtime descriptor is writable data, with no value field.

Lowering accepts only proven ordinary allocations/class objects and unescaped `definemethod` functions or undefined. It rejects unknown callable inputs, which could have incompatible construction/home-object behavior. Method-body lowering independently rejects unsupported observable home objects. Calls remain conservative freshness barriers. Unrelated reads preserve only allocations that application code cannot reach; local class captures become invalid as soon as an operation can execute application code.

The compiler's separate `callruntime.topropertykey` opcode remains outside this change and is explicitly unsupported; static computed-name functions that emit it are not included as newly supported source fixtures.

Generated helpers assume standard Object/Reflect intrinsics and Symbol.prototype.description. They preserve coercion and definition ordering and use null-prototype descriptors.
