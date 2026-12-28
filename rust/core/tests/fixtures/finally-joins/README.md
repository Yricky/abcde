# Pending exceptions across control-flow joins

The optimizer carries user values alongside a pending exception,
shares a continuation with an alternative branch, or runs a protected
or suspending operation as part of the cleanup.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&finally_joins&1' --output "o$opt.abc" source.js
done
```
