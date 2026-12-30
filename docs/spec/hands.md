# Hands

r[hands.registration]
At startup a hand opens a service connection to its configured kernel and waits for readiness. It uses a separate caller key to publish an external mutation for its service key. When given an identity file, the hand keeps its service key there and its caller key in the sibling file with `.caller` appended. Its binding name is `hand/` followed by eight random alphanumeric characters. The hand prints the name after the kernel acknowledges registration.

r[hands.metadata]
A hand accepts mutation calls on its service connection. With no arguments, `version` returns 1 and `public-key` returns the hand’s service public key string. Unknown selectors and malformed requests fault.

r[hands.execution]
Each command runs in a fresh `bash -c` in the hand’s working directory with stdin at EOF. A second command can finish while the first still runs. Each caller receives its own output.

r[hands.bash]
`bash` accepts a pair of timeout seconds and command text. Samples carry combined stdout and stderr so far in `output`. The `exit-code` field is `()` while the command runs and a number in the final result.

r[hands.text-output]
Text output preserves UTF-8 characters split across reads and displays malformed sequences as U+FFFD. More than 64 MiB of decoded text faults. A printed reply must also fit the control frame limit.

r[hands.timeout]
A timeout must be positive and representable as a deadline. Expiry kills the running shell. A text call returns code 124 after output EOF, which a descendant can delay. A blob call also applies the deadline to its pipes and reports timeout as a fault with code 124.

r[hands.blob]
`bash-blob` takes the same pair as `bash`. A successful call returns one final blob handle for its exact stdout bytes. No intermediate output is published.

r[hands.blob-error]
A failed or timed-out blob command returns a fault with the exit code and at most the first 4096 bytes of stderr decoded as text. Its stdout is discarded.
