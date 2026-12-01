// Page-wide shared things for components (bridge, API, translations, user settings).

import type { Kinovna } from '@kinovna/plugin-ui';
import { getContext, setContext } from 'svelte';
import { api, type Api, type Config, type Kind, type Platform, type Status } from './api';
import { errorText, translator, type Translate } from './texts';

export interface Page {
	kinovna: Kinovna;
	api: Api;
	t: Translate;
	config: Config;
	/** Message for a failed call (translated code). */
	fail(error: unknown): void;
	/** User name by ID. */
	name(users: Record<string, string>, id: string | null): string;
	/** Date and time in the user's language. */
	date(iso: string): string;
	/** Platform name (from the plugin). */
	platform(id: Platform): string;
	/** Status name: for features and changes "In progress / Done / Won't be done". */
	status(status: Status, kind: Kind): string;
	/** "Fixed / done in version …" by kind. */
	doneIn(version: string, kind: Kind): string;
	/** Message image as a `data:` URL (loaded once and kept in memory). */
	image(id: string): Promise<string>;
}

const KEY = Symbol('bugs');

export function createPage(kinovna: Kinovna, config: Config): Page {
	const t = translator(kinovna.context.lang);
	const format = new Intl.DateTimeFormat(kinovna.context.lang, { dateStyle: 'medium', timeStyle: 'short' });
	const names = new Map(config.platforms.map((p) => [p.id, p.name]));
	const images = new Map<string, Promise<string>>();
	const page: Page = {
		kinovna,
		api: api(kinovna),
		t,
		config,
		fail: (error) => kinovna.toast(errorText(t, error), 'error'),
		name: (users, id) => (id ? (users[id] ?? t('unknownUser')) : ''),
		date: (iso) => format.format(new Date(iso)),
		platform: (id) => names.get(id) ?? id,
		status: (status, kind) => (kind === 'bug' || status === 'open' ? t(`status_${status}`) : t(`task_${status}`)),
		doneIn: (version, kind) => t(kind === 'bug' ? 'fixedIn' : 'taskDoneIn', { version }),
		image(id) {
			let data = images.get(id);
			if (!data) {
				data = page.api.image(id).then((r) => r.data);
				// a failure is not remembered, it is retried next time
				data.catch(() => images.delete(id));
				images.set(id, data);
			}
			return data;
		}
	};
	setContext(KEY, page);
	return page;
}

export function usePage(): Page {
	return getContext<Page>(KEY);
}
