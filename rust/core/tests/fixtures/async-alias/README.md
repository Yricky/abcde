O2 keeps the async object in v0 and an isolated copy in v1 for the outer
rejection handler. It repeats the copy on the rejection path of the final
await. O0 keeps a single local register.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&alias&1' --output "o$opt.abc" source.js
done
```
