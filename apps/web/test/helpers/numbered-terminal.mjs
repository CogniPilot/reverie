// A foreground process on a real PTY. Keep the unfinished line in the
// terminal's own input queue. The test advances output with no client open.
import { appendFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';

const directory = process.argv[2];
const stop = setTimeout(() => process.exit(2), 45_000);
try {
  if (!process.stdin.isTTY || !process.stdout.isTTY) throw new Error('Expected a terminal');
  const edits = createInterface({ input: process.stdin, terminal: false });
  const rows = (from, end) => {
    for (let row = from; row <= end; row++) console.log('JOB_ROW_' + row);
  };
  rows(1, 16);
  console.log('JOB_START_' + process.pid);
  while (!existsSync(join(directory, 'continue'))) await delay(20);
  console.log();
  rows(17, 48);
  for await (const line of edits) {
    if (line === 'finish') break;
    await appendFile(join(directory, 'effects'), line + '\n');
    console.log('JOB_EDIT_' + line);
  }
  rows(49, 64);
  console.log('JOB_END_' + process.pid);
} finally {
  clearTimeout(stop);
}
