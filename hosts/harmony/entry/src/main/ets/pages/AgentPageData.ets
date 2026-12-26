export interface AgentPageParams { id: string; name: string; }
export interface MemoryRecord { id: string; content: string; }
export interface MemoryListResult { ok: boolean; memories?: MemoryRecord[]; error?: string; }

export interface MemoryHistoryParams { id: string; name: string; memoryId: string; }
export interface MemoryChangeRecord { before: string | null; after: string | null; recorded_at_ms: number; }
export interface MemoryHistoryResult { ok: boolean; changes?: MemoryChangeRecord[]; error?: string; }
