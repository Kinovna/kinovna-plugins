// Page-wide shared things for components (bridge, API, translations, user settings).

import type { Kinovna } from '@kinovna/plugin-ui';
import { getContext, setContext } from 'svelte';
import { api, type Api, type Config, type Target } from './api';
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
	/** Position in the media (`1:02:03`, `4:05`). */
	position(ms: number): string;
	/** Item title: `Series S01E02` for an episode, `Series` for a season. */
	heading(target: Target): string;
	/** Second line: kind, year and, for an episode/season, its title. */
	subheading(target: Target): string;
	/** Opens the item in Kinovna. */
	openItem(target: Target): void;
}

const KEY = Symbol('reports');

const pad = (n: number) => String(n).padStart(2, '0');

export function createPage(kinovna: Kinovna, config: Config): Page {
	const t = translator(kinovna.context.lang);
	const format = new Intl.DateTimeFormat(kinovna.context.lang, { dateStyle: 'medium', timeStyle: 'short' });
	const page: Page = {
		kinovna,
		api: api(kinovna),
		t,
		config,
		fail: (error) => kinovna.toast(errorText(t, error), 'error'),
		name: (users, id) => (id ? (users[id] ?? t('unknownUser')) : ''),
		date: (iso) => format.format(new Date(iso)),
		position(ms) {
			const total = Math.floor(ms / 1000);
			const [h, m, s] = [Math.floor(total / 3600), Math.floor(total / 60) % 60, total % 60];
			return h ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
		},
		heading(target) {
			if (!target.series_title) return target.title;
			if (target.kind === 'episode' && target.season !== null && target.episode !== null)
				return `${target.series_title} S${pad(target.season)}E${pad(target.episode)}`;
			return target.series_title;
		},
		subheading(target) {
			const parts: string[] = [t(`kind_${target.kind}`)];
			if (target.year) parts.push(String(target.year));
			if (target.series_title && target.title) parts.push(target.title);
			return parts.join(' · ');
		},
		openItem: (target) => kinovna.navigate(`/items/${target.item_id}`)
	};
	setContext(KEY, page);
	return page;
}

export function usePage(): Page {
	return getContext<Page>(KEY);
}
