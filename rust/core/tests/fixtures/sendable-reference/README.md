# Sendable reference category without a serialized type name

Rebuild the ABC 13 fixtures with DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&sendable_reference&1' --output "o$opt.abc" source.ts
done
```
