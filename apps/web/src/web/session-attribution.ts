import type { Session } from '../session.js';
import type { SessionPort } from './ports/session-port.js';

type SavedSessions = Readonly<Record<string, { id: string; owner?: string }>>;

/**
 * A merged view needs agreement about the owner of every contributing record.
 * A conversation can point to an Office tab only while it identifies one live
 * tab unambiguously. Do not resolve conflicts by iteration order.
 */
export function sessionAttribution(live: SessionPort['sessions'], saved: SavedSessions) {
  const owners = new Map<string, string | undefined>();
  const conversations = new Map<string, Session | undefined>();
  const include = (key: string, row: SavedSessions[string]) => {
    if (key !== row.id) {
      owners.set(key, undefined);
      owners.set(row.id, undefined);
    } else if (owners.has(key) && owners.get(key) !== row.owner) {
      owners.set(key, undefined);
    } else {
      owners.set(key, row.owner);
    }
  };
  for (const [key, row] of Object.entries(saved)) include(key, row);
  for (const [key, row] of live) {
    include(key, row);
    const thread = row.claudeSessionId;
    if (thread) conversations.set(thread, conversations.has(thread) || key !== row.id ? undefined : row);
  }

  function conversationSession(thread: unknown) {
    return typeof thread === 'string' ? conversations.get(thread) : undefined;
  }

  return { owners, conversationSession };
}
