/**
 * How the turns on a Claude Code pane ended. Frames: test/fixtures/claude-model-frames.ts.
 */
import { describe, expect, it } from 'vitest';
import { failedAtOnce, lastPaneTurn, paneTurns } from '../src/pane-turn-outcome.js';
import {
  IDLE,
  NOTICE,
  PROMPT_TOO_LONG_LIMIT_ROW,
  WAKE_ROW,
  frame,
  glyph,
  incidentFrame,
} from './fixtures/claude-model-frames.js';

const WAKE = 'Reverie: new chat messages are waiting. Read them with reverie agent chat read.';

describe('the turns on a pane', () => {
  it('reads every wake of the incident as a turn that failed at once on two provider errors', () => {
    const turns = paneTurns(incidentFrame(), glyph);
    expect(turns).toHaveLength(12);
    for (const turn of turns)
      expect(turn).toEqual({
        prompt: WAKE,
        errors: ['prompt-too-long', 'usage-limit'],
        acted: false,
        errorRows: [expect.stringMatching(/^Prompt is too long · automatic compaction failed/)],
      });
    expect(failedAtOnce(lastPaneTurn(incidentFrame(), glyph))).toBe(true);
  });

  it('does not count a turn that worked before it failed', () => {
    const screen = frame([
      WAKE_ROW,
      '● Bash(reverie agent chat read)',
      '  ⎿  2 new messages',
      PROMPT_TOO_LONG_LIMIT_ROW,
    ]);
    expect(lastPaneTurn(screen, glyph)).toMatchObject({ prompt: WAKE, acted: true });
    expect(failedAtOnce(lastPaneTurn(screen, glyph))).toBe(false);
  });

  it('reads the newest prompt, a wrapped prompt and an API error', () => {
    const screen = frame([
      WAKE_ROW,
      PROMPT_TOO_LONG_LIMIT_ROW,
      '❯ /model claude-opus-5-5',
      '  ⎿  Set model to Opus 5.5',
      '❯ Reverie: your fable usage limit was reached, so you now run on claude-opus-5-5. Continue where you',
      '  left off.',
      '  ⎿  API Error: 500 {"type":"error","error":{"type":"api_error","message":"Internal server error"}}',
    ]);
    expect(paneTurns(screen, glyph).map((turn) => turn.prompt)).toEqual([
      WAKE,
      '/model claude-opus-5-5',
      'Reverie: your fable usage limit was reached, so you now run on claude-opus-5-5. Continue where you left off.',
    ]);
    expect(lastPaneTurn(screen, glyph)).toMatchObject({ errors: ['api-error'], acted: false });
  });

  it('reads no failure on an ordinary pane, a notice without a prompt, or no frame', () => {
    expect(failedAtOnce(lastPaneTurn(IDLE, glyph))).toBe(false);
    expect(paneTurns(NOTICE, glyph)).toEqual([]);
    expect(paneTurns(null, glyph)).toEqual([]);
    expect(paneTurns(incidentFrame(), '›')).toEqual([]);
  });
});

describe('a refusal of the account on a turn', () => {
  it('reads the provider’s refusal on a turn’s error row, and never an answer that quotes one', () => {
    const refused = frame([WAKE_ROW, '  ⎿  Credit balance is too low']);
    expect(lastPaneTurn(refused, glyph)).toMatchObject({
      errors: ['account-refused'],
      errorRows: ['Credit balance is too low'],
      acted: false,
    });
    expect(failedAtOnce(lastPaneTurn(refused, glyph))).toBe(true);
    const answer = frame([WAKE_ROW, '● The organization is disabled in the fixture, as the test expects.']);
    expect(lastPaneTurn(answer, glyph)).toMatchObject({ errors: [], errorRows: [], acted: true });
  });
});
