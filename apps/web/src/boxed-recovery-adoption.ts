import { nativeOffice } from './owner-auth/native-module.js';

type Pane = Readonly<{ paneId: string; panePid: number; paneStartTicks: string }>;

/** Read-only evidence from the Rust recovery journal. The canonical writer checks the original wire again. */
export interface BoxedRecoveryOffer {
  readonly continuation: string;
  readonly originalConversation: string | null;
  readonly original: Pane & { readonly generation: string };
  readonly replacement: Pane & { readonly incarnation: string };
  readonly receipt: Readonly<{ conversation: string; generation: string }>;
}

export function boxedRecoveryOffer(root: string, session: string): string | undefined {
  const native = nativeOffice();
  return native.officeBoxedRecoveryPending(root, session)
    ? native.officeBoxedRecoveryAdoption(root, session) ?? undefined
    : undefined;
}
