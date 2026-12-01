// Page-wide shared things for components (bridge, API, translations, user settings).

import type { Kinovna } from '@kinovna/plugin-ui';
import { getContext, setContext } from 'svelte';
import { api, type Api, type Config } from './api';
import { errorText, translator, type Translate } from './texts';

export interface Page {
	kinovna: Kinovna;
	api: Api;
	t: Translate;
	config: Config;
	lang: string;
	/** Message for a failed call (translated code). */
	fail(error: unknown): void;
	/** Poster as a `data:` URL; the same path is fetched only once. */
	poster(path: string): Promise<string>;
	/** User name by ID. */
	name(users: Record<string, string>, id: string | null): string;
	/** Date and time in the user's language. */
	date(iso: string): string;
}

const KEY = Symbol('requests');

export function createPage(kinovna: Kinovna, config: Config): Page {
	const t = translator(kinovna.context.lang);
	const client = api(kinovna);
	const posters = new Map<string, Promise<string>>();
	const format = new Intl.DateTimeFormat(kinovna.context.lang, { dateStyle: 'medium', timeStyle: 'short' });
	const page: Page = {
		kinovna,
		api: client,
		t,
		config,
		lang: kinovna.context.lang,
		fail: (error) => kinovna.toast(errorText(t, error), 'error'),
		poster(path) {
			let url = posters.get(path);
			if (!url) {
				url = client.poster(path).then((r) => r.url);
				// a failure is retried next time
				url.catch(() => posters.delete(path));
				posters.set(path, url);
			}
			return url;
		},
		name: (users, id) => (id ? (users[id] ?? t('unknownUser')) : ''),
		date: (iso) => format.format(new Date(iso))
	};
	setContext(KEY, page);
	return page;
}

export function usePage(): Page {
	return getContext<Page>(KEY);
}
