import { nativeRequest } from './native-request.js';

/** One process per feed read or debounced cursor flush. */
export function chatBackend(args: string[], input: string | Iterable<string> = '', maxBuffer = 64 * 1024): Promise<string> {
  return nativeRequest(process.env.REVERIE_CHAT_BACKEND ?? 'reverie-backend', args, input, maxBuffer);
}
