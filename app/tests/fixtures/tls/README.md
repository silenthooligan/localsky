# TLS test fixtures

Certificates and keys made only for the tests of `LOCALSKY_EXTRA_CA_CERTS` and
the notification test. They protect nothing.

| File | What it is |
|---|---|
| `private-ca.crt` | A certificate authority that stands in for an operator's own |
| `private-server.crt`, `private-server.key` | A server certificate from it, with its key |
| `system-ca.crt` | A second authority that stands in for the system's trusted roots |
| `system-server.crt`, `system-server.key` | A server certificate from it, with its key |

The server certificates name only `localhost` and `127.0.0.1`. The keys of the
two authorities were thrown away and are not in the tree, so nobody can issue
another certificate from them. Nothing outside these tests trusts either
authority. A secret scanner that reports the two `.key` files here has found the
test keys described above.
