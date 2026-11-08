# Default constructor forwarding fixtures

These are public synthetic TypeScript/JavaScript classes with compiler-generated
constructors. No private application bytecode is included. The O0 fixture copies
the hidden function through local registers; O2 reads the hidden function directly.
Both contain `callruntime.supercallforwardallargs` followed by the saved-result,
duplicate-this check and restored-result protocol. Field initialization follows
that binding and the final receiver check remains validated.

Generated with local DevEco `es2abc` (ABC 13.0.1.0), compiler SHA-256
`d192e47cd8786decd81c95258fd0b158813aa20d394d31801a3414e0d8300c52`:

```sh
es2abc --module --merge-abc --record-name '&constructor_forwarding&1' --opt-level 0 --output o0.abc source.ts
es2abc --module --merge-abc --record-name '&constructor_forwarding&1' --opt-level 2 --output o2.abc source.ts
```

Fixture hashes:

- O0: `999c3e8863be2b465397414a48e830dfece39447acd27efd91459823dbcc9447`
- O2: `2406b4b967fee9a8a0e46a828be977426c89634d953c335d99aed5a9bbc47cba`

Runtime reference inspected in the OHOS checkout at
`ohos-source`:

- `arkcompiler/ets_frontend/es2panda/ir/expressions/callExpression.cpp`,
  `CompileSuperCallWithSpreadArgs`: generated constructors use the forwarding
  opcode since API 13; explicit user spread follows a different protocol.
- `arkcompiler/ets_runtime/ecmascript/interpreter/interpreter-inl.cpp`,
  `CALLRUNTIME_SUPERCALLFORWARDALLARGS_PREF_V8`: retrieves the operand function,
  current new.target and actual frame argument count.
- `arkcompiler/ets_runtime/ecmascript/stubs/runtime_stubs-inl.h`,
  `RuntimeSuperCallForwardAllArgs`: copies argument values from the frame into
  call info and constructs the superclass. It never invokes an iterable.

The test compares original source and both full/readable recovered output for
argument counts (including more than declared formals), undefined values,
new.target, inheritance, changed superclass, reused replacement objects, and
superclass/field exceptions. A fresh own iterator in the emitted adapter reads
only untouched strict arguments data properties; native super still performs
constructor lookup, construction and this binding. Its additional intrinsic
assumption is the standard `Symbol.iterator` key, reported in diagnostics.

Recovered construction must also succeed with poisoned Array iterator and
`%ArrayIteratorPrototype%.next` hooks. Node 20.20.2 invokes those
hooks for an implicit source constructor, so the portable test compares that
recovered case to the unpoisoned original oracle. Node 26.11.1 forwards directly;
on Node 26+ the test also compares against the poisoned original source. Use
`ABCDE_NODE=/path/to/node` to select a runtime. The tests do not modify the user's
Node configuration.

Mutated synthetic bytecode additionally tests rejection of unknown/captured
constructors, arguments exposure or mutation before forwarding, malformed this
binding, constructor-function escapes (including interior range arguments),
unproven returns, and use outside a derived class. A second explicit native
super call checks that construction happens before its duplicate-binding error.
