// Finish isolating HOME, credentials and instance paths before importing any Office code.
import './setup.js';

// A manager built without a front's terminal lanes takes a fake terminal owner (test/helpers/fake-terminal-owner.ts):
// no manager in the suite reaches tmux unless its test runs it behind a real front.
const { useTerminalOwner } = await import('../src/rust-front/terminal-owner.js');
const { fakeTerminalOwner } = await import('./helpers/fake-terminal-owner.js');
useTerminalOwner(() => fakeTerminalOwner());
