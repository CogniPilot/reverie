/**
 * Pure model decisions: which frames a slash command may be typed into, how a per-model limit is
 * read, and what the office does next. Frames: test/fixtures/claude-model-frames.ts.
 */
import { describe, expect, it } from 'vitest';
import {
  fallbackRestoreAt,
  limitPromptSurface,
  modelIdForDisplay,
  modelMatchesDisplay,
  paneRefusesCommand,
  planEmployeeModel,
  promptTooLongAfterSwitch,
  readModelConfirmation,
  readModelLimit,
  type ModelPlanInput,
} from '../src/employee-model-policy.js';
import { composerIsEmpty } from '../src/session-submit-verifier.js';
import {
  ACCOUNT_LIMIT,
  DRAFT,
  RESEND_PLACEHOLDER,
  RESEND_PLACEHOLDER_FAINT,
  incidentFrame,
  FOOTER,
  IDLE,
  MENU,
  NOTICE,
  NOW,
  WORKING,
  frame,
  glyph,
} from './fixtures/claude-model-frames.js';

describe('which frames a slash command may be typed into', () => {
  it('allows only an idle, empty composer', () => {
    expect(paneRefusesCommand(IDLE, glyph)).toBeNull();
    expect(paneRefusesCommand(WORKING, glyph)).toBe('working');
    expect(paneRefusesCommand(DRAFT, glyph)).toBe('composer-not-empty');
    expect(paneRefusesCommand(null, glyph)).toBe('unreadable');
  });
  it('never types into a limit menu, the auto-continue footer or another dialog', () => {
    expect(paneRefusesCommand(MENU, glyph)).toBe('limit-prompt');
    expect(paneRefusesCommand(FOOTER, glyph)).toBe('limit-prompt');
    const trust = [
      'Do you trust the files in this folder?',
      '❯ 1. Yes, proceed',
      '  2. No, exit',
      '',
      'Enter to confirm · Esc to cancel',
    ].join('\n');
    expect(paneRefusesCommand(trust, glyph)).toBe('dialog');
  });
  it('refuses a screen with no composer at all', () => {
    expect(
      paneRefusesCommand('Choose the text style that looks best with your terminal\n  1. Auto\n  2. Dark mode', glyph)
    ).toBe('no-composer');
  });
});

describe('reading a per-model limit', () => {
  it('reads the family, the stated reset and the surface', () => {
    expect(readModelLimit(NOTICE, NOW)).toEqual({
      family: 'fable',
      resetAt: Date.UTC(2026, 10, 26, 4, 0),
      surface: 'notice',
    });
    expect(readModelLimit(MENU, NOW)).toMatchObject({ family: 'fable', surface: 'menu' });
    expect(readModelLimit(FOOTER, NOW)).toMatchObject({ family: 'fable', surface: 'footer' });
    expect(limitPromptSurface(IDLE)).toBeNull();
  });
  it('reads a bare notice only just above the composer, and a passed reset as over', () => {
    const worked = frame([
      "  ⎿  You've hit your Fable limit · resets Nov 26, 4am (UTC)",
      ...Array.from({ length: 10 }, (_, i) => `● Later work, step ${i + 1}.`),
      '✻ Brewed for 6s · done 12:00 AM',
    ]);
    expect(readModelLimit(worked, NOW)).toBeNull();
    const after = Date.UTC(2026, 10, 26, 5, 0);
    expect(
      planEmployeeModel({
        fallbackModel: 'claude-opus-5-5',
        display: 'Fable 5.2',
        limit: readModelLimit(NOTICE, after),
        now: after,
      })
    ).toEqual({ kind: 'none', reason: 'nothing-to-do' });
  });
  it('ignores an account-wide limit and an ordinary frame', () => {
    expect(readModelLimit(ACCOUNT_LIMIT, NOW)).toBeNull();
    expect(readModelLimit(IDLE, NOW)).toBeNull();
    expect(readModelLimit(frame(['  ⚠ 5-hour limit reached ∙ resets 8pm']), NOW)).toBeNull();
  });
});

