import { nativeRequest } from './native-request.js';

/** One batch per feed read or debounced cursor flush. */
export function chatBackend(args: string[], input = '', maxBuffer = 64 * 1024): Promise<string> {
  return nativeRequest(process.env.REVERIE_CHAT_BACKEND ?? 'reverie-backend', args, input, maxBuffer);
}
