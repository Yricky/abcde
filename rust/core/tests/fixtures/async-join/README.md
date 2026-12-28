# Async continuations

O2 can jump from the resume-mode check to a shared continuation, or to
the next loop test. O0 retains ordinary fallthroughs.

Rebuild the ABC 13 fixtures in this directory using DevEco es2abc.

```sh
for opt in 0 2; do
  es2abc --module --merge-abc --target-api-version 18 --opt-level "$opt" \
    --record-name '&async_join&1' --output "o$opt.abc" source.js
done
```
