# Async arrows

These fixtures cover kind 6 closures, captured arguments, a lexical receiver and rejection. Rebuild both ABC 13 fixtures with DevEco es2abc in this directory.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&arrows&1' --output "o$opt.abc" source.js
done
```
