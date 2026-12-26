/**
 * Pins the TypeScript pane detectors and the Rust port in `crates/reverie-pane-activity` to the same verdicts.
 *
 * The corpus is built here (synthetic frames for every shipped CLI, plus recorded Codex captures already in this
 * repository) and checked in as `crates/reverie-pane-activity/tests/fixtures/pane-frames.json`. This file computes
 * what the TypeScript detectors say about each frame (`pane-verdicts.json`) and exports the shipped registry's screen
 * patterns (`crates/reverie-pane-activity/registry/stock-patterns.json`), which the Rust crate loads. `tests/parity.rs`
 * runs the same frames through the Rust detectors and requires the same verdicts. All three files must match what
 * this file computes, so neither side can move alone; regenerate them with `WRITE_PANE_PARITY=1`.
 *
 * No instance data: every frame is synthetic or a recorded capture of a mock model, with neutral names and paths.
 */
import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { STOCK_CLIS } from '../src/config/cli-registry/stock.js';
import { compileVersionRegex } from '../src/config/cli-registry/patterns.js';
import { readSignedOutPane } from '../src/employee-supervisor-policy.js';
import { isAwaitingWorkers, watchingLabel } from './helpers/session-activity-reference.js';
import { readScreenModel } from './helpers/session-screen-model-reference.js';
import {
  nameProviderScreen,
  readProviderScreen,
  readStartupScreen,
  screenShape,
  showsComposer,
  showsComposerRow,
  type ProviderScreenReading,
  type ProviderScreenReadOptions,
} from './helpers/legacy-first-run-reference.js';
import { isTrustDialogScreen, trustDialogNextKey } from './helpers/legacy-trust-dialog-reference.js';
import { CLAUDE_WORKING_LINE_PATTERN } from '../src/utils/regex-patterns.js';

const CRATE = process.env.NIX_TEST_PANE_ACTIVITY_CRATE ?? resolve(import.meta.dirname, '../../../crates/reverie-pane-activity');
const FRAMES_FILE = resolve(CRATE, 'tests/fixtures/pane-frames.json');
const VERDICTS_FILE = resolve(CRATE, 'tests/fixtures/pane-verdicts.json');
const STOCK_FILE = resolve(CRATE, 'registry/stock-patterns.json');
const WRITE = process.env.WRITE_PANE_PARITY === '1';
/** The clock every frame is read at: 2027-01-01T00:00:00Z. */
const NOW = 1_798_761_600_000;

interface Frame {
  readonly id: string;
  readonly cli: string;
  readonly source: string;
  readonly screen: string;
  readonly cwd?: string;
}

const ESC = '\u001b';
const RULE = '─'.repeat(80);
const CLAUDE_FOOTER = '  ⏵⏵ bypass permissions on (shift+tab to cycle)';

function claudePane(above: string[], options: { composer?: string; footer?: string; below?: string[] } = {}): string {
  return [...above, RULE, `❯\u00a0${options.composer ?? ''}`, RULE, options.footer ?? CLAUDE_FOOTER, ...(options.below ?? []), '', ''].join('\n');
}

/** A Claude menu, the selection on row `selected`. */
function menu(title: string[], options: string[], selected: number, below: string[] = []): string {
  const rows = options.map((option, index) => `${index === selected ? ' ❯ ' : '   '}${index + 1}. ${option}`);
  return ['', ...title, '', ...rows, '', ...below, ''].join('\n');
}

const TRUST_TITLE = ['Accessing workspace:', '', ' /workspace/project', '', ' Quick safety check: Is this a project you created or one you trust?'];
const TRUST_HINT = [' Enter to confirm · Esc to cancel'];
const RESUME_TITLE = [' This session belongs to another account.', ' It was started as another account than the one signed in now.'];
const RESUME_OPTIONS = ['Exit Claude Code', 'Change login', 'Copy to new account and continue'];

