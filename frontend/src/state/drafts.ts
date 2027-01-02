export interface PluginDraftMessage {
  role: "user" | "assistant";
  content: string;
}

export interface PluginDraft {
  id: string;
  name: string;
  messages: PluginDraftMessage[];
  waiting: boolean;
}

export const PROVISIONAL_PLUGIN_NAME = "new plugin";

export function nextPluginDraftId(drafts: Record<string, PluginDraft>): string {
  let index = 1;
  while (drafts[`plugin-${index}`]) index += 1;
  return `plugin-${index}`;
}
