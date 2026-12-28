# Iterator snapshots of an ordinary method receiver

Synchronous and async cases use the same receiver in the loop and catch.
The sibling example preserves an observable call between independent loops.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&iterator_receiver&1' --output "o$opt.abc" source.js
done
```
