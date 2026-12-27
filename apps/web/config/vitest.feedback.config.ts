import { resolve } from 'node:path';
import { configDefaults, defineConfig } from 'vitest/config';
import { assertExplicitTestSelection, assertTestTempDirectory } from './test-selection';
import { tmpdir } from 'node:os';

// Only static UI fixtures. Use the same live-instance refusal and disposable
// home as every other test. No Office or terminal manager runs in this job.
const root = resolve(import.meta.dirname, '..');
const selection = {
  root,
  suite: 'browser feedback',
  include: ['test/debug-terminal-view.browser.test.ts', 'test/action-timing.test.ts'],
  exclude: configDefaults.exclude,
};
assertExplicitTestSelection(selection);
assertTestTempDirectory(tmpdir());

export default defineConfig({
  test: {
    root,
    include: selection.include,
    exclude: selection.exclude,
    setupFiles: ['./test/setup.ts'],
    fileParallelism: false,
    hookTimeout: 30_000,
    testTimeout: 60_000,
    teardownTimeout: 60_000,
  },
});
