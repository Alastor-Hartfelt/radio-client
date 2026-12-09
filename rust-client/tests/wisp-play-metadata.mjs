// Exact 26.2 Play vectors, synthetic only. These must remain receipt-only.
import { expectedMetadata, playMetadataPath, malformedMetadataPath } from './play-metadata-peer.mjs';

export function wispMetadataBodies(malformed = false) {
  if (malformed) return expectedMetadata(malformedMetadataPath);
  return [
    ...expectedMetadata(playMetadataPath),
    // Vanilla initializes unlocked recipes on join: this scoped Wisp vector
    // includes one unlocked oak-log-to-four-planks shapeless display.
    Buffer.from('4a0107000104a101053f04000004e8020000010102a1010201', 'hex'),
    // Initial leash relation (source 300, holder 23), then explicit detach.
    Buffer.from('640000012c00000017', 'hex'),
    Buffer.from('640000012c00000000', 'hex'),
    // Standalone anonymous compound: validate, discard text and location.
    Buffer.from('06ffffffffffffefc0070a080001780002486900', 'hex'),
    // One 26.2 advancement display, group/criterion and timestamp, inert on receipt.
    Buffer.from('8201010101610001080001410800014201010000000000000102626700000000000000000101016b0001017201016101016b01000001941f297c0001', 'hex'),
    // Start waiting for level chunks (game event 13), then respawn marker.
    Buffer.from('260d00000000', 'hex'),
    // Local entity status code 24 (permission zero) and eight recipe book flags.
    Buffer.from('220000001718', 'hex'),
    Buffer.from('4c0100000100000000', 'hex'),
    Buffer.from('61136d696e6563726166743a6f766572776f726c6400000000000000400000000000000000', 'hex'),
    // Anonymous NBT plain-text System Chat (no overlay), discarded on receipt.
    Buffer.from('7908000757656c636f6d6500', 'hex'),
    // Entity 23; max-health and movement-speed attributes with an inert fixture modifier.
    Buffer.from('83011702173ff0000000000000010d726164696f3a666978747572653fc0000000000000011a3fb999999999999a00', 'hex'),
  ];
}
