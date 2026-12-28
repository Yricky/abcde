# Super access through lexical receiver slots

Class methods own a receiver saved in a lexical slot. Only arrows within
the same method share the home object, including arrows with an extra
environment and static methods.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&super_lexical&1' --output "o$opt.abc" source.js
done
```
