# Derived receiver captures

A generated forwarding constructor stores the receiver for a field arrow.
Further classes have arrows with their own environment and another
function that reads the receiver through multiple captured frames.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&constructor_capture&1' --output "o$opt.abc" source.ts
done
```
