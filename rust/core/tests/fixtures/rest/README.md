# Rest parameters

Public functions with rest-only, fixed and optional arguments, an arrow,
an async method, a constructor and an instance method.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&rest&1' --output "o$opt.abc" source.js
done
```
