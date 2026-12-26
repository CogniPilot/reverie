import { nativeOffice, type NativeClaudeDeliveryMark } from './owner-auth/native-module.js';
import { claudeProjectsDir } from './utils/claude-transcript.js';

export type TranscriptMark = NativeClaudeDeliveryMark;

export async function locateClaudeTranscript(conversationId: string, configDir?: string): Promise<string | undefined> {
  return (await nativeOffice().officeLocateClaudeDelivery(claudeProjectsDir(configDir), conversationId)) ?? undefined;
}

export async function markTranscript(file: string): Promise<TranscriptMark | undefined> {
  return (await nativeOffice().officeMarkClaudeDelivery(file)) ?? undefined;
}

export async function findDeliveredTurn(mark: TranscriptMark, line: string, consumed: ReadonlySet<number>): Promise<number | undefined> {
  return (await mark.find(line, [...consumed])) ?? undefined;
}
