# Lexical environments in iterator bodies

Closures from different iterations must retain different bindings. Two closures
from the same iteration share a mutable slot. The nested case uses both scopes.
A deferred binding is read before and after its first store on each iteration.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iteration_capture&1' --output "o$opt.abc" source.js
done
```