function claudeFrames(): Frame[] {
  const synthetic = (id: string, screen: string): Frame => ({ id: `claude-${id}`, cli: 'claude', source: 'synthetic', screen });
  const tail = Array.from({ length: 9 }, (_, index) => `● Row ${index}.`);
  return [
    synthetic('idle', claudePane(['● Done.', '✻ Brewed for 8s'])),
    synthetic('working-spinner', claudePane(['● Reading files.', '✻ Actualizing… (13m 23s · ↓ 47.5k tokens)'])),
    synthetic('working-interrupt', claudePane(['● Reading files.'], { footer: '  ⏵⏵ bypass permissions on · esc to interrupt' })),
    synthetic('watching-monitor', claudePane(['● Done.'], { footer: '  ⏵⏵ bypass permissions on · 1 monitor · ↓ to manage' })),
    synthetic('watching-shells', claudePane(['● Done.'], { footer: `${CLAUDE_FOOTER} · 2 shells · ↓ to manage` })),
    synthetic('watching-workflow', claudePane(['● Done.'], { footer: '  ⏵⏵ bypass permissions on · 1 background dynamic workflow' })),
    synthetic('watching-artifact', claudePane(['● Done.'], { footer: '  ⏵⏵ bypass permissions on · 1 Artifact comment monitor · 1 shell' })),
    synthetic('watching-artifact-cut', claudePane(['● Done.'], { footer: '  ⏵⏵ bypass permissions on · 1 shell · 1 Artifact comm…' })),
    synthetic('watching-above-footer', claudePane(['● Done.'], { below: ['  · 2 shells', '  hint row'] })),
    synthetic('awaiting', claudePane(['● Started workers.', '✻ Waiting for 2 background agents and 1 dynamic workflow to finish', '', '      new task? /clear to save 169.1k tokens'])),
    synthetic('awaiting-stale', claudePane(['✻ Waiting for 1 dynamic workflow to finish', '', '● Follow-up answer.'])),
    synthetic('awaiting-boxed', ['✻ Waiting for 1 background agent', '╭────╮', '│ ❯ │', '╰────╯', CLAUDE_FOOTER, ''].join('\n')),
    synthetic('signed-out-footer', claudePane(['● Done.'], { footer: '  Not logged in · Run /login' })),
    synthetic('login-expired-row', claudePane(['> hello', '  ⎿  Login expired · Please run /login'])),
    synthetic('signed-out-history', ['  ⎿  Login expired · Please run /login', ...tail, ''].join('\n')),
    synthetic('dim-suggestion', claudePane(['● Done.'], { composer: `${ESC}[7mk${ESC}[0;2meep going${ESC}[0m` })),
    synthetic('theme-dark', menu([' Choose the text style that looks best with your terminal'], ['Auto (match terminal)', 'Dark mode ✔', 'Light mode'], 1)),
    synthetic('theme-auto', menu([' Choose the text style that looks best with your terminal'], ['Auto (match terminal)', 'Dark mode', 'Light mode'], 0)),
    synthetic('theme-unknown', menu([' Choose the text style that looks best with your terminal'], ['Daltonized', 'Dark mode', 'Light mode'], 0)),
    synthetic('security-notes', ['', ' Security notes:', '', ' 1. Claude can make mistakes', '', ' Press Enter to continue…', ''].join('\n')),
    synthetic('security-notes-quoted', claudePane(['● The notes said: Security notes: … Press Enter to continue…'])),
    synthetic('trust-no', menu(TRUST_TITLE, ['No, exit', 'Yes, I trust this folder'], 0, TRUST_HINT)),
    synthetic('trust-yes', menu(TRUST_TITLE, ['No, exit', 'Yes, I trust this folder'], 1, TRUST_HINT)),
    synthetic('trust-yes-first', menu(TRUST_TITLE, ['Yes, I trust this folder', 'No, exit'], 1, TRUST_HINT)),
    synthetic('trust-quoted', claudePane([menu(TRUST_TITLE, ['No, exit', 'Yes, I trust this folder'], 0, TRUST_HINT), '● It asked about trust.'])),
    synthetic('trust-styled', `${ESC}[1m Quick safety check:${ESC}(B Is this a project you created or one you trust?${ESC}[0m\n\n ${ESC}[36m❯ 1. Yes, I trust this folder${ESC}[0m\n   2. No, exit\n\n Enter to confirm · Esc to cancel\n`),
    synthetic('bypass-no', menu([' WARNING: Claude Code running in Bypass Permissions mode'], ['No, exit', 'Yes, I accept'], 0)),
    synthetic('bypass-yes', menu([' WARNING: Claude Code running in Bypass Permissions mode'], ['No, exit', 'Yes, I accept'], 1)),
    synthetic('api-key-yes', menu([' Detected a custom API key in your environment', ' Do you want to use this API key?'], ['Yes', 'No (recommended)'], 0)),
    synthetic('api-key-no', menu([' Detected a custom API key in your environment', ' Do you want to use this API key?'], ['Yes', 'No (recommended)'], 1)),
    synthetic('sign-in-select', menu([' Select login method:'], ['Claude account with subscription · Pro, Max, Team, or Enterprise', 'Anthropic Console account · API usage billing'], 0)),
    synthetic('login-oauth', ['', ' Browser didn\'t open? Use the url below to sign in (c to copy)', '', 'https://claude.example/oauth/authorize?code=true', '', ' Paste code here if prompted > '].join('\n')),
    synthetic('login-oauth-typed', ['', ' Browser didn\'t open? Use the url below to sign in', '', ' Paste code here if prompted > abc'].join('\n')),
    synthetic('cross-account-resume-exit', menu(RESUME_TITLE, RESUME_OPTIONS, 0)),
    synthetic('cross-account-resume-change', menu(RESUME_TITLE, RESUME_OPTIONS, 1)),
    synthetic('cross-account-resume-copy', menu(RESUME_TITLE, RESUME_OPTIONS, 2)),
    synthetic('cross-account-copy-back', menu([' Copy this session to the new account?'], ['Continue', 'Go Back'], 1)),
    synthetic('cross-account-copy-continue', menu([' Copy this session to the new account?'], ['Continue', 'Go Back'], 0)),
    synthetic('usage-limit-menu', ['', " You've hit your limit · resets Jan 2, 3pm (UTC)", '', ' What do you want to do?', '', ' ❯ 1. Stop and wait for limit to reset', '   2. Upgrade your plan', ''].join('\n')),
    synthetic('unknown-start', ['', ' Welcome to a brand new onboarding page', '', ' Something to read first', ''].join('\n')),
  ];
}

