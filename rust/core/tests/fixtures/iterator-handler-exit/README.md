# Exits from protected iterator bodies

Public for-of loops with a terminal handler or a separate return
or break path outside the user try.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_handler_exit&1' --output "o$opt.abc" source.js
done
```
