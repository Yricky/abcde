# Pending exception through cleanup

The public module exercises completion sentinels, recovered and unrecovered
throws, return values, cleanup error precedence, and a rejected await.

Both generated versions of `returned` protect the inlined call to `finish`
before its return. If this call throws, the exception table routes it to a
second copy of `finish`. The test uses those serialized edges for this case
and compares all other outcomes with the public input.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&cleanup&1' --output "o$opt.abc" source.js
done
```