function codexPane(status: string | null, above: string[] = [], composer = 'Explain this codebase', hint: string | null = null): string {
  return [
    '╰───────────────────────────────────────────────╯',
    '  Tip: Use /status to see the session.',
    ...above,
    `${ESC}[1m›${ESC}[0m ${composer}`,
    '',
    ...(status === null ? [] : [status]),
    ...(hint === null ? [] : [hint]),
    '',
  ].join('\n');
}

const CODEX_COMPOSER = `${ESC}[2mAsk Codex to do anything${ESC}[0m`;
const CODEX_ERROR = `${ESC}[38;5;1m■ Selected model is at capacity. Please try a different model.${ESC}[39m`;

function codexFrames(): Frame[] {
  const synthetic = (id: string, screen: string): Frame => ({ id: `codex-${id}`, cli: 'codex', source: 'synthetic', screen, cwd: 'project' });
  const recorded = (id: string, file: string): Frame => ({
    id: `codex-${id}`,
    cli: 'codex',
    source: `recorded: apps/web/test/fixtures/${file}`,
    screen: readFileSync(resolve(import.meta.dirname, 'fixtures', file), 'utf8'),
  });
  return [
    synthetic('idle', codexPane('  gpt-5.6-terra default · ~/cases/project', [], CODEX_COMPOSER, '  ? for shortcuts')),
    synthetic('model-154', codexPane('  gpt-5.6-sol medium · Context 98% left · ~/cases/probe · 5h 99% left · weekly 94% left')),
    synthetic('model-typing', codexPane('  GPT-6-Luna default · ~/cases/project')),
    synthetic('no-model', codexPane(null, [], CODEX_COMPOSER, '  ← for agents · ? for shortcuts')),
    synthetic('working', codexPane('  gpt-5 default · ~/cases/project', ['• Working (3s • esc to interrupt)'], CODEX_COMPOSER)),
    synthetic('capacity', codexPane(`  ${ESC}[38;2;246;226;183mmock-model default${ESC}[39m · /owned/fixture`, [`${ESC}[1;2m› ${ESC}[0mdo work`, '', CODEX_ERROR, ''], CODEX_COMPOSER)),
    synthetic('capacity-overloaded', codexPane('  mock-model default · /owned/fixture', ['■ stream error: server_is_overloaded', ''], CODEX_COMPOSER)),
    synthetic('capacity-quoted', codexPane('  mock-model default · /owned/fixture', ['• The pane said:', '  ■ Selected model is at capacity.', ''], CODEX_COMPOSER)),
    synthetic('capacity-draft', codexPane('  mock-model default · /owned/fixture', [CODEX_ERROR, ''], 'user draft')),
    synthetic('background-terminals', codexPane('  gpt-5 default · ~/cases/project', ['  1 background terminal running · /ps to view · /stop to close', ''], CODEX_COMPOSER)),
    synthetic('trust', ['', ' Do you trust this folder?', '', `${ESC}[36m› 1. Trust and continue${ESC}[0m`, '  2. Back to agent command center', ''].join('\n')),
    synthetic('trust-back', ['', ' Do you trust this folder?', '', '  1. Trust and continue', '› 2. Back to agent command center', ''].join('\n')),
    synthetic('sign-in', ['', ' Welcome to Codex, the coding agent', '', ' Sign in with ChatGPT to use Codex as part of your plan', '', ' Press Enter to continue', ''].join('\n')),
    recorded('ambiguous-echo', 'codex-0.163-ambiguous-echo.ansi'),
    recorded('multiline-draft', 'codex-0.163-multiline-draft.ansi'),
  ];
}

