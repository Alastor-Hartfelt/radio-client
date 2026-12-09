// Synthetic 26.2 presentation metadata. Fields verified against protocol 776
// packet_schema.json and official Java decoders; no arbitrary user content.
import { createHeldTerrainPeer } from './play-metadata-peer.mjs';

export const presentationPath = '/play-presentation';
export const invalidScoreboardPath = '/play-presentation-invalid-scoreboard';
export const invalidBossBarPath = '/play-presentation-invalid-boss-bar';
export const invalidTeamsPath = '/play-presentation-invalid-teams';
export const presentationRoutes = [
  presentationPath,
  invalidScoreboardPath,
  invalidTeamsPath,
  invalidBossBarPath,
];

const objectiveTitle = 'FixtureObjective';
const teamTitle = 'FixtureTeam';
const bossTitle = 'FixtureBossBar';
export const presentationText = [objectiveTitle, teamTitle, bossTitle];
function text(value) {
  const data = Buffer.from(value, 'ascii');
  return Buffer.concat([Buffer.from([8, 0, data.length]), data]); // Anonymous NBT String.
}
const hex = encoded => Buffer.from(encoded.replaceAll(' ', ''), 'hex');

function bossBar(flags) {
  return Buffer.concat([
    hex('09'), Buffer.alloc(16, 0x6b), hex('00'), text(bossTitle),
    Buffer.from([0x3f, 0, 0, 0, 2, 0, flags]), // Add, 0.5 progress, red, progress overlay.
  ]);
}

export function presentationFrames(path) {
  if (path === invalidScoreboardPath) return [hex('6a 03 6f 62 6a 00 08 00 01 58 00 01 07')];
  if (path === invalidTeamsPath) return [hex('6d 01 74 05')];
  if (path === invalidBossBarPath) return [bossBar(8)]; // Reserved effect bit.
  if (path !== presentationPath) throw new Error('unknown presentation fixture');
  return [
    // Add a dummy objective with Styled number-format, display in the sidebar,
    // set a score with a text name and fixed format; leave objective/team live.
    Buffer.concat([hex('6a 03 6f 62 6a 00'), text(objectiveTitle), hex('00 01 01 0a 00')]),
    hex('62 01 03 6f 62 6a'),
    Buffer.concat([hex('6e 01 41 03 6f 62 6a 07 01'), text(objectiveTitle), hex('01 02 08 00 01 37')]),
    bossBar(7), // Valid effect bits (no browser fog/audio/lighting behavior).
    Buffer.concat([hex('6d 01 74 00'), text(teamTitle), hex('08 00 00 08 00 00 00 00 01 0c 03 01 05 52 61 64 69 6f')]),
  ];
}

export function createPresentationPeer({ path, send }) {
  return createHeldTerrainPeer({ send, frames: presentationFrames(path), allowTerrain: path === presentationPath });
}
