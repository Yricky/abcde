# Array and argument spread

Fixtures are emitted by DevEco es2abc for a single spread into an empty private array. The generated method, detached and constructor calls consume the materialized argument list.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&spread&1' --output "o$opt.abc" source.js
done
```
