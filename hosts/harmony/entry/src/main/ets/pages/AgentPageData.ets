export interface AgentPageParams { id: string; name: string; }
export interface MemoryRecord { id: string; content: string; }
export interface MemoryListResult { ok: boolean; memories?: MemoryRecord[]; error?: string; }
