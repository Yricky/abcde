# Mutable receiver register

An optimized local that initially holds the receiver can be reused after
the last source-level read of this. The original JavaScript receiver remains
immutable and nested functions retain independent receiver bindings.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&receiver_slot&1' --output "o$opt.abc" source.js
done
```
