/** One-second feedback budget from SPEC_0013. Keep raw durations, never event data. */
import { appendFile, mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import type { Page } from 'playwright';

const budgetMs = 1000;

// Keep the minimum workload independent of the observed samples. Losing a
// slow event or removing a step from a browser test must not improve the score.
const chat = {
  keyToFrame: 12, editToFrame: 12, clickToFrame: 3, send: 1, sendThroughDisplay: 1,
  terminalView: 1, returnToChat: 1, switchConversation: 4, switchThroughPaint: 4,
};
const terminal = {
  // Six isolated keys, ten rapid keys in one or more writes, and a paste.
  keyToFrame: 16, storageAcceptance: 8, dispatchWait: 8, settlement: 8, controlKeyThroughSettlement: 2,
};
const minimums = {
  'terminal-split': { connectToSize: 1, commandToEcho: 1 },
  'terminal-optional-services': {
    keyToEcho: 4, pasteToEcho: 1, commandToOutput: 1, interruptToPrompt: 1, resizeThroughShell: 1,
  },
  'chat-desktop': chat,
  'chat-phone': chat,
  'terminal-ws': {
    ...terminal, connect: 1, keyThroughEchoAndSettlement: 4, reconnectThroughEchoAndSettlement: 1,
    burstThroughEchoAndSettlement: 1, pasteThroughEchoAndSettlement: 1,
  },
  'terminal-http': { ...terminal, keyThroughSettlement: 4, burstThroughSettlement: 1, pasteThroughSettlement: 1 },
  'terminal-output': {
    keyToFrame: 4, storageAcceptance: 4, dispatchWait: 4, settlement: 4, keyThroughEchoAndSettlement: 4,
  },
  'terminal-startup': { navigationToEcho: 1, typingDuringStall: 1, pasteDuringStall: 1, typingAfterLoad: 1 },
};
export type TimingCase = keyof typeof minimums;

// Go through xterm's paste event without reading or replacing the host clipboard.
export async function pasteFixture(p: Page, text: string) {
  await p.locator('.xterm-helper-textarea').evaluate((target, text) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData('text/plain', text);
    target.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
  }, text);
}

declare global {
  interface Window {
    ReverieTimings: {
      reset(): void;
      samples(name: string): number[];
      snapshot(): Array<{ name: string }>;
    };
  }
}

export async function samples(page: Page, name: string, minimum: number): Promise<number[]> {
  await page.waitForFunction(
    ({ name, minimum }) => window.ReverieTimings.samples(name).length >= minimum,
    { name, minimum }, { timeout: 5000 }
  );
  return page.evaluate(name => window.ReverieTimings.samples(name), name);
}

export function summarize(values: number[]) {
  // Array.some skips holes. Materialize every recorded slot before validation.
  const sorted = [...values];
  if (!sorted.length || sorted.some(value => !Number.isFinite(value) || value < 0))
    throw new Error('Missing or invalid action duration');
  sorted.sort((a, b) => a - b);
  return {
    count: sorted.length,
    median: sorted[Math.ceil(sorted.length / 2) - 1],
    p95: sorted[Math.ceil(sorted.length * 0.95) - 1],
    max: sorted[sorted.length - 1],
    misses: sorted.filter(value => value > budgetMs).length,
  };
}

export async function checkTimings(scenario: TimingCase, measurements: Record<string, number[]>) {
  const entries = new Map(Object.entries(measurements));
  if (!entries.size) throw new Error('Empty timing report');
  const required = minimums[scenario];
  for (const name of entries.keys())
    if (!Object.hasOwn(required, name)) throw new Error('Unexpected action in timing report');
  for (const [action, minimum] of Object.entries(required)) {
    const values = entries.get(action);
    if (!Array.isArray(values) || values.length < minimum)
      throw new Error(`${scenario} needs at least ${minimum} measurements of ${action}`);
  }
  const summary = Object.fromEntries(Array.from(entries, ([action, values]) => [action, summarize(values)]));
  const report = { scenario, budgetMs, summary, measurements: Object.fromEntries(entries) };
  const directory = process.env.TEST_ACTION_TIMING_DIR;
  if (directory) {
    await mkdir(directory, { recursive: true });
    await writeFile(join(directory, scenario + '.json'), JSON.stringify(report, null, 2) + '\n');
    const jobSummary = process.env.GITHUB_STEP_SUMMARY;
    if (jobSummary) {
      const lines = [
        `### Core actions in ${scenario} (ms)`,
        '',
        '| Action | Count | Median | P95 | Max | Over 1 s |',
        '| --- | ---: | ---: | ---: | ---: | ---: |',
        ...Object.entries(summary).map(([name, row]) =>
          `| ${name} | ${row.count} | ${row.median.toFixed(1)} | ${row.p95.toFixed(1)} | ${row.max.toFixed(1)} | ${row.misses} |`
        ),
      ];
      await appendFile(jobSummary, lines.join('\n') + '\n\n');
    }
  }
  console.log('Action timings (ms)', scenario, JSON.stringify(summary));
  const misses = Object.entries(summary).filter(([, result]) => result.misses);
  if (misses.length) {
    throw new Error(`${scenario} exceeded ${budgetMs} ms for ${misses.map(([action, result]) => `${action} (${result.max} ms)`).join(', ')}`);
  }
}
