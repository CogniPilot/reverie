import { basename, extname } from 'node:path';
import type { SessionAttachmentHistoryItem } from './types/session.js';
import type { AttachmentDetectedEvent } from './types/tools.js';
import { getAttachmentType } from './attachment-registry.js';
import { nativeOffice } from './owner-auth/native-module.js';

export interface ExternalAttachmentHistoryInput {
  sessionId: string;
  externalPath: string;
  fileName?: string;
  extension?: string;
  size: number;
  mtimeMs?: number;
  timestamp?: number;
}

export function normalizeAttachmentExtension(extensionOrPath: string): string {
  const value = extensionOrPath.startsWith('.') ? extensionOrPath : extname(extensionOrPath) || extensionOrPath;
  return value.toLowerCase().replace(/^\./, '');
}

export function sanitizeAttachmentHistoryItem(item: SessionAttachmentHistoryItem): SessionAttachmentHistoryItem {
  return JSON.parse(nativeOffice().officePublicAttachmentRow(JSON.stringify(item)));
}

export function buildDetectedAttachmentHistoryItem(event: AttachmentDetectedEvent): SessionAttachmentHistoryItem {
  return {
    id: `detected:${event.relativePath || event.fileName}`,
    sessionId: event.sessionId,
    fileName: event.fileName,
    extension: normalizeAttachmentExtension(event.extension),
    attachmentType: event.attachmentType,
    size: event.size,
    mtimeMs: 0,
    timestamp: event.timestamp,
    source: 'detected',
    relativePath: event.relativePath,
  };
}

export function buildExternalAttachmentHistoryItem(
  input: ExternalAttachmentHistoryInput
): SessionAttachmentHistoryItem {
  const extension = normalizeAttachmentExtension(input.extension || input.fileName || input.externalPath);
  const fileName = input.fileName || basename(input.externalPath);
  return {
    id: nativeOffice().officeExternalAttachmentId(input.externalPath, fileName),
    sessionId: input.sessionId,
    fileName,
    extension,
    attachmentType: getAttachmentType(extension),
    size: input.size,
    mtimeMs: input.mtimeMs ?? 0,
    timestamp: input.timestamp ?? Date.now(),
    source: 'external',
    externalPath: input.externalPath,
  };
}
