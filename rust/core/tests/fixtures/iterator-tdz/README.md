# Imported binding guards and exception snapshots

O2 may refresh exception registers between a binding read and a TDZ guard.
The catch and the iterator's return method must observe the same outcome
when invoked before and after dependency evaluation.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_tdz&1' --output "o$opt.abc" source.js
done
```