describe('model names', () => {
  it('matches ids and aliases against the reported display name', () => {
    expect(modelMatchesDisplay('claude-opus-5-5', 'Opus 5.5')).toBe(true);
    expect(modelMatchesDisplay('claude-opus-5-5', 'Opus 5.5 (1M context)')).toBe(true);
    expect(modelMatchesDisplay('opus', 'Opus 5.5')).toBe(true);
    expect(modelMatchesDisplay('claude-opus-5-5', 'Fable 5.2')).toBe(false);
    expect(modelMatchesDisplay('claude-opus-5', 'Opus 5.5')).toBe(true);
    expect(modelMatchesDisplay('claude-opus-5-5', undefined)).toBe(false);
    expect(modelMatchesDisplay('claude-sonnet-4-5-20250929', 'Sonnet 4.5')).toBe(true);
    expect(modelMatchesDisplay('claude-opus-5-6', 'Opus 5.6')).toBe(true);
    expect(modelMatchesDisplay('claude-sonnet-5-6', 'Sonnet 5.6')).toBe(true);
    expect(modelMatchesDisplay('claude-opus-5-6', 'Opus 5.5')).toBe(false);
  });
  it('names the id of a plain display name and reads Claude’s confirmation', () => {
    expect(modelIdForDisplay('Fable 5.2')).toBe('claude-fable-5-2');
    expect(modelIdForDisplay('Opus 5')).toBe('claude-opus-5');
    expect(modelIdForDisplay('my-local-model')).toBeUndefined();
    const confirmed = frame(
      ['❯ /model claude-opus-5-5', '  ⎿  Set model to Opus 5.5 and saved as your default for new sessions'],
      { model: 'Opus 5.5' }
    );
    expect(readModelConfirmation(confirmed)).toBe('Opus 5.5');
    expect(readModelConfirmation(IDLE)).toBeUndefined();
  });
});

describe('the next step for an employee', () => {
  const base: ModelPlanInput = { fallbackModel: 'claude-opus-5-5', display: 'Fable 5.2', limit: null, now: NOW };
  it('does nothing without a choice, a limit or a known model', () => {
    expect(planEmployeeModel(base)).toEqual({ kind: 'none', reason: 'nothing-to-do' });
    expect(planEmployeeModel({ ...base, preferred: 'claude-opus-5-5', display: undefined })).toEqual({
      kind: 'none',
      reason: 'model-unknown',
    });
    expect(planEmployeeModel({ ...base, preferred: 'claude-fable-5-2' })).toEqual({
      kind: 'none',
      reason: 'nothing-to-do',
    });
  });
  it('switches to the recorded choice', () => {
    expect(planEmployeeModel({ ...base, preferred: 'claude-opus-5-5' })).toEqual({
      kind: 'switch',
      model: 'claude-opus-5-5',
      reason: 'preference',
    });
  });
  it('falls back off a live per-model limit, pressing Escape only for its menu or footer', () => {
    const notice = planEmployeeModel({ ...base, limit: readModelLimit(NOTICE, NOW) });
    expect(notice).toEqual({
      kind: 'fallback',
      escape: false,
      record: {
        from: 'Fable 5.2',
        family: 'fable',
        to: 'claude-opus-5-5',
        restore: 'claude-fable-5-2',
        resetAt: Date.UTC(2026, 10, 26, 4, 0),
        at: NOW,
      },
    });
    expect(planEmployeeModel({ ...base, limit: readModelLimit(MENU, NOW) })).toMatchObject({
      kind: 'fallback',
      escape: true,
    });
    expect(planEmployeeModel({ ...base, limit: readModelLimit(FOOTER, NOW) })).toMatchObject({
      kind: 'fallback',
      escape: true,
    });
    // A recorded choice is what comes back after the reset.
    expect(planEmployeeModel({ ...base, preferred: 'fable', limit: readModelLimit(NOTICE, NOW) })).toMatchObject({
      record: { restore: 'fable' },
    });
  });
  it('leaves an old notice, a disabled switch and a limit on the fallback itself alone', () => {
    expect(planEmployeeModel({ ...base, display: 'Opus 5.5', limit: readModelLimit(NOTICE, NOW) })).toEqual({
      kind: 'none',
      reason: 'nothing-to-do',
    });
    expect(planEmployeeModel({ ...base, fallbackModel: null, limit: readModelLimit(NOTICE, NOW) })).toEqual({
      kind: 'none',
      reason: 'nothing-to-do',
    });
    expect(
      planEmployeeModel({ ...base, fallbackModel: 'claude-fable-5-3', limit: readModelLimit(NOTICE, NOW) })
    ).toEqual({ kind: 'none', reason: 'nothing-to-do' });
  });
  it('holds the fallback until the reset, then restores and forgets it', () => {
    const record = {
      from: 'Fable 5.2',
      family: 'fable',
      to: 'claude-opus-5-5',
      restore: 'claude-fable-5-2',
      resetAt: NOW + 3_600_000,
      at: NOW,
    };
    expect(planEmployeeModel({ ...base, display: 'Opus 5.5', fallback: record })).toEqual({
      kind: 'none',
      reason: 'nothing-to-do',
    });
    // A restart came back on the limited model before the reset: back to the fallback.
    expect(planEmployeeModel({ ...base, display: 'Fable 5.2', fallback: record })).toEqual({
      kind: 'switch',
      model: 'claude-opus-5-5',
      reason: 'fallback',
    });
    const later = fallbackRestoreAt(record);
    expect(later).toBe(NOW + 3_600_000 + 120_000);
    expect(planEmployeeModel({ ...base, display: 'Opus 5.5', fallback: record, now: later })).toEqual({
      kind: 'switch',
      model: 'claude-fable-5-2',
      reason: 'restore',
    });
    expect(planEmployeeModel({ ...base, display: 'Fable 5.2', fallback: record, now: later })).toEqual({
      kind: 'clear-fallback',
      restored: true,
    });
    expect(
      planEmployeeModel({ ...base, display: 'Opus 5.5', fallback: { ...record, restore: undefined }, now: later })
    ).toEqual({ kind: 'clear-fallback', restored: false });
  });
  it('never falls back twice while one is in force', () => {
    const record = { family: 'fable', to: 'claude-opus-5-5', restore: 'fable', resetAt: NOW + 3_600_000, at: NOW };
    expect(
      planEmployeeModel({ ...base, display: 'Fable 5.2', fallback: record, limit: readModelLimit(NOTICE, NOW) }).kind
    ).toBe('switch');
    const opusLimit = readModelLimit(
      frame(["  ⎿  You've hit your Opus limit · resets 6am"], { model: 'Opus 5.5' }),
      NOW
    );
    expect(planEmployeeModel({ ...base, display: 'Opus 5.5', fallback: record, limit: opusLimit })).toEqual({
      kind: 'none',
      reason: 'fallback-limited',
    });
  });
});

