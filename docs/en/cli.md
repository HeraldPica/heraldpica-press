# Command output

For commands that accept `--json`, read a single response from standard output. Check the `ok` field before consuming `data`. A failed command reports an error code and a message.

| Exit code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Internal error |
| 2 | Invalid arguments |
| 3 | Invalid input |
| 4 | Missing dependency |
| 5 | Rendering failure |
| 6 | Verification failure |
