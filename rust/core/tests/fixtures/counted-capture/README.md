# Capturing bindings in a counted loop

Each iteration creates a distinct lexical environment. The increment operates on
a copy of the previous index. The callbacks in both can update that index.
The filter and until examples cover skipped assignments and early returns.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&counted_capture&1' --output "o$opt.abc" source.js
done
```
