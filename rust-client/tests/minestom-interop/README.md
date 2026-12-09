# Independent protocol 776 test server

This source is an **optional test tool**, not part of the Rust or browser
runtime. It creates one 24-section Overworld column in memory, with a
supported opaque floor, a wall, and one synthetic profile. It never accepts
real identities and does not connect to an online authentication service.

Use Java 25 and the Apache-2.0 Minestom version
`net.minestom:minestom:2026.12.05a-26.2`, from
[pinned source](https://github.com/Minestom/Minestom/tree/77b69d482dfce4497809a09b0a64c678f1fb7bdf).
[Published Maven metadata](https://repo.maven.apache.org/maven2/net/minestom/minestom/2026.12.05a-26.2/minestom-2026.12.05a-26.2.module)
pins the library JAR's SHA-256 to
`902a82716fed327944e2bb7509ba9af2bb24b07199db211c6714d9dab52e7f46`.
This JAR is not self-contained. Use a separately verified, fixed runtime
classpath including its transitive jars; do not run downloads or package
installers on startup. No Java runtime, Minestom artifact, or transitive
dependency is redistributed with this client.

Compile this class into a temporary work area using the verified classpath.
For runtime, use a private network namespace with only loopback enabled and
no egress. Run the browser operator and disposable server in that same
namespace. Supply one canonical numeric port between 1024 and 65535.
The server binds only to IPv4 loopback and stops at its deadline or on
process shutdown. Never expose it or use it as a public offline-auth server.

From `rust-client/` in the same isolated environment, run the existing
[Wisp operator checks](../../docs/real-server-validation.md#operator-run-chromium-smoke)
in order: Configuration, first column, then optional observation and
wall collision. Use the exact port of this owned disposable process and
the operator's existing authorization flag. A result from this backend
does not establish official Mojang, Direct EaglerX, or gameplay parity.

## Single Creative action

The default fixture remains read-only. For exactly one Creative block break,
start a fresh disposable process with the numeric port followed by
`--one-shot-creative-test`. Use the same private loopback namespace with no
egress; do not reuse an observation session or connect other players.

From the Rust client directory, point the separate operator at that port:

```sh
node tests/local-wisp-creative-break-smoke.mjs --backend-port 25565 --authorize-one-creative-stone-break
```

The server expects one South-face break of the lower stone at `[8,1,8]`. Check
the server output for exactly one `MIN_INTEROP_ONE_SHOT_BLOCK_AIR_OK`, with no
`MIN_INTEROP_ONE_SHOT_BLOCK_AIR_FAILED`. The marker is emitted on the next
server tick only if all 98,304 fixture cells still match the original world,
except that the one stone is now air. The operator's browser report is a
separate check and cannot substitute for the server's readback.

## Read-only dimension round trip

Start a fresh disposable process with the numeric port followed by
`--dimension-round-trip-test`, in the same private loopback-only namespace.
Do not combine this with the Creative mode or use any persistent world. The
fixture runs only the dedicated Adventure test player. It reuses chunk
`(0,0)` and the same spawn pose while switching between a stone Overworld
floor and a visibly distinct Nether floor. It cancels world and inventory
writes. Each of the first two transfers requires both Player Loaded and the
server receiving grounded movement within the prepared corridor.

With the Rust preview packaged and the existing test Chromium installed,
run from the Rust client directory:

```sh
node tests/local-wisp-dimension-roundtrip-smoke.mjs --backend-port 25565 --authorize-disposable-dimension-backend
```

Cross-check exactly one each, in this order, in the server output:
`MIN_INTEROP_INITIAL_OVERWORLD_LOADED`, `MIN_INTEROP_TRANSFER_NETHER`,
`MIN_INTEROP_NETHER_LOADED`, `MIN_INTEROP_TRANSFER_OVERWORLD`, and
`MIN_INTEROP_DIMENSION_ROUND_TRIP_OK`. A missing, duplicated or failed marker
is not a passing server-side result. The browser independently requires two
Respawns, three fresh local views/readiness packets, two physically held W
repeats not moving the new world, and a clean stop on one connection.

## Direct EaglerX read-only fixture

Use a fresh disposable process with the numeric backend port followed by
`--direct-read-only-test`. This mode is separate from the two Wisp test modes;
it uses the proxy's canonical offline UUID for the same fixed synthetic
profile and remains in Adventure. World and inventory mutation listeners
reject changes. The normal fixture and its identity are unchanged.

In the private no-egress loopback namespace, configure the already-authorized
test proxy to forward only to this exact backend port. The browser connects
to the proxy's separate loopback listener, never to this Java port. The
[pinned test topology and operator command](../../docs/real-server-validation.md#independent-direct-eaglerx-first-column)
are separate from the application runtime and distribution.

## Direct EaglerX one-shot Creative

Launch a new disposable process with its numeric backend port followed by
`--direct-one-shot-creative-test`. This is mutually exclusive with the
read-only, Wisp Creative, and dimension modes. It accepts the same isolated
proxy's fixed synthetic profile, reserves exactly one IPv4 loopback
connection for this run, and does not rearm after disconnect.

Only the lower stone at `[8,1,8]` approached from the South at the prepared
grounded pose can change, once. Inventory edits and placement remain denied.
After the operator exits, verify exactly one
`MIN_INTEROP_ONE_SHOT_BLOCK_AIR_OK` marker and no failure marker in the
server log before treating the trial as accepted. This is independent of
the browser's protocol, terrain and movement proof. If a write was tried,
do not blindly restart a witness on that world. See the
[Direct operator and test scope](../../docs/real-server-validation.md#direct-eaglerx-one-shot-creative-passage).
