# Deferred lexical capture fixtures

`source.ts` is public, JavaScript-compatible TypeScript. Generate with DevEco Studio's bundled es2abc (ABC 13.0.1.0), without Gradle:

```sh
ES2ABC=/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/ets/build-tools/ets-loader/bin/ark/build-mac/bin/es2abc
"$ES2ABC" --module --merge-abc --opt-level 0 --record-name '&deferred&1' --output O0.abc source.ts
"$ES2ABC" --module --merge-abc --opt-level 2 --record-name '&deferred&1' --output O2.abc source.ts
```

`deferred_capture.rs` compares raw and simplified output against the source in Node at O0/O2. Cases cover closure creation before initialization, early invocation (ReferenceError), initialized undefined, shared writes, independent parent invocations, an escaping reader after a failed initializer, child-local catch dispatch, and writes attempted before initialization. A poisoned global matching the generated TDZ helper's local name cannot bypass its native lexical TDZ. The O2 async capture additionally tests that lexical recovery consumes the already-normalized exception layout; this compiler's O0 async prelude remains unsupported independently of deferred captures.

The owner stores an initialization bit only for bindings captured before definite initialization. A deferred read checks that bit before exposing its scalar value. No Hole sentinel or fabricated public undefined value represents an uninitialized binding. An initialized undefined value has its bit set and reads normally. Deferred template requirements explicitly expose `initialized_binding`; already-initialized templates retain their scalar binding contract.

Only an immediate effect-free TDZ guard is accepted. The shared import timing proof verifies identical exception dispatch, identical serialized region membership, and that a catch cannot observe register copies skipped by moving the guard to the read. Unit tests reject handler-visible copies, changed dispatch, intervening calls and branches; an end-to-end fixture mutation also rejects adjacent try regions sharing one handler, because the original pure load region can otherwise disappear during contraction; copies overwritten before handler use are accepted. Captured Hole/internal resets and repeated environment allocations (including exception backedges) remain rejected. Creation snapshots keep their original initialization facts; creating or reading a closure does not initialize its owner's binding.

Authoritative runtime inspected under `/opt/ohos/arkcompiler/ets_runtime/ecmascript/interpreter/interpreter-inl.cpp`:

- `LDLEXVAR_IMM4_IMM4` reads the shared environment property into ACC without a TDZ throw.
- `STLEXVAR_IMM4_IMM4` stores ACC in that same property.
- `THROW_UNDEFINEDIFHOLE_PREF_V8_V8` and `THROW_UNDEFINEDIFHOLEWITHNAME_PREF_ID16` perform the conditional Hole check and exception dispatch.
- `NEWLEXENV_IMM8` creates and installs the invocation's lexical environment.

This change does not broaden derived-constructor control flow or captured-this protocols.