describe('the pane of an employee whose every turn failed on a per-model limit (Stan, 2026-11-27)', () => {
  const now = Date.UTC(2026, 10, 27, 12, 0);
  it('reads the placeholder Claude Code shows after a failed request as an empty composer', () => {
    for (const placeholder of [RESEND_PLACEHOLDER, RESEND_PLACEHOLDER_FAINT]) {
      const screen = incidentFrame(placeholder);
      expect(composerIsEmpty(screen, glyph)).toBe(true);
      expect(paneRefusesCommand(screen, glyph)).toBeNull();
    }
    // The same words typed by somebody are a draft, and a draft is never typed over.
    expect(paneRefusesCommand(incidentFrame('Once fixed, resend your message'), glyph)).toBe('composer-not-empty');
  });
  it('reads the limit inside a failed compaction as the per-model limit, with its reset', () => {
    expect(readModelLimit(incidentFrame(), now)).toEqual({
      family: 'fable',
      resetAt: Date.UTC(2026, 11, 2, 23, 0),
      surface: 'notice',
    });
    expect(
      planEmployeeModel({
        fallbackModel: 'claude-opus-5-5',
        display: 'Fable 5.2',
        limit: readModelLimit(incidentFrame(), now),
        now,
      })
    ).toMatchObject({ kind: 'fallback', escape: false, record: { family: 'fable', to: 'claude-opus-5-5' } });
  });
});

describe('a conversation too long for the model switched to', () => {
  const nudge =
    '❯ Reverie: your fable usage limit was reached, so you now run on claude-opus-5-5. Continue where you left off.';
  it('reads only a failed turn below the /model on the same frame', () => {
    const switched = ['❯ /model claude-opus-5-5', '  ⎿  Set model to Opus 5.5'];
    expect(promptTooLongAfterSwitch(frame([...switched, nudge, '  ⎿  Prompt is too long']), glyph)).toBe(true);
    // The failures from before the switch, a turn that worked, the /model's own turn, a /compact's turn.
    expect(promptTooLongAfterSwitch(incidentFrame(), glyph)).toBe(false);
    expect(promptTooLongAfterSwitch(frame([...switched, nudge, '● Reading the room.']), glyph)).toBe(false);
    expect(promptTooLongAfterSwitch(frame(switched), glyph)).toBe(false);
    expect(promptTooLongAfterSwitch(frame([...switched, '❯ /compact', '  ⎿  Prompt is too long']), glyph)).toBe(false);
    expect(promptTooLongAfterSwitch(frame([...switched, nudge, '  ⎿  API Error: 500']), glyph)).toBe(false);
  });
});