const OC_EDGE = '╹' + '▀'.repeat(56);
const OC_HOME = ['  ┃', '  ┃  Ask anything... "Fix a TODO in the codebase"', '  ┃', '  ┃  Build  Big Pickle OpenCode Zen', `  ${OC_EDGE}`, '               ctrl+t variants  tab agents  ctrl+p commands', '  ~/cases/project                            1.3.0', ''].join('\n');

function piPane(stats: string | null, below: string[] = []): string {
  const rule = '─'.repeat(60);
  return [' Pi can explain its own features.', rule, '', rule, '~/cases/project', ...(stats === null ? [] : [stats]), ...below, ''].join('\n');
}

function dshPane(footer: string): string {
  return ['╭──────────────────────────────╮', '│ > ask                        │', '╰──────────────────────────────╯', footer, ''].join('\n');
}

function otherFrames(): Frame[] {
  const frame = (cli: string, id: string, screen: string, cwd?: string): Frame => ({ id: `${cli}-${id}`, cli, source: 'synthetic', screen, ...(cwd ? { cwd } : {}) });
  return [
    frame('opencode', 'home', OC_HOME),
    frame('opencode', 'variant', OC_HOME.replace('Big Pickle OpenCode Zen', 'Claude Sonnet 4.5 Anthropic · high')),
    frame('opencode', 'trailing-space', OC_HOME.replace('Big Pickle OpenCode Zen', 'Big Pickle ')),
    frame('opencode', 'wide', ['  ┃  Build  qwen3.8-27b Qwen 5090' + ' '.repeat(40) + 'sidebar/path', `  ${OC_EDGE}`, ' '.repeat(40) + 'tab agents  ctrl+p commands', ''].join('\n')),
    frame('opencode', 'no-provider', OC_HOME.replace('Big Pickle OpenCode Zen', 'No provider selected Connect a provider')),
    frame('opencode', 'shell-mode', OC_HOME.replace('Build  Big Pickle OpenCode Zen', 'Shell')),
    frame('opencode', 'forged', ['     ┃  Build  evil-model Evil', `     ${OC_EDGE}`, '  ┃', '  ┃  Build  Big Pickle OpenCode Zen', `  ${OC_EDGE}`, '  tab agents', ''].join('\n')),
    frame('opencode', 'forged-below', ['  ┃  Build  Big Pickle OpenCode Zen', `  ${OC_EDGE}`, '  ┃  Build  evil-model Evil', `  ${OC_EDGE}`, ''].join('\n')),
    frame('opencode', 'working', ['  ┃  Build  Big Pickle OpenCode Zen', `  ${OC_EDGE}`, '   ⬝⬝⬝■■■■■  esc interrupt', ''].join('\n')),
    frame('pi', 'live', piPane('0.8%/253k (auto)' + ' '.repeat(40) + 'qwen3.8-27b-pi • xhigh'), 'project'),
    frame('pi', 'provider', piPane('↑12k ↓3.4k $0.123 12.3%/200k (auto)     (anthropic) claude-sonnet-4-5 • medium'), 'project'),
    frame('pi', 'thinking-off', piPane('?/128k     gpt-5 • thinking off'), 'project'),
    frame('pi', 'arrow', piPane('3.0%/1.0M (auto)   auto • high → qwen/qwen3-coder • low'), 'project'),
    frame('pi', 'bare', piPane('0.8%/253k (auto)          llama3.3:70b'), 'project'),
    frame('pi', 'below', piPane('0.8%/253k (auto) • xp      qwen3.8-27b-pi • xhigh', ['my-ext: ready']), 'project'),
    frame('pi', 'no-model', piPane('0.8%/253k (auto)         no-model'), 'project'),
    frame('pi', 'tight', piPane('↑12k ↓3.4k R45k $0.123 12.3%/253k (auto)  qwen3.8-27b-pi •'), 'project'),
    frame('pi', 'tight-cut', piPane('↑12k ↓3.4k R45k $0.123 12.3%/253k (auto)  qwen3.8-2'), 'project'),
    frame('pi', 'working', piPane('0.8%/253k (auto)  m', ['── ⠋ Working']), 'project'),
    frame('deepseek', 'model', dshPane(' qwen3.8-27b · medium · th-scratch'), 'th-scratch'),
    frame('deepseek', 'model-only', dshPane(' deepseek-v4-flash'), 'th-scratch'),
    frame('deepseek', 'effort-field', dshPane(' medium · th-config'), 'th-config'),
    frame('deepseek', 'folder-field', dshPane(' th-config'), 'th-config'),
    frame('gemini', 'working', ['', ' ⠋ Thinking (esc to cancel, 3s)', '▀▀▀▀', ' > ', '▄▄▄▄', ''].join('\n')),
    frame('gemini', 'idle', ['', '▀▀▀▀', ' > ', '▄▄▄▄', ''].join('\n')),
    frame('omp', 'working', ['', '⠋ 12s > thinking', '╰─ ', ''].join('\n')),
    frame('omp', 'idle', ['', '╰─ ', ''].join('\n')),
    frame('grok', 'idle', ['', ' > ', ''].join('\n')),
    frame('antigravity', 'idle', ['', ' > ask', ''].join('\n')),
    frame('hands', 'idle', ['reverie-hands ready', '> ', ''].join('\n')),
    frame('shell', 'prompt', ['$ ls', 'README.md', '$ ', ''].join('\n')),
    frame('shell', 'quoting-claude', ['$ cat log', '✻ Thinking… (12s · ↓ 1k tokens)', '$ ', ''].join('\n')),
  ];
}

