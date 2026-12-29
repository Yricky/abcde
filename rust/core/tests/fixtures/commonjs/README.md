# CommonJS loader and captures

Rebuild the ABC 13 fixtures with DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --commonjs --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&legacy&1' --output "o$opt.abc" source.js
done
```
