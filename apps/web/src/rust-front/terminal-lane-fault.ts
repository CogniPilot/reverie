/** The text of the owner's refusal of a request whose outcome it does not know. */
export const OUTCOME_UNKNOWN = 'Terminal request outcome is unknown';

/**
 * A terminal lane request the owner did not serve, with the HTTP status a route gives its own caller. With
 * `outcomeUnknown` the request reached the owner, or may yet reach it, and may have been carried out: a caller that
 * changed something reads the owner's state again rather than taking the failure as "nothing happened".
 */
export class TerminalLaneFault extends Error {
  constructor(
    readonly statusCode: number,
    message: string,
    readonly outcomeUnknown = false
  ) {
    super(message);
    this.name = 'TerminalLaneFault';
  }
}
