/**
 * @fileoverview Reads one small regular file that another process of the container publishes.
 */
import { constants, promises as fs } from 'node:fs';

export type BoundedRead = { readonly text: string; readonly mtimeMs: number } | 'missing' | 'unreadable';

/**
 * The whole file as text, when it is a regular file of at most `limit` bytes. O_NOFOLLOW: a link at that path is
 * ignored. O_NONBLOCK: a FIFO or device put there cannot hang the open. The type is checked on the open file, not on
 * the path, so it cannot be swapped between the check and the read; at most one byte more than the limit is read,
 * so a file that grows after the check is still bounded.
 */
export async function readBoundedFile(file: string, limit: number): Promise<BoundedRead> {
  let handle: import('node:fs/promises').FileHandle | undefined;
  try {
    handle = await fs.open(file, constants.O_RDONLY | constants.O_NONBLOCK | constants.O_NOFOLLOW);
    const stat = await handle.stat();
    if (!stat.isFile() || stat.size > limit) return 'unreadable';
    const buffer = Buffer.alloc(limit + 1);
    const { bytesRead } = await handle.read(buffer, 0, buffer.length, 0);
    if (bytesRead > limit) return 'unreadable';
    return { text: buffer.subarray(0, bytesRead).toString('utf-8'), mtimeMs: stat.mtimeMs };
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === 'ENOENT' ? 'missing' : 'unreadable';
  } finally {
    await handle?.close().catch(() => undefined);
  }
}
