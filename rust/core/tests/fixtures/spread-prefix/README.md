# Array spread with a prefix

Private dense arrays with fixed and computed initial entries, a conditional
iterable, an exception handler and a rest parameter forwarded to another call.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&spread_prefix&1' --output "o$opt.abc" source.js
done
```
