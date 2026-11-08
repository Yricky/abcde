# Compiler constructor-guard fixtures

`source.ts` is public synthetic test source. `o0.abc` and `o2.abc` were produced with the local DevEco es2abc (ABC 13.0.1.0), SHA-256 `d192e47cd8786decd81c95258fd0b158813aa20d394d31801a3414e0d8300c52`:

```sh
es2abc --module --merge-abc --record-name '&constructor_guard&1' --opt-level 0 --output o0.abc source.ts
es2abc --module --merge-abc --record-name '&constructor_guard&1' --opt-level 2 --output o2.abc source.ts
```

The test recovers the complete module and executes native Error subclass behavior and the original exception identity when message conversion throws. The separate serialized fixture covers the real HAP's receiver reload and catch save/reload variant, including malformed-handler rejection. No private application bytecode is included.
