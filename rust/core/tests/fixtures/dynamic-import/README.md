# Dynamic import fixtures

Public synthetic source, compiled with DevEco es2abc (ABC 13.0.1.0):

```sh
es2abc --module --merge-abc --opt-level 0 --record-name '&dynamic_import&1' --output o0.abc source.js
es2abc --module --merge-abc --opt-level 2 --record-name '&dynamic_import&1' --output o2.abc source.js
```

Raw and simplified output is compared with the source in Node. Coverage includes native Promise creation, namespace identity, then-chaining, protected import, await, asynchronous rejection instead of synchronous catch, and rejection reason identity. Unknown specifiers remain rejected. Separate proof unit tests cover string register copies, clobbers, effect barriers and block boundaries. Exception tests cover an empty catch sharing a terminal void return with normal completion.

OHOS evidence in `/opt/ohos/arkcompiler/ets_runtime`: `ecmascript/interpreter/interpreter-inl.cpp` DYNAMICIMPORT checks abrupt completion before updating ACC; `ecmascript/stubs/runtime_stubs-inl.h` RuntimeDynamicImport creates the Promise capability and queues the raw specifier; `ecmascript/builtins/builtins_promise_job.cpp:206` DynamicImportJob performs ToString and rejects on failure. Native JS import converts the specifier during expression evaluation, so this recovery only accepts proven primitive strings. It does not rewrite arbitrary object specifiers or introduce an extra Promise job.

Serialized requests are preserved verbatim, including Ark normalized URLs. Their execution requires the original module context and a compatible host loader. Node tests validate source semantics using public host-compatible requests, not Ark VM equivalence or private application execution.
