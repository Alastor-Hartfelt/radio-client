// Exact 26.2 Play vectors, synthetic only. These must remain receipt-only.
import { expectedMetadata, playMetadataPath, malformedMetadataPath } from './play-metadata-peer.mjs';

export function wispMetadataBodies(malformed = false) {
  if (malformed) return expectedMetadata(malformedMetadataPath);
  return [
    ...expectedMetadata(playMetadataPath),
    // Vanilla initializes unlocked recipes on join: this scoped Wisp vector
    // includes one unlocked oak-log-to-four-planks shapeless display.
    Buffer.from('4a0107000104a101053f04000004e8020000010102a1010201', 'hex'),
    // A valid ordinary block-break effect event, with no particle/sound handling.
    Buffer.from('2e000007d1ffffffffffffefc00000000100', 'hex'),
    // Stock-shaped chest viewer count update, inert in the preview.
    Buffer.from('07ffffffffffffefc00102c901', 'hex'),
    // Start and clear a stock item cooldown; parsing does not run a timer.
    Buffer.from('16156d696e6563726166743a656e6465725f706561726cac02', 'hex'),
    Buffer.from('16156d696e6563726166743a656e6465725f706561726c00', 'hex'),
    // Synthetic map marker and patch. No pixels, labels, or actions are published.
    Buffer.from('33ac020401010100ff020f010800015802027e7e040001feff', 'hex'),
    // Remote break progress and projectile power; validated but not simulated.
    Buffer.from('05ac02ffffffffffffefc007', 'hex'),
    Buffer.from('8701ac023fc0000000000000', 'hex'),
    // Initial leash relation (source 300, holder 23), then explicit detach.
    Buffer.from('640000012c00000017', 'hex'),
    Buffer.from('640000012c00000000', 'hex'),
    // Standalone anonymous compound: validate, discard text and location.
    Buffer.from('06ffffffffffffefc0070a080001780002486900', 'hex'),
    // Actual Allium stew display fields in a synthetic unlock envelope. Its timed effect remains inert.
    Buffer.from('4a010e00040a010498070a010493020a010494020a0104860205db0a01010035010b3c04e8020003000001', 'hex'),
    // Synthetic unlock envelope with three independently pinned stock displays:
    // shaped iron pickaxe, clay-to-brick furnace and Coast trim.
    Buffer.from(
      '4a030701030309061d6d696e6563726166743a69726f6e5f746f6f6c5f6d6174657269616c73061d6d696e65637261' +
      '66743a69726f6e5f746f6f6c5f6d6174657269616c73061d6d696e6563726166743a69726f6e5f746f6f6c5f6d6174' +
      '657269616c73000a0104ce0700000a0104ce070005c10701000004e8020002000008020a01049f0801059e08010000' +
      '04ea02c8013e99999a0006000009040a0104b50b06196d696e6563726166743a7472696d6d61626c655f61726d6f72' +
      '06186d696e6563726166743a7472696d5f6d6174657269616c730806196d696e6563726166743a7472696d6d61626c' +
      '655f61726d6f7206186d696e6563726166743a7472696d5f6d6174657269616c73000f6d696e6563726166743a636f' +
      '6173740a0800097472616e736c617465001c7472696d5f7061747465726e2e6d696e6563726166742e636f61737400' +
      '0004ef0a000b000001', 'hex',
    ),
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
