# Multiple iterator exits

These functions cover mixed breaks and returns, multiple return sites,
a live counter following an inline close path and closures sharing one
lexical value across both iteration exits.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_multi&1' --output "o$opt.abc" source.js
done
```
