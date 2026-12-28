These modules exercise array initialization across calls, construction,
coercion and branch joins, plus a catch observing a thrown object.
Regenerate with DevEco es2abc in this directory.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&arrayflow&1' --output "o$opt.abc" source.js
done
```
