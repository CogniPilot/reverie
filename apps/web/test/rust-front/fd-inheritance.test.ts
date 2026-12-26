/**
 * The front hands the HTTP, account-mutation and terminal channels to the website on fds 3, 5 and 6.
 * Their authority must stay with that process when it launches a child.
 */
import { describe, expect, it } from 'vitest';
import { spawn } from 'node:child_process';

// Open the inherited channel the same way the website does, then inspect each grandchild.
const child = String.raw`
const { spawn } = require('node:child_process');
const { readlinkSync } = require('node:fs');
const net = require('node:net');
const fd = Number(process.argv[1]);
const channel = readlinkSync('/proc/self/fd/' + fd);
new net.Socket({ fd, readable: true, writable: true }).pause();
const report = 'const fs = require("node:fs"); process.stdout.write(JSON.stringify(fs.readdirSync("/proc/self/fd").map((fd) => { try { return fs.readlinkSync("/proc/self/fd/" + fd); } catch { return null; } })))';
const modes = {
  pipe: { stdio: 'pipe' },
  inherit: { stdio: ['ignore', 'pipe', 'inherit'] },
  detached: { stdio: ['ignore', 'pipe', 'ignore'], detached: true },
  shell: { stdio: ['ignore', 'pipe', 'inherit'], shell: true },
  explicit: { stdio: ['ignore', 'pipe', 'inherit', fd] },
};
const held = {};
let pending = Object.keys(modes).length;
for (const [mode, options] of Object.entries(modes)) {
  const args = options.shell ? ['-e', JSON.stringify(report)] : ['-e', report];
  const grandchild = spawn(options.shell ? JSON.stringify(process.execPath) : process.execPath, args, options);
  let out = '';
  grandchild.stdout.on('data', (chunk) => (out += chunk));
  grandchild.on('close', () => {
    held[mode] = JSON.parse(out);
    if (--pending === 0) {
      process.stdout.write(JSON.stringify({ channel, held }));
      process.exit(0);
    }
  });
}
`;

describe.runIf(process.platform === 'linux')('the inherited front channels', () => {
  it.each([3, 5, 6])('keeps fd %i away from grandchildren by default', async (fd) => {
    const result = await new Promise<{ channel: string; held: Record<string, string[]> }>((resolve, reject) => {
      const filler = Array<'ignore'>(fd - 3).fill('ignore');
      const proc = spawn(process.execPath, ['-e', child, String(fd)], { stdio: ['ignore', 'pipe', 'inherit', ...filler, 'pipe'] });
      let out = '';
      proc.stdout?.on('data', (chunk: Buffer) => (out += chunk));
      proc.on('error', reject);
      proc.on('close', (code) => (code === 0 ? resolve(JSON.parse(out)) : reject(new Error(`child exited ${code}`))));
    });
    expect(result.channel).toMatch(/^socket:\[\d+\]$/);
    expect(result.held.explicit).toContain(result.channel);
    for (const mode of ['pipe', 'inherit', 'detached', 'shell'])
      expect(result.held[mode], mode).not.toContain(result.channel);
  }, 20_000);
});
