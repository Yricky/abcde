# Iteration inside a protected region with final cleanup

The compiler emits an independent exceptional IteratorClose and pending
exception marker for finally. Verify cleanup ordering for synchronous and
asynchronous failures, including a user-thrown undefined.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_finally&1' --output "o$opt.abc" source.js
done
```
