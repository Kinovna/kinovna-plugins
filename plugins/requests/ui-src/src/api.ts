// Calls to the Requests plugin through the Kinovna bridge (types match `plugins/requests`).

import type { Kinovna } from '@kinovna/plugin-ui';

export type Kind = 'movie' | 'series';
export type Status = 'open' | 'in_progress' | 'done' | 'rejected';
export type RequestEvent = 'created' | 'taken' | 'released' | 'done' | 'rejected' | 'reopened' | 'available';

export interface Title {
	kind: Kind;
	tmdb_id: number;
	title: string;
	original_title: string | null;
	year: number | null;
	/** Poster path on TMDB, the image is supplied by the plugin (`poster`). */
	poster: string | null;
	overview: string | null;
}

export interface Found extends Title {
	in_library: string | null;
	request: { id: number; status: Status } | null;
}

interface RequestBase extends Title {
	id: number;
	status: Status;
	created_by: string;
	created_at: string;
	updated_at: string;
	assignee: string | null;
	voters: string[];
	in_library: string | null;
}

export interface Summary extends RequestBase {
	/** Number of comments with text. */
	comments: number;
}

export interface Comment {
	id: number;
	/** `null` = a change by the plugin (the title was added to the library). */
	user_id: string | null;
	text: string;
	event: RequestEvent | null;
	at: string;
}

export interface Detail extends RequestBase {
	comments: Comment[];
	users: Record<string, string>;
}

export interface Config {
	user_id: string;
	manager: boolean;
	/** TMDB search is configured. */
	search: boolean;
}

export function api(k: Kinovna) {
	const id = (requestId: number) => ({ id: requestId });
	return {
		config: () => k.call<Config>('config'),
		list: () => k.call<{ requests: Summary[]; users: Record<string, string> }>('list'),
		get: (requestId: number) => k.call<Detail>('get', id(requestId)),
		search: (query: string) => k.call<Found[]>('search', { query }),
		create: (title: Title, note: string) => k.call<{ id: number; joined: boolean }>('create', { title, note }),
		vote: (requestId: number, on: boolean) => k.call<Detail>('vote', { id: requestId, on }),
		comment: (requestId: number, text: string) => k.call<Detail>('comment', { id: requestId, text }),
		deleteComment: (requestId: number, commentId: number) =>
			k.call<Detail>('delete_comment', { id: requestId, comment_id: commentId }),
		take: (requestId: number) => k.call<Detail>('take', id(requestId)),
		release: (requestId: number) => k.call<Detail>('release', id(requestId)),
		close: (requestId: number, done: boolean, text: string) => k.call<Detail>('close', { id: requestId, done, text }),
		reopen: (requestId: number) => k.call<Detail>('reopen', id(requestId)),
		remove: (requestId: number) => k.call<null>('delete', id(requestId)),
		poster: (path: string) => k.call<{ url: string }>('poster', { path })
	};
}

export type Api = ReturnType<typeof api>;
