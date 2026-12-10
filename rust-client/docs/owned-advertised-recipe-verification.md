# Owned 26.2 advertised-recipe verification

This is a disposable fixture, not a public or general recipe book. The backend
was pinned Minestom 26.2 (Java protocol 776), reached through pinned Velocity
and EaglerXServer over TLS 1.3, inside a numeric-loopback-only namespace.
Chromium rendered the world with WebGL2 and sent the same trusted controls
present in the packaged browser. Each case used a fresh connection and process.

| Display advertised | Browser actions seen by peer | Native readback |
| --- | --- | --- |
| 103, valid four-plank recipe | Table, fill 103, pickup | Menu revisions 1/2/3, four planks in cursor |
| 308, valid four-plank recipe | Table, fill 308, pickup | Menu revisions 1/2/3, four planks in cursor |
| 103, then removed | Table only | Revision 1, empty cursor, no inventory or terrain edits |

Each world also advertised display ID 7 as a one-plank decoy. The same
signed keepalive connection remained alive after the verified result or
revocation. The positive harness supplies one recipe, while the actual
Minestom click path handles the pickup. The native backend verified the
disposable player's full inventory and the terrain baseline at teardown.
No account or public server was used.

Verified browser Wasm SHA-256:
`b8f33822a0fdd930d0b7ea027fbda427097dbae3e80a5658c6d084c81aa897d7`.

The fixed-ID parent separately verified storage, close, and resumed movement.
This advertised-ID run does not establish those three steps on the same
fresh connection, vanilla recipe coverage, normal socket closure, or
physical Android/Chromebook playability.
