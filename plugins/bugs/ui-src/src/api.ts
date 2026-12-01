// Calls to the Bugs plugin through the Kinovna bridge (types match `plugins/bugs`).

import type { Kinovna } from '@kinovna/plugin-ui';

export type Platform = 'server' | 'web' | 'desktop' | 'android' | 'android_tv' | 'ios' | 'tvos' | 'tizen' | 'webos';
export type Kind = 'bug' | 'feature' | 'change';
export type Severity = 'critical' | 'high' | 'normal' | 'low';
export type Status = 'open' | 'in_progress' | 'fixed' | 'wont_fix';
export type BugEvent = 'created' | 'edited' | 'taken' | 'released' | 'status';

export const KINDS: Kind[] = ['bug', 'feature', 'change'];
export const SEVERITIES: Severity[] = ['critical', 'high', 'normal', 'low'];
export const STATUSES: Status[] = ['open', 'in_progress', 'fixed', 'wont_fix'];

export const isDone = (status: Status) => status === 'fixed' || status === 'wont_fix';

/** Bug status on one platform. */
export interface PlatformState {
	platform: Platform;
	status: Status;
	/** Fix version. */
	version: string | null;
	updated_at: string;
}

/** Bug data from the form (new and edit). */
export interface Fields {
	title: string;
	kind: Kind;
	severity: Severity;
	platforms: Platform[];
	found_in: string | null;
}

interface BugBase {
	id: number;
	title: string;
	kind: Kind;
	severity: Severity;
	platforms: PlatformState[];
	found_in: string | null;
	/** Overall status derived from the platforms. */
	status: Status;
	created_by: string;
	created_at: string;
	updated_at: string;
	assignee: string | null;
	affected: string[];
}

export interface Summary extends BugBase {
	/** Number of comments with text (without the description). */
	comments: number;
	description: string;
	/** Unread messages of the signed-in user. */
	unread: number;
}

export interface Comment {
	id: number;
	user_id: string;
	text: string;
	event: BugEvent | null;
	/** For a status change: platform (`undefined` = all unfinished), status and fix version. */
	platform?: Platform;
	status?: Status;
	version?: string;
	/** Reply to a comment (id). */
	reply_to?: number;
	/** Mentioned users. */
	mentions?: string[];
	/** Attached images (ids; data via `image`). */
	images?: string[];
	at: string;
	/** When the author edited the text. */
	edited_at?: string;
}

export interface Detail extends BugBase {
	comments: Comment[];
	/** The signed-in user gets notifications from the thread. */
	following: boolean;
	users: Record<string, string>;
}

export interface PlatformInfo {
	id: Platform;
	name: string;
}

export interface Config {
	user_id: string;
	manager: boolean;
	platforms: PlatformInfo[];
}

export interface StatusChange {
	/** `null` = all unfinished platforms. */
	platform: Platform | null;
	status: Status;
	version: string;
	text: string;
}

export function api(k: Kinovna) {
	const id = (bugId: number) => ({ id: bugId });
	return {
		list: () => k.call<{ bugs: Summary[]; users: Record<string, string> }>('list'),
		get: (bugId: number) => k.call<Detail>('get', id(bugId)),
		create: (fields: Fields, text: string, images: string[]) => k.call<{ id: number }>('create', { ...fields, text, images }),
		edit: (bugId: number, fields: Fields) => k.call<Detail>('edit', { id: bugId, ...fields }),
		status: (bugId: number, change: StatusChange) => k.call<Detail>('status', { id: bugId, ...change }),
		affect: (bugId: number, on: boolean) => k.call<Detail>('affect', { id: bugId, on }),
		comment: (bugId: number, text: string, replyTo: number | null, images: string[]) =>
			k.call<Detail>('comment', { id: bugId, text, reply_to: replyTo, images }),
		image: (imageId: string) => k.call<{ data: string }>('image', { image: imageId }),
		editComment: (bugId: number, commentId: number, text: string) => k.call<Detail>('edit_comment', { id: bugId, comment_id: commentId, text }),
		watch: (bugId: number, on: boolean) => k.call<Detail>('watch', { id: bugId, on }),
		deleteComment: (bugId: number, commentId: number) => k.call<Detail>('delete_comment', { id: bugId, comment_id: commentId }),
		take: (bugId: number) => k.call<Detail>('take', id(bugId)),
		release: (bugId: number) => k.call<Detail>('release', id(bugId)),
		remove: (bugId: number) => k.call<null>('delete', id(bugId))
	};
}

export type Api = ReturnType<typeof api>;
