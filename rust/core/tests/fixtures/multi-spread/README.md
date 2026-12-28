# Consecutive array expansions

The first input can have observable iteration effects before evaluating
a later property or call. The growing destination must remain private.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&multi_spread&1' --output "o$opt.abc" source.js
done
```
