# Java 26.2 dimension transitions and load readiness

Radio targets Minecraft Java Edition 26.2, protocol 776. This note separates the supported same-socket preview path from Mojang's client-load behavior. Neither the preview nor its loopback fixtures establishes stock-server or EaglerX parity.

## Supported preview path

- Configuration Registry Data (`0x07` clientbound) establishes the ordered dimension-type registry. Radio selects no known packs and requires the relevant dimension layout in network NBT rather than inventing missing data.
- Play Login (`0x31` clientbound) and Respawn (`0x52` clientbound) select a dimension type by its registry index and name the destination dimension separately. Respawn also carries a trailing keep byte: `0x01` keeps attribute modifiers, `0x02` keeps entity data, and `0x03` combines them. Parsing that byte does not imply retention parity. It does not authorize reuse of the old dimension's terrain or lighting.
- Respawn clears the old position and resets terrain, lighting, and the motion anchor. The first new Player Position (`0x48` clientbound) must carry absolute XYZ. If keep-entity-data (`0x02`) preserved a prior tracked pose, Radio can resolve relative yaw, pitch, and velocity, including rotated velocity. It acknowledges the teleport and echoes the resolved position and rotation. Relative XYZ, unknown flags, or a missing retained baseline fail closed.
- The checksum-matched 26.2 client copies yaw, pitch, and delta movement, but not XYZ, into the new player only when the keep-entity-data bit is set. The stock Nether portal server path sends keep byte `0x03` and relative mask `0x1f8`; the synthetic Wisp regression sends that mask with absolute coordinates. Preview velocity comes from the last tracked protocol state, not full vanilla physics. This does not prove a real portal transfer.
- After Play Login or Respawn, the preview can validate terrain before the absolute position using the newly selected layout. It sends Chunk Batch Received (`0x0b` serverbound) for a valid finished batch, but does not expose the queued scene or allow live motion without an absolute anchor. The queue caps at 32 scene events and four columns; invalid or relative-first pose, world reset, and disconnect do not release the previous queue. The independent Java 26.2 Minestom [initial-join run](real-server-validation.md#independent-java-262-evidence) exercised terrain before the first position. This does not by itself prove a real cross-dimension transfer.

The stock Overworld layout is `min_y=-64`, `height=384`, with skylight: 24 terrain sections. The stock Nether layout is `min_y=0`, `height=256`, without skylight: 16 terrain sections (`logical_height=128` is not the chunk height). Light masks include one pad section at each end. Reuse chunk coordinates in a reset test to expose any old blocks, lighting, or movement state retained across the change.

## `player_loaded` is a separate signal

Mojang's Java 26.2 client artifact (SHA-1 `2dc72797acbc1b63fc16a11c4ac393605f453754`) gives the following bytecode evidence:

- `ClientPacketListener.handleLogin` and `.handleRespawn` each clear the locally loaded flag. `.handleGameEvent` handles `LEVEL_CHUNKS_LOAD_START` (reason `13`) by calling `LevelLoadTracker.loadingPacketsReceived()`. This advances the tracker from waiting for the server to waiting for the player chunk.
- `LevelLoadTracker$WaitingForPlayerChunk.isReady` normally waits for the player-section compilation callback to set the readiness flag; `LevelExtractor.extract` obtains that callback. Other readiness branches cover an out-of-build-height player or camera, a spectator or dead player, or expiry of the 30-second client deadline. The deadline is initialized when client loading starts; this readiness check runs in the waiting-for-player-chunk state.
- `ClientPacketListener.tick` checks tracker readiness. `notifyPlayerLoaded()` sends the empty serverbound `player_loaded` (`0x2c`) only if the local flag is still false, and sets it true. The tracker also honors its configured close delay after readiness. This is not a reply to Chunk Batch Finished and does not require a presented frame.
- The 26.2 server handler marks the client loaded on receipt. Its 60-tick fallback is separate from the 30-second client-side deadline.

Radio supports the normal compiled-terrain path. The live preview requests an acknowledgement after reason `13` for the current load generation and accepted server position. It signals only after the renderer has successfully assembled and accepted the terrain mesh for the exact feet section, including known empty sections. A teleport ACK, chunk receipt, or batch ACK is not sufficient. State from an earlier load or a neighboring section cannot trigger a send. The same-socket Direct loopback sees one empty `0x2c` for each tested dimension. The Wisp loopback independently decodes the exact Java frame after the matching stock-height column.

If Wisp has no send credit, a readiness or a local tick movement can be
queued. A world reset drops only complete, wholly unsent old readiness and
local movement records. Mandatory traffic stays in FIFO order; this includes
teleport confirmation and its position echo, even though the echo uses the
same packet ID as ordinary movement. A partially sent ordinary TCP stream
retains its remaining bytes. The reset cannot take back anything already
sent and does not modify available credit.

The zero-credit Chromium case drives real trusted W in the first world,
sees it move the camera without a Wisp DATA grant, then sends Respawn. In the
previous build the first new credit flushed old motion before the new
teleport reply. Now it sends the exact new teleport confirmation and pose
first, then one readiness signal for freshly compiled terrain. Trusted
keyboard repeat is still retired; releasing and pressing W again restores
fresh wire movement.

The preview does not implement the 30-second deadline, spectator/death/out-of-height shortcuts, or stock close-delay presentation. Neither loopback proves that a real server recognizes the signal or accepts player actions.

## References

- [26.2 packet IDs](https://github.com/mj41/mc26-data/blob/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/packets.json), [packet schema](https://github.com/mj41/mc26-data/blob/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/packet_schema.json), and [stock dimension types](https://github.com/mj41/mc26-data/tree/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/data/minecraft/dimension_type), extracted from Mojang 26.2.
- [26.2 Respawn keep constants](https://aldak.netlify.app/javadoc/26.2.x/constant-values#net.minecraft.network.protocol.game.ClientboundRespawnPacket.KEEP_ALL_DATA).
- [Paper 26.2 server listener patch](https://github.com/PaperMC/Paper/blob/e4d6dfd1597968e78a3d405dce73d1d1f14a4b81/paper-server/patches/sources/net/minecraft/server/network/ServerGamePacketListenerImpl.java.patch#L376-L379), with retained vanilla load-handler behavior.
