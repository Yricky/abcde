# Native property enumeration

Verify for-in property enumeration, early return, a continue path and a nested
counted loop. Both optimization levels retain the acquisition handler.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&enumeration&1' --output "o$opt.abc" source.js
done
```
