# ABC 24 basic compatibility

Public synthetic JavaScript, compiled by the installed DevEco es2abc without modifying the resulting headers:

```sh
es2abc --module --merge-abc --target-api-version 24 --opt-level 0 --record-name '&abc24&1' --output o0.abc source.js
es2abc --module --merge-abc --target-api-version 24 --opt-level 2 --record-name '&abc24&1' --output o2.abc source.js
```

Both files declare ABC 24.0.0.0. `./dep.js` is an external test dependency; the Node test provides `export const seed=37` through its module linker.

The integration test validates indexed parsing and on-demand browser metadata/code consistency, bytecode decoding, imports/exports, closure invocation isolation, class construction/method descriptors, and explicit-receiver calls. Raw and simplified complete recovered modules are compared with the original source in Node. Separate tests cover the exact version whitelist, all six ISA-24 named-call encodings (including wide/range, string ID and truncation), and preserve raw instruction names.

The ISA schema was already version 24 in the repository. These real fixtures use existing callthis opcodes; named-call opcodes are decoded/browsable but still require separate verified source lowering. Basic container compatibility does not claim support for every opcode or runtime protocol, nor Ark VM equivalence.
