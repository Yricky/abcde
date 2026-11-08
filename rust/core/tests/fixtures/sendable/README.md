# Sendable capability diagnostic

Public TypeScript in the compiler's lowered form: the constructor's `"use sendable"` directive represents the sendable marker normally introduced by the ArkTS frontend.

```sh
es2abc --module --merge-abc --target-api-version 18 --opt-level 2 --record-name '&sendable&1' --output o2.abc source.ts
```

This produces ABC 13.0.1.0 with `ldhole; sta; callruntime.definesendableclass`. The test asserts explicit `unsupported_sendable_class`, not successful recovery and not an internal-value-leak diagnosis. This is a diagnostic fix only: no ordinary class is emitted in place of a shared class.

Authoritative OHOS sources under `/opt/ohos/arkcompiler/ets_runtime`:

- `ecmascript/interpreter/interpreter-inl.cpp:7719`: definesendableclass calls CreateSharedClass and requires JSSharedFunction.
- `ecmascript/stubs/runtime_stubs-inl.h:1105`: RuntimeCreateSharedClass accepts shared bases or Hole, marks the method sendable, obtains SendableEnv, separates the trailing field-type literal, constructs shared static and instance layouts, and sets SENDABLE inheritance.
- The inheritance implementation explicitly treats Hole as no superclass.

Full source support requires a separate Sendable class kind, field-type literal recovery, shared inheritance/layout constraints, sendable environment/access operations, and an Ark-aware output/runtime contract. Treating the instruction as ordinary defineclasswithbuffer would discard observable semantics. Plain standard-JS .mjs has no shared-class equivalent.
