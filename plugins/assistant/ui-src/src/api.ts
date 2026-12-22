// Calls to the Assistant plugin through the Kinovna bridge (types match `plugins/assistant`).

import type { Kinovna } from '@kinovna/plugin-ui';

export interface Status {
	configured: boolean;
	provider: 'anthropic' | 'deepseek' | 'gemini' | 'openai';
	model: string;
	/** The user may read server state (logs, tasks…). */
	operator: boolean;
	admin: boolean;
	max_message: number;
}

export interface Summary {
	id: string;
	title: string;
	updated_at: string;
}

export type Item =
	| { kind: 'user' | 'assistant' | 'note' | 'error'; turn: number; text: string }
	| { kind: 'tool'; turn: number; name: string; input: Record<string, unknown>; output: string | null; is_error: boolean };

export type ActionStatus = 'pending' | 'running' | 'done' | 'partial' | 'failed' | 'dismissed';

export interface Action {
	id: string;
	op: string;
	target: string;
	label: string;
	reason: string;
	status: ActionStatus;
	result: string | null;
	turn: number;
	/** Requests of an `api` action, run in order after confirmation. */
	requests?: { method: string; path: string; body?: unknown }[];
	/** Results of the requests so far, in the same order. */
	results?: { ok: boolean; error?: string }[];
	/** Things the action deletes, counted by the server. */
	deletes?: number;
}

export interface Conversation {
	id: string;
	title: string;
	running: boolean;
	items: Item[];
	actions: Action[];
}

export function api(k: Kinovna) {
	return {
		status: () => k.call<Status>('status'),
		conversations: () => k.call<Summary[]>('conversations'),
		conversation: (id: string) => k.call<Conversation>('conversation', { id }),
		send: (id: string | null, text: string) => k.call<{ id: string }>('send', { id, text }),
		stop: (id: string) => k.call<{ stopped: boolean }>('stop', { id }),
		remove: (id: string) => k.call<null>('delete', { id }),
		resolve: (id: string, action: string, confirm: boolean) => k.call<Action>('resolve', { id, action, confirm })
	};
}

export type Api = ReturnType<typeof api>;
