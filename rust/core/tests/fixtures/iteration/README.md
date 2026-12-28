# Synchronous iteration

The public input exercises zero-length compiler rethrows, protected property reads, sequential loops, branches, continue and conditional values. Rebuild both ABC 13 fixtures with DevEco es2abc in this directory.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&loops&1' --output "o$opt.abc" source.js
done
```

The Node comparison in `tests/iteration.rs` runs the public input and both recovered versions with custom iterators. It checks receiver binding, getters, completion order and error identity when closing fails.
