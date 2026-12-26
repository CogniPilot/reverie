import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';

export function installFixtureClaude(): () => void {
  const originalPath = process.env.PATH;
  const bin = mkdtempSync(join(tmpdir(), 'reverie-test-claude-'));
  writeFileSync(join(bin, 'claude'),
    '#!' + process.execPath + '\nprocess.stdout.write("❯ "); process.stdin.resume();\n', { mode: 0o700 });
  process.env.PATH = originalPath ? bin + delimiter + originalPath : bin;
  return () => {
    if (originalPath === undefined) delete process.env.PATH;
    else process.env.PATH = originalPath;
    rmSync(bin, { recursive: true, force: true });
  };
}
