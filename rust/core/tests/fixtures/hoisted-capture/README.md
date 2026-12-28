# Hoisted lexical initialization

The public module covers sibling functions, mutual recursion and the shared
binding of a hoisted variable reached through another closure.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&hoisted_capture&1' --output "o$opt.abc" source.js
done
```
