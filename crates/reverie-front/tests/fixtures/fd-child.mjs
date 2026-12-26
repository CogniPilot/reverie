import { spawnSync } from 'node:child_process';
import { fstatSync, writeSync } from 'node:fs';
import { Socket } from 'node:net';
import { fileURLToPath } from 'node:url';

const identity = (fd) => {
  const { dev, ino } = fstatSync(fd, { bigint: true });
  return `${dev}:${ino}`;
};
// A lane is a socket and the published terminal state is a file. Another kind of descriptor at the same number is
// the launcher's, not the front's.
const STATE = 8;
const open = (fd) => {
  try {
    const found = fstatSync(fd);
    return (fd === STATE ? found.isFile() : found.isSocket()) ? identity(fd) : undefined;
  } catch {
    return undefined;
  }
};
const channelIdentity = identity(3);
// The session lane is always given. The account lane, both terminal lanes and the terminal state come with a data
// directory, each announced by its flag, and without one their descriptors must not be open at all.
const granted = {
  4: true,
  5: process.env.REVERIE_FRONT_OWNER_MUTATIONS === '1',
  6: process.env.REVERIE_FRONT_TERMINALS === '1',
  7: process.env.REVERIE_FRONT_TERMINAL_READS === '1',
  [STATE]: process.env.REVERIE_FRONT_TERMINAL_STATE === '1',
};
const lanes = [];
for (const [fd, given] of Object.entries(granted)) {
  const lane = open(Number(fd));
  if (!given && lane !== undefined) throw Error(`Lane ${fd} was given without its flag`);
  if (given && lane === undefined) throw Error(`Lane ${fd} is missing`);
  if (given) lanes.push([fd, lane]);
}
if (granted[STATE]) {
  // The owner writes the state. The console may only read it.
  let wrote = true;
  try {
    writeSync(STATE, Buffer.from([0]), 0, 1, 0);
  } catch {
    wrote = false;
  }
  if (wrote) throw Error('The published terminal state is writable');
}
const identities = [identity(0), channelIdentity, ...lanes.map(([, lane]) => lane)];
if (new Set(identities).size !== identities.length) throw Error('A private channel is not separate');
const entrypoint = fileURLToPath(new URL('./fd-grandchild.mjs', import.meta.url));
const modes = [
  { stdio: ['pipe', 'pipe', 'pipe'] },
  { stdio: ['inherit', 'pipe', 'inherit'] },
  { stdio: ['ignore', 'pipe', 'ignore'], detached: true },
  { stdio: ['ignore', 'pipe', 'ignore', 3] },
];
for (const [index, options] of modes.entries()) {
  const result = spawnSync(process.execPath, [entrypoint, channelIdentity], {
    ...options,
    timeout: 3000,
    encoding: 'utf8',
  });
  if (result.error || result.status !== 0) throw Error(`grandchild failed: ${result.stderr}`);
  if (result.stdout.trim() !== String(index === 3)) throw Error(`channel inheritance: ${index}`);
  for (const [fd, lane] of lanes) {
    const held = spawnSync(process.execPath, [entrypoint, lane], {
      ...options,
      timeout: 3000,
      encoding: 'utf8',
    });
    if (held.error || held.status !== 0 || held.stdout.trim() !== 'false')
      throw Error(`lane ${fd} inheritance: ${index}`);
  }
}
const channel = new Socket({ fd: 3, readable: true, writable: true });
channel.once('data', (challenge) => channel.end(Buffer.concat([Buffer.from('qualified:'), challenge])));
