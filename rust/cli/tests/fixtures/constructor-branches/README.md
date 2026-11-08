# Forward-branch and captured-this constructors

Public synthetic TypeScript compiled by the local DevEco es2abc, ABC 13.0.1.0,
compiler SHA-256 `d192e47cd8786decd81c95258fd0b158813aa20d394d31801a3414e0d8300c52`:

```sh
es2abc --module --merge-abc --record-name '&constructor_branches&1' --opt-level 0 --output o0.abc source.ts
es2abc --module --merge-abc --record-name '&constructor_branches&1' --opt-level 2 --output o2.abc source.ts
```

The integration test compares original source with raw and simplified recovered
modules in Node: default arguments, optional fields, captured receiver identity,
subclass new.target, base object substitution, and thrown identity. Byte mutations
reject skipped/double super, loops, entering the receiver binding sequence,
arbitrary captured-slot writes, early capture, undefined returns, ordinary
initialized captures masquerading as receivers, and nontransparent handlers.

The recovery proof follows dynamic es2panda `ir/expressions/callExpression.cpp`
(saved result, old receiver duplicate guard, receiver publication) and
`ets_runtime/ecmascript/stubs/runtime_stubs-inl.h`
`RuntimeThrowIfSuperNotCorrectCall`: mode 0 rejects both Hole and undefined;
mode 1 rejects any previously initialized receiver. The native-receiver
certificate therefore cannot be inferred from generic lexical initialization.

No private application bytecode or private application execution is included.
