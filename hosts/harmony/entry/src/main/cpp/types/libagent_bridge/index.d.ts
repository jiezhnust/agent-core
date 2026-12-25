export const checkCore: () => string;
export const chat: (configPath: string, input: string, onText: (text: string) => void) => Promise<string>;
export const cancelChat: () => void;
