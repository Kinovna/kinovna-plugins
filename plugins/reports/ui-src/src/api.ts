// Calls to the Reports plugin through the Kinovna bridge (types match `plugins/reports`).

import type { Kinovna } from '@kinovna/plugin-ui';

export type Kind = 'movie' | 'series' | 'season' | 'episode';
export type Category = 'video' | 'audio' | 'subtitles' | 'playback' | 'stream' | 'metadata' | 'other';
export type Status = 'open' | 'in_progress' | 'resolved' | 'dismissed';
export type ReportEvent = 'created' | 'taken' | 'released' | 'resolved' | 'dismissed' | 'reopened' | 'file_added' | 'removed';

/** Reported library item (data from the time of reporting). */
export interface Target {
	item_id: string;
	kind: Kind;
	title: string;
	year: number | null;
	series_id: string | null;
	series_title: string | null;
	season: number | null;
	episode: number | null;
}

/** What the reporter last played: the file (version) and where they stopped. */
export interface Stream {
	user_id: string;
	file_id: string;
	/** Version label (`4K HDR`, `1080p`…). */
	label: string | null;
	file_name: string | null;
	position_ms: number | null;
	played_at: string;
}

interface ReportBase extends Target {
	id: number;
	category: Category;
	status: Status;
	created_by: string;
	created_at: string;
	updated_at: string;
	assignee: string | null;
	affected: string[];
}

export interface Summary extends ReportBase {
	/** Number of comments with text (without the description at reporting). */
	comments: number;
	/** Description at reporting. */
	description: string;
}

export interface Comment {
	id: number;
	/** `null` = a change by the plugin (library event). */
	user_id: string | null;
	text: string;
	event: ReportEvent | null;
	at: string;
}

export interface Detail extends ReportBase {
	comments: Comment[];
	streams: Stream[];
	/** The item is still in the library. */
	exists: boolean;
	users: Record<string, string>;
}

export interface Config {
	user_id: string;
	manager: boolean;
}

export function api(k: Kinovna) {
	const id = (reportId: number) => ({ id: reportId });
	return {
		list: () => k.call<{ reports: Summary[]; users: Record<string, string> }>('list'),
		get: (reportId: number) => k.call<Detail>('get', id(reportId)),
		affect: (reportId: number, on: boolean) => k.call<Detail>('affect', { id: reportId, on }),
		comment: (reportId: number, text: string) => k.call<Detail>('comment', { id: reportId, text }),
		deleteComment: (reportId: number, commentId: number) =>
			k.call<Detail>('delete_comment', { id: reportId, comment_id: commentId }),
		take: (reportId: number) => k.call<Detail>('take', id(reportId)),
		release: (reportId: number) => k.call<Detail>('release', id(reportId)),
		close: (reportId: number, resolved: boolean, text: string) =>
			k.call<Detail>('close', { id: reportId, resolved, text }),
		reopen: (reportId: number) => k.call<Detail>('reopen', id(reportId)),
		remove: (reportId: number) => k.call<null>('delete', id(reportId))
	};
}

export type Api = ReturnType<typeof api>;
