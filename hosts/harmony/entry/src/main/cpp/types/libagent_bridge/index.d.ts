export const checkCore: () => string;
export const chat: (configPath: string, input: string, onText: (text: string) => void, agentId: string) => Promise<string>;
export const cancelChat: () => void;
export const listAgents: () => string;

export const loadHistory: (configPath: string, agentId: string) => string;

export const loadMemories: (configPath: string, agentId: string) => string;

export const loadMemoryHistory: (configPath: string, agentId: string, memoryId: string) => string;
