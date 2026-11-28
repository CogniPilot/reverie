/**
 * @fileoverview `reverie check-data`: read the office's data the way this build starts on it, and change nothing.
 *
 * A deployment runs this from the new image in a throwaway container, with the running office's data mounted
 * read-only, before it stops the old office (`crates/reverie-deployment/src/service/apply/data_check.rs`). A file the
 * new build cannot start on then refuses the update while the old office keeps running, instead of a new office that
 * exits at every start. It reads with the same parsers the office starts with: company.json through the company
 * store's reader, and the image's own runtime configuration.
 */
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { readCompanyState } from './company-store.js';
import { BOXED_RUNTIME_CONFIGURATION, parseRuntimeConfiguration } from './docker-employee-runtime.js';
import { plainReason } from './runtime-parts.js';
import { describeUnknownKey } from './unknown-keys.js';

export interface DataCheckReport {
  ok: boolean;
  /** Files that were read. */
  checked: string[];
  /** Files this build could not start on, and why. */
  problems: { file: string; reason: string }[];
  /** Keys a newer version wrote that this build keeps without knowing them. */
  kept: string[];
}

function reason(error: unknown): string {
  return plainReason(error instanceof Error ? error.message : String(error));
}

/** Reads each file that exists; a missing file is one the office creates when it first needs it. */
export function checkOfficeData(dataDir: string, runtimeConfiguration = BOXED_RUNTIME_CONFIGURATION): DataCheckReport {
  const report: DataCheckReport = { ok: true, checked: [], problems: [], kept: [] };
  const company = join(dataDir, 'company.json');
  const checks: [string, () => void][] = [
    [
      company,
      () => {
        const { unknown } = readCompanyState(readFileSync(company, 'utf8'));
        report.kept.push(...unknown.map((entry) => `company.json ${describeUnknownKey(entry)}`));
      },
    ],
    [runtimeConfiguration, () => void parseRuntimeConfiguration(readFileSync(runtimeConfiguration, 'utf8'))],
  ];
  for (const [file, check] of checks) {
    if (!existsSync(file)) continue;
    report.checked.push(file);
    try {
      check();
    } catch (error) {
      report.problems.push({ file, reason: reason(error) });
    }
  }
  report.ok = report.problems.length === 0;
  return report;
}