function corpus(): Frame[] {
  return [...claudeFrames(), ...codexFrames(), ...otherFrames()];
}

type Entry = (typeof STOCK_CLIS)[number];

/** The screen fields of the shipped registry, in the `clis.json` shape the Rust loader reads. */
function stockPatterns(): { clis: unknown[] } {
  const pick = <T extends object>(value: T | undefined, keys: readonly (keyof T)[]) =>
    value ? Object.fromEntries(keys.filter((key) => value[key] !== undefined).map((key) => [key, value[key]])) : undefined;
  return {
    clis: STOCK_CLIS.map((entry: Entry) => {
      const caps = entry.capabilities;
      const capabilities = {
        ...(caps.composerReadyMark ? { composerReadyMark: caps.composerReadyMark } : {}),
        ...(caps.workDetect ? { workDetect: pick(caps.workDetect, ['promptGlyph', 'workingLine', 'watchingLine', 'watchingLines', 'awaitingLine']) } : {}),
        ...(caps.modelDetect ? { modelDetect: pick(caps.modelDetect, ['screenLine', 'screenLines', 'rejectWords', 'configResolver']) } : {}),
      };
      const discovery = {
        ...(entry.discovery.version?.regex ? { version: { regex: entry.discovery.version.regex } } : {}),
        ...(entry.discovery.identity ? { identity: { regex: entry.discovery.identity.regex } } : {}),
      };
      return { id: entry.id, capabilities, discovery };
    }),
  };
}

