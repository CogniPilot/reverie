import { useTerminalOwner } from '../../src/rust-front/terminal-owner.js';
import { fakeTerminalOwner } from '../helpers/fake-terminal-owner.js';

// The protocol fixture supplies fd 3 and uses a fake owner for the separate terminal lanes.
useTerminalOwner(() => fakeTerminalOwner());
