# Shared Ark modules and ordinary named consumers

Rebuild both optimization levels from this directory with DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --merge-abc --target-api-version 18 --opt-level "$opt" --output "o$opt.abc" @files.txt
done
```
