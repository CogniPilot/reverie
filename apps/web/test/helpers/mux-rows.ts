/**
 * The rows of the saved `mux-sessions.json` fixtures (`crates/reverie-application/tests/fixtures/mux-sessions`),
 * built and changed the way the manager builds and changes them: created rows are object literals whose absent
 * values are `undefined` properties, loaded rows come from `JSON.parse`, and later changes are assignments and
 * deletions.
 */
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import type { MuxSession } from '../../src/mux-interface.js';

// The fixtures live with the Rust writer. The packaged check copies them beside the tests (nix/package.nix).
const REPOSITORY = fileURLToPath(
  new URL('../../../../crates/reverie-application/tests/fixtures/mux-sessions/', import.meta.url)
);
export const FIXTURES = existsSync(REPOSITORY)
  ? REPOSITORY
  : fileURLToPath(new URL('../fixtures/mux-sessions/', import.meta.url));

const row = (properties: Record<string, unknown>) => properties as unknown as MuxSession;

export function created(): MuxSession[] {
  const local = row({
    sessionId: '0b9d6c1e-6c0f-4f38-9d2e-1f0a1b2c3d4e',
    muxName: 'reverie-0b9d6c1e',
    pid: 4242,
    createdAt: 1797552000123,
    workingDir: '/home/user/project',
    remote: undefined,
    docker: undefined,
    owner: undefined,
    mode: 'claude',
    attached: false,
    name: undefined,
    statusLine: undefined,
  });
  const boxed = row({
    sessionId: '7f3e2d1c-0b9a-4c8d-8e7f-6a5b4c3d2e1f',
    muxName: 'reverie-7f3e2d1c',
    pid: 99999,
    createdAt: 1797552001000,
    workingDir: '/work/space dir',
    remote: undefined,
    docker: {
      containerName: 'reverie-box-1',
      image: 'example.org/reverie/base:1',
      containerWorkdir: '/work',
      owned: true,
      commands: { claude: 'claude --flag "quoted"' },
      memoryLimitGb: 4.5,
      extraExecArgs: [],
      labels: {},
    },
    owner: 'owner-a',
    mode: 'codex',
    attached: false,
    name: 'Größe "x" \\ naïve   😀 \u0007',
    statusLine: "npx 'status line'",
  });
  const discovered = row({
    sessionId: 'restored-reverie-ab12cd34',
    muxName: 'reverie-ab12cd34',
    pid: 77,
    createdAt: 1797552000999,
    workingDir: '/',
    mode: 'claude',
    attached: false,
    name: 'Restored: reverie-ab12cd34',
    discovered: true,
  });
  // A row as an earlier version saved it: retired fields, a field this version does not know, and keys that
  // JavaScript lists before the others.
  const loaded = JSON.parse(
    '{"sessionId":"11111111-2222-4333-8444-555555555555","muxName":"reverie-11111111","pid":1,"createdAt":1,' +
      '"workingDir":"/w","mode":"shell","attached":true,"respawnConfig":{"enabled":true,"idleTimeoutMs":5000,' +
      '"updatePrompt":"go on"},"ralphEnabled":true,"futureField":[1,2.5,{"a":null},-0,1e21],"10":"ten","2":"two"}'
  ) as MuxSession;
  return [local, boxed, discovered, loaded];
}

export function changed(rows: MuxSession[]): MuxSession[] {
  const [local, boxed, discovered, loaded] = rows as unknown as Array<Record<string, unknown>>;
  // A name given later takes the place the row kept for it. A respawn changes the pid.
  local.name = 'named later';
  local.attached = true;
  local.pid = 5001;
  local.respawnConfig = { enabled: false };
  local.ralphEnabled = false;
  // A respawn in another mode assigns the placement again, here to nothing.
  boxed.mode = 'shell';
  boxed.remote = undefined;
  boxed.docker = undefined;
  // A property deleted and assigned again is listed last, and so is one the row never had.
  delete loaded.respawnConfig;
  loaded.respawnConfig = { enabled: true };
  loaded.statusLine = 'late';
  // The discovered session dies and is discovered again: it is registered last. A session registered again under
  // its id keeps its place.
  const again = row({ ...discovered, pid: 78 });
  const replaced = row({
    sessionId: boxed.sessionId,
    muxName: boxed.muxName,
    pid: 100000,
    createdAt: 1797552009000,
    workingDir: '/work/space dir',
    remote: undefined,
    docker: undefined,
    owner: 'owner-a',
    mode: 'shell',
    attached: false,
    name: boxed.name,
    statusLine: undefined,
  });
  return [local as unknown as MuxSession, replaced, loaded as unknown as MuxSession, again];
}

