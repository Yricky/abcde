# Iterator layout variations

Public synchronous loops covering an expression used as an inner iterable,
a sibling branch between close and done, a repeated body, and nested handlers
with a shared continuation.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_layout&1' --output "o$opt.abc" source.js
done
```
