# Handler continuations

An early return from a protected body leaves the exception path sharing
a continuation with a sibling conditional or the next loop iteration.
The nested case also puts a second try inside a handler.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&handler_continuations&1' --output "o$opt.abc" source.js
done
```
