/**
 * @fileoverview Centralized Map size limits for memory management.
 *
 * These constants define maximum sizes for Maps that track ephemeral data.
 * Without limits, long-running sessions can accumulate unbounded entries
 * leading to memory leaks.
 *
 * Memory Budget Rationale:
 * - Assuming average entry size of ~1KB
 * - Activity/results per agent × agents = bounded by these limits
 * - Total Map overhead: <50MB even under heavy load
 *
 * @module config/map-limits
 */

// ============================================================================
// SSE Client Limits
// ============================================================================

/**
 * Maximum concurrent SSE client connections.
 * Each connection holds an open HTTP response and receives all broadcast events.
 */
export const MAX_SSE_CLIENTS = 100;

/**
 * Maximum cron-job run-history records retained across all jobs. Oldest runs
 * (by startedAt) are pruned when exceeded — bounds state.json growth from
 * frequently-firing or perpetually-skipped jobs.
 */
export const MAX_CRON_RUN_HISTORY = 500;

/**
 * Maximum saved cron jobs. Jobs persist to state.json, so an unbounded count
 * would grow it without limit; creation past the cap is rejected with 400.
 */
export const MAX_CRON_JOBS = 100;
