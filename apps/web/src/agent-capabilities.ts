/** Caller-specific facts, produced by the same Board caller/lead gates as writes. */
export interface AgentCapabilities {
  /** Protocol support alone conveys no deployment permission. */
  build?: { version: string; revision: string | null };
  officeUpdate?: 'prepared-v1';
  /** The agent command paths of the CLI built from this server's source; absent on servers older than this check. */
  cli?: { commands: string[] };
  checkedAt: number;
  identity: { kind: 'owner' | 'agent'; sessionId?: string; employeeId?: string; name: string };
  board: {
    read: boolean;
    fileIssue: boolean;
    /** Optional for compatibility with older capability endpoints. */
    editBoardIssues?: boolean;
    manageDecisions?: boolean;
    createDecision: boolean;
    manageBoard: boolean;
    clearDecision: boolean;
    reason: string;
  };
  company: { manageOffice?: boolean; manageGoals?: boolean; manageModels?: boolean; goalPreconditions?: string; recoverEmployees: boolean; moveOwnPlan: boolean; managePlans: boolean; planPreconditions: string };
}
