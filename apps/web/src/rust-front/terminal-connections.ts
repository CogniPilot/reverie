import { nativeOffice } from '../owner-auth/native-module.js';
import { TerminalLaneFault } from './terminal-lane-fault.js';
import { terminalReads, terminalReadsInFront } from './terminal-reads.js';

/** The console keeps the private socket objects. The front owns their slots. */
class FrontTerminalConnections {
  register(sessionId: string, client?: string): { id: string; replaced?: string } | undefined {
    const reply = terminalReads().request({ registerConnection: { sessionId, client } });
    if (reply === 'connectionsFull') return undefined;
    const admission = (reply as { connected?: { id: number; replaced: number | null } }).connected;
    if (!admission || !Number.isSafeInteger(admission.id))
      throw new TerminalLaneFault(503, 'Terminal connection admission is unavailable');
    return { id: String(admission.id), replaced: admission.replaced === null ? undefined : String(admission.replaced) };
  }

  unregister(sessionId: string, connection: string): void {
    terminalReads().request({ releaseConnection: { sessionId, connection: Number(connection) } });
  }

  count(sessionId: string): number {
    const reply = terminalReads().request({ countConnections: { sessionId } }) as { connections?: { count: number } };
    return reply.connections?.count ?? 0;
  }
}

export function terminalConnections() {
  return terminalReadsInFront() ? new FrontTerminalConnections() : new (nativeOffice().OfficeTerminalConnections)();
}
