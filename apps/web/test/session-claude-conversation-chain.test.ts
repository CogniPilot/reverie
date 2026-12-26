/**
 * @fileoverview Session.claudeSessionChain — the record of which Claude
 * conversations a pane has actually been on.
 *
 * An authenticated CLI hook extends the chain. A correlated transcript can
 * inform the response viewer, and only a provider observation joins the
 * durable record used when a mux pane is restored.
 */
import { describe, expect, it } from 'vitest';
import { Session } from '../src/session.js';

describe('Session claude conversation chain', () => {
  it('extends the chain only for a first-hand adoption', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'claude' });

    // A correlated guess: adopted for display, but never recorded.
    session.adoptClaudeSessionId('guessed-conversation');
    expect(session.claudeSessionId).toBe('guessed-conversation');
    expect(session.claudeSessionChain).toEqual([]);
    expect(session.claudeSessionIdIsFirstHand).toBe(false);

    // The CLI's own hook: recorded.
    session.adoptClaudeSessionId('hook-conversation', { firstHand: true });
    expect(session.claudeSessionChain).toEqual(['hook-conversation']);
    expect(session.claudeSessionIdIsFirstHand).toBe(true);
  });

  it('records a /clear successor once, however many prompts report it', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'claude' });

    session.adoptClaudeSessionId('conv-1', { firstHand: true });
    session.adoptClaudeSessionId('conv-1', { firstHand: true }); // every prompt reports the same id
    session.adoptClaudeSessionId('conv-2', { firstHand: true }); // the user ran /clear

    expect(session.claudeSessionChain).toEqual(['conv-1', 'conv-2']);
    expect(session.claudeSessionId).toBe('conv-2');
  });

  it('moves a resumed conversation to the tail instead of duplicating it', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'claude' });

    session.adoptClaudeSessionId('conv-1', { firstHand: true });
    session.adoptClaudeSessionId('conv-2', { firstHand: true });
    session.adoptClaudeSessionId('conv-1', { firstHand: true }); // /resume back

    expect(session.claudeSessionChain).toEqual(['conv-2', 'conv-1']);
  });

  it('round-trips the chain through toState and re-pins the conversation on restore', () => {
    const original = new Session({ workingDir: '/tmp', mode: 'claude' });
    original.adoptClaudeSessionId('conv-1', { firstHand: true });
    original.adoptClaudeSessionId('conv-2', { firstHand: true });

    const state = original.toState() as { claudeSessionChain?: string[] };
    expect(state.claudeSessionChain).toEqual(['conv-1', 'conv-2']);

    // Boot recovery rebuilds the pane from that state. The launch id would point
    // the viewer at the pre-/clear conversation; the chain's tail corrects it.
    const restored = new Session({
      workingDir: '/tmp',
      mode: 'claude',
      id: original.id,
      claudeSessionChain: state.claudeSessionChain,
    });
    expect(restored.claudeSessionId).toBe('conv-2');
    // ⚠️ NOT restored: a persisted claim is not a fact. The pane re-earns the
    // guess-free path from its next hook.
    expect(restored.claudeSessionIdIsFirstHand).toBe(false);
  });

  it('omits the chain from toState when the pane never moved conversation', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'claude' });
    expect((session.toState() as { claudeSessionChain?: string[] }).claudeSessionChain).toBeUndefined();
  });

  it('leaves a fresh pane on its launch id', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'claude' });
    expect(session.claudeSessionId).toBe(session.id);
    expect(session.claudeSessionChain).toEqual([]);
  });
});
