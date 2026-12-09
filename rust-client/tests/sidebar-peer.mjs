// Fixed synthetic data for the optional plain-text 26.2 sidebar. No real
// server names, player accounts, formatting rules, or external resources.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';

export const sidebarTitle = 'Radio test';
export const markupTitle = '<img src="/forbidden-sidebar-asset">';
export const sidebarObjective = 'obj';
export const initialRows = [
  ['Ada_1', '14'], ['Cedar', '14'], ['Birch', '7'], ['Elm', '-5'],
];
const inserted = [['Birch', 7], ['Cedar', 14], ['Ada_1', 14], ['Elm', -5]];

function varInt(value) {
  const output = [];
  do {
    const low = value & 0x7f;
    value >>>= 7;
    output.push(low | (value ? 0x80 : 0));
  } while (value);
  return Buffer.from(output);
}

function string(value) {
  const body = Buffer.from(value, 'utf8');
  return Buffer.concat([varInt(body.length), body]);
}

function text(value) {
  const body = Buffer.from(value, 'utf8');
  const prefix = Buffer.alloc(3);
  prefix[0] = 8; // Anonymous NBT string, no HTML or component formatter.
  prefix.writeUInt16BE(body.length, 1);
  return Buffer.concat([prefix, body]);
}

export function objective(mode, title = sidebarTitle) {
  return Buffer.concat([Buffer.from([0x6a]), string(sidebarObjective), Buffer.from([mode]),
    ...(mode === 1 ? [] : [text(title), Buffer.from([0, 0])])]);
}

export function select(show = true) {
  return Buffer.concat([Buffer.from([0x62, 1]), string(show ? sidebarObjective : '')]);
}

export function score(owner, value) {
  return Buffer.concat([Buffer.from([0x6e]), string(owner), string(sidebarObjective),
    varInt(value), Buffer.from([0, 0])]);
}

export function reset(owner) {
  return Buffer.concat([Buffer.from([0x4f]), string(owner), Buffer.from([1]), string(sidebarObjective)]);
}

export function populate(title = sidebarTitle) {
  return [objective(0, title), ...inserted.map(([owner, value]) => score(owner, value)), select()];
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const hex = value => Buffer.from(value.replaceAll(' ', ''), 'hex');
  test('canonical exact 26.2 metadata, including signed score, objective clear and reset', () => {
    assert.deepEqual(objective(0), hex('6a 03 6f 62 6a 00 08 00 0a 52 61 64 69 6f 20 74 65 73 74 00 00'));
    assert.deepEqual(objective(1), hex('6a 03 6f 62 6a 01'));
    assert.deepEqual(objective(2, markupTitle).subarray(5, 9), hex('02 08 00 24'));
    assert.deepEqual(select(), hex('62 01 03 6f 62 6a'));
    assert.deepEqual(select(false), hex('62 01 00'));
    assert.deepEqual(score('Elm', -5), hex('6e 03 45 6c 6d 03 6f 62 6a fb ff ff ff 0f 00 00'));
    assert.deepEqual(reset('Birch'), hex('4f 05 42 69 72 63 68 01 03 6f 62 6a'));
    assert.deepEqual(populate().map(body => body[0]), [0x6a, 0x6e, 0x6e, 0x6e, 0x6e, 0x62]);
  });
}
