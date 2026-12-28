# Loops and exception regions

The public input tests a protected loop, a loop containing a handler, and
nested loops with an early return.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&protected_loops&1' --output "o$opt.abc" source.js
done
```
