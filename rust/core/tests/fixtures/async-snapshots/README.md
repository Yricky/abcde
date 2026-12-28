# Async snapshots

Protected returns and await refreshes can carry copies of a callback,
an argument or the original receiver. The wrapper settles precisely once.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&async_snapshots&1' --output "o$opt.abc" source.js
done
```
