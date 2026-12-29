# Sendable class recovery and diagnostics

Public TypeScript in the compiler's lowered form: the constructor's `"use sendable"` directive represents the sendable marker normally introduced by the ArkTS frontend.

```sh
es2abc --module --merge-abc --target-api-version 18 --opt-level 2 --record-name '&sendable&1' --output o2.abc source.ts
```

The original `o2.abc` includes a shared field and the `ldhole`, `sta`, `callruntime.definesendableclass` sequence. The structural index exposes its constructor, methods, field key and type mask. Recovery emits a typed declaration in both Ark views and preserves the original assignment in the constructor.

The following ABC 13.0.1.0 fixtures cover fieldless classes, instance and static methods, eager and lazy module reads and the Ark-specific constructor directive.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&shared&1' --output "fieldless-o$opt.abc" fieldless.ts
done
es2abc --module --merge-abc --target-api-version 18 --opt-level 2 \
  --record-name '&eager&1' --output eager.abc eager.ts
```

Authoritative OHOS sources under `/opt/ohos/arkcompiler/ets_runtime`:

- `ecmascript/interpreter/interpreter-inl.cpp:7719`: definesendableclass calls CreateSharedClass and requires JSSharedFunction.
- `ecmascript/stubs/runtime_stubs-inl.h:1105`: RuntimeCreateSharedClass accepts shared bases or Hole, marks the method sendable, obtains SendableEnv, separates the trailing field-type literal, constructs shared static and instance layouts, and sets SENDABLE inheritance.
- The inheritance implementation explicitly treats Hole as no superclass.

The source path requires ArkTS, a verified constructor and member layout, a supported instance field layout, no shared superclass, and supported external reads. Additional field layouts, inheritance and sendable environments still require recovery. Plain standard-JS .mjs has no shared-class equivalent.
