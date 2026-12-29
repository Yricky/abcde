# Re-exported lazy live bindings and an eager request to the same URL

Rebuild the ABC 13 fixtures with DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&lazy_reexport&1' --output "o$opt.abc" source.ts
done
```

The second fixture forwards a live binding from the existing shared Ledger record.

```sh
es2abc --merge-abc --target-api-version 18 --opt-level 2 --output shared.abc @files.txt
```
