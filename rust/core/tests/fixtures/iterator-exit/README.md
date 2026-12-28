# Abrupt iterator completion

The public fixture covers value and void returns, effects in a return
expression, break, and explicit throw in a synchronous for-of loop.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_exit&1' --output "o$opt.abc" source.js
done
```
