The compiler places a lexical environment before asyncfunctionenter. The
callback captures a mutable slot shared across suspension and independent
between invocations. Regenerate from this directory with DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&async_capture&1' --output "o$opt.abc" source.js
done
```
