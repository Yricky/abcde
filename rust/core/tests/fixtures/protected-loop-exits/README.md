# Branch-specific loop results and exceptional exits from protected bodies

Rebuild the ABC 13 fixtures with DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&protected_loop_exits&1' --output "o$opt.abc" source.js
done
```
