# Results carried across break

The optimizer carries loop results through the normal close and the
missing-return edge. Both paths must select the same incoming values.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_result&1' --output "o$opt.abc" source.js
done
```
