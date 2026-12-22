/**
 * @fileoverview Validators for names that are placed on a shell command line.
 *
 * The Read My Mind predictor starts a one-shot provider process inside a tmux
 * session and passes it a model name and a session name. Both are checked here
 * before they reach a command line.
 *
 * @module shell-safe-names
 */

/**
 * Validates that a model name is safe for shell use.
 * Allows alphanumeric characters, hyphens, underscores, dots and slashes
 * (for model paths like claude/opus-4.5), up to 100 characters.
 */
export function isValidModelName(model: string): boolean {
  if (!model || typeof model !== 'string') return false;
  return /^[a-zA-Z0-9._/-]+$/.test(model) && model.length <= 100;
}

/**
 * Validates that a mux session name is safe for shell use.
 * Allows alphanumeric characters, hyphens and underscores, up to 100 characters.
 */
export function isValidMuxName(muxName: string): boolean {
  if (!muxName || typeof muxName !== 'string') return false;
  return /^[a-zA-Z0-9_-]+$/.test(muxName) && muxName.length <= 100;
}
