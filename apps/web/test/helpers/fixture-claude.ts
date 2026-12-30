import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';

export function installFixtureClaude(): () => void {
  return installFixtureClis('claude').restore;
}

export function installFixtureClis(...binaries: ('claude' | 'codex' | 'opencode')[]) {
  const originalPath = process.env.PATH;
  const bin = mkdtempSync(join(tmpdir(), 'reverie-test-cli-'));
  for (const binary of binaries) {
    writeFileSync(join(bin, binary),
      '#!' + process.execPath + '\nprocess.stdout.write("❯ "); process.stdin.resume();\n', { mode: 0o700 });
  }
  process.env.PATH = originalPath ? bin + delimiter + originalPath : bin;
  const restore = () => {
    if (originalPath === undefined) delete process.env.PATH;
    else process.env.PATH = originalPath;
    rmSync(bin, { recursive: true, force: true });
  };
  return { bin, restore };
}
