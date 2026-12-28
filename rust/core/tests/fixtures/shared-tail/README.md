# Shared branch tails

The public fixture uses short-circuit tests with a shared branching suffix, in a
try/catch and inside a synchronous iterator. Getters and callbacks make
the order and number of evaluations observable.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&shared_tail&1' --output "o$opt.abc" source.js
done
```