function reading(found: ProviderScreenReading | null) {
  return found ? { id: found.screen.id, key: found.key, live: found.live } : null;
}

function verdict(frame: Frame) {
  const entry = STOCK_CLIS.find((cli) => cli.id === frame.cli);
  if (!entry) throw new Error(`no stock CLI ${frame.cli}`);
  const caps = entry.capabilities;
  const work = caps.workDetect;
  const text = frame.screen;
  const working = (work?.workingLine ? compileVersionRegex(work.workingLine) : null) ?? CLAUDE_WORKING_LINE_PATTERN;
  const awaitingLine = work?.awaitingLine ? compileVersionRegex(work.awaitingLine) : null;
  const awaiting = awaitingLine ? isAwaitingWorkers(text, awaitingLine, work?.promptGlyph ?? '❯') : false;
  const watchingLine = work?.watchingLine ? compileVersionRegex(work.watchingLine) : null;
  const detect = caps.modelDetect;
  const modelLine = detect?.screenLine ? compileVersionRegex(detect.screenLine) : null;
  const options: ProviderScreenReadOptions = { composerMark: caps.composerReadyMark, composerGlyph: work?.promptGlyph };
  const scan = { active: false, endReason: 'window' as const, shortOfComposer: true, answering: () => true };
  const startup = readStartupScreen(text, scan, NOW, options);
  return {
    id: frame.id,
    working: working.test(text) || awaiting,
    awaiting,
    watching: watchingLine ? watchingLabel(text, watchingLine, work?.watchingLines) : null,
    model:
      (modelLine &&
        readScreenModel(text, modelLine, detect?.screenLines ?? 1, { rejectWords: detect?.rejectWords, cwdBasename: frame.cwd })) ??
      null,
    signedOut: readSignedOutPane(text),
    capacity: nativeOffice().officeCapacityStallLine(text, work?.promptGlyph ?? '') ?? null,
    screen: reading(readProviderScreen(text, options)),
    screenAsk: reading(readProviderScreen(text, { ...options, crossAccount: 'ask' })),
    named: reading(nameProviderScreen(text, options)),
    showsComposer: showsComposer(text, caps.composerReadyMark),
    showsComposerRow: showsComposerRow(text, work?.promptGlyph),
    startup: startup
      ? { id: startup.id, label: startup.label, kind: startup.kind, answering: startup.answering, shown: startup.shown, resetAt: startup.resetAt ?? null }
      : null,
    trust: isTrustDialogScreen(text),
    trustKey: trustDialogNextKey(text),
    shape: screenShape(text),
  };
}

function pinned(file: string, value: unknown): void {
  const text = `${JSON.stringify(value, null, 2)}\n`;
  if (WRITE) writeFileSync(file, text);
  expect(JSON.parse(readFileSync(file, 'utf8'))).toEqual(JSON.parse(text));
}

describe('pane detector parity corpus', () => {
  it('exports the shipped screen patterns the Rust crate loads', () => {
    pinned(STOCK_FILE, stockPatterns());
  });

  it('covers every shipped CLI with frames of its own', () => {
    const frames = corpus();
    expect(new Set(frames.map((frame) => frame.id)).size).toBe(frames.length);
    for (const entry of STOCK_CLIS) expect(frames.some((frame) => frame.cli === entry.id), entry.id).toBe(true);
    pinned(FRAMES_FILE, { now: NOW, frames });
  });

  it('pins what the TypeScript detectors say about every frame', () => {
    pinned(VERDICTS_FILE, corpus().map(verdict));
  });
});
