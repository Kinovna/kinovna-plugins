// Calls to the SubTranslate plugin through the Kinovna bridge (types match `plugins/svsub`).

import type { Kinovna } from '@kinovna/plugin-ui';

export type Status = 'queued' | 'uploading' | 'translating' | 'done' | 'error';

export interface Job {
	id: number;
	user_id: string;
	item_id: string;
	title: string;
	source_path: string;
	output_path: string;
	provider: string;
	target_lang: string;
	source_lang: string | null;
	status: Status;
	progress: number;
	cue_count: number | null;
	translated_count: number | null;
	remote_id: string | null;
	/** The translation is kept in the plugin (subtitle search of the version), not next to the video. */
	stored: boolean;
	created_at: string;
	updated_at: string;
	finished_at: string | null;
	/** Note in the user's language. */
	message: string | null;
	/** Owner's name (only for managers). */
	user: string | null;
}

export interface Config {
	user_id: string;
	manager: boolean;
	has_token: boolean;
}

export function api(k: Kinovna) {
	return {
		config: () => k.call<Config>('config'),
		list: () => k.call<Job[]>('list'),
		retry: (id: number) => k.call<null>('retry', { id }),
		remove: (id: number, remote: boolean) => k.call<null>('delete', { id, remote })
	};
}

export type Api = ReturnType<typeof api>;
