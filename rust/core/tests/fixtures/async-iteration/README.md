# Async iterator context

These ordinary async functions use synchronous for-of loops and catch
handlers. The optimizing compiler spills and restores its promise carrier.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&async_iteration&1' --output "o$opt.abc" source.js
done
```
