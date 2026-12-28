# Iterator register allocation

These public examples exercise a loop-carried sum, a conditional update
of the last selected item and the empty iterator path.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_copies&1' --output "o$opt.abc" source.js
done
```
