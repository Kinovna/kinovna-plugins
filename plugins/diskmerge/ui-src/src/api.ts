// Calls to the plugin through the Kinovna bridge (types match the `diskmerge` plugin responses).

import type { Kinovna } from '@kinovna/plugin-ui';
import type { StorageRoot } from '@kinovna/plugin-ui/files';
import type { MediaInfo } from '@kinovna/plugin-ui/media';

export interface PartFile {
	file_id: string;
	rel_path: string;
	label: string | null;
	season: number | null;
	episode: number | null;
	/** Size on disk (found during the search; an older search does not have it). */
	size?: number | null;
}

/** Part of a title in one folder of one storage. */
export interface Part {
	root_id: string;
	folder: string;
	/** The folder belongs only to this title (it is merged whole); otherwise only its files are moved. */
	own_folder: boolean;
	files: PartFile[];
}

/** Title with files on several storages. */
export interface Group {
	key: string;
	kind: 'series' | 'movie';
	title: string;
	year: number | null;
	parts: Part[];
	/** Proposed target: the storage with the most files. */
	target: string;
	/** Episodes (versions) that are not on the target. */
	unique_elsewhere: number;
	/** Episodes that are on the target and elsewhere. */
	duplicates: number;
}

/** Leftover in the source: a file or folder with the same name is already in the target. */
export interface Leftover {
	root_id: string;
	path: string;
	dir: boolean;
}

export interface Job {
	id: number;
	key: string;
	title: string;
	target: string;
	/** `merge` = move to the target, `dedupe` = delete copies outside the target. */
	mode: 'merge' | 'dedupe';
	state: 'queued' | 'running' | 'done' | 'failed' | 'cancelled';
	current: string | null;
	moved: number;
	/** Deleted copies (cleanup). */
	deleted: number;
	skipped: Leftover[];
	errors: string[];
}

export interface ScanState {
	running: boolean;
	/** File sizes are being filled into an older search. */
	sizing: boolean;
	files: number;
	error: string | null;
	finished_at: string | null;
}

export interface MergeState {
	scan: ScanState;
	groups: Group[];
	jobs: Job[];
	ignored: string[];
}

/** File in a storage. */
export interface FileRef {
	root_id: string;
	path: string;
}

/** Admin note, optionally for a title (`item` = title key) and an episode. */
export interface Note {
	id: string;
	item: string | null;
	title: string | null;
	episode: string | null;
	text: string;
	done: boolean;
	created_at: string;
	updated_at: string;
}

/** New note (without `id`) or an edit of the text and status of an existing one. */
export interface NoteInput {
	id?: string;
	item?: string | null;
	title?: string | null;
	episode?: string | null;
	text: string;
	done?: boolean;
}

export function mergeApi(kinovna: Kinovna) {
	return {
		roots: () => kinovna.call<StorageRoot[]>('roots'),
		state: () => kinovna.call<MergeState>('state'),
		scan: () => kinovna.call<{ started: boolean }>('scan'),
		merge: (items: { key: string; target: string }[]) => kinovna.call<{ queued: number }>('merge', { items }),
		/** Deletes copies outside the target for titles that also lie entirely on the target (verifies sizes). */
		dedupe: (items: { key: string; target: string }[]) => kinovna.call<{ queued: number }>('dedupe', { items }),
		cancel: (id: number) => kinovna.call('cancel', { id }),
		/** File sizes in the same order (`null` = file is missing). */
		sizes: (files: FileRef[]) => kinovna.call<(number | null)[]>('sizes', { files }),
		/** Media analysis (tracks, languages, subtitles). */
		media: (root_id: string, path: string) => kinovna.call<MediaInfo>('media', { root_id, path }),
		/** Free space of the storages in bytes (`null` = unknown). */
		space: () => kinovna.call<Record<string, number | null>>('space'),
		/** Deletes a copy of an episode if it is the same size on disk as the kept `keep`. */
		deleteDuplicate: (key: string, file: FileRef, keep: FileRef) =>
			kinovna.call('delete_duplicate', { key, root_id: file.root_id, path: file.path, keep }),
		clearJobs: () => kinovna.call('clear_jobs'),
		/** Without `items`, all leftovers of the task. */
		deleteLeftovers: (job: number, items?: Leftover[]) => kinovna.call<{ deleted: number; errors: string[] }>('delete_leftovers', { job, items }),
		/** One file (version) of the title. */
		deleteFile: (key: string, root_id: string, path: string) => kinovna.call('delete_file', { key, root_id, path }),
		/** The title part's own folder with its contents. */
		deleteFolder: (key: string, root_id: string, folder: string) => kinovna.call('delete_folder', { key, root_id, folder }),
		/** Manual "done": the title disappears from the search result, files are unchanged. */
		dismiss: (key: string) => kinovna.call('dismiss', { key }),
		ignore: (key: string, ignored: boolean) => kinovna.call<{ ignored: string[] }>('ignore', { key, ignored }),
		notes: () => kinovna.call<Note[]>('notes'),
		/** Saves the note and returns the whole list. */
		saveNote: (note: NoteInput) => kinovna.call<Note[]>('note_save', note),
		deleteNote: (id: string) => kinovna.call<Note[]>('note_delete', { id })
	};
}

export type MergeApi = ReturnType<typeof mergeApi>;

/** Episode with its size (a single "episode" for a movie). */
const copy = (file: PartFile) => `${file.season ?? ''}/${file.episode ?? ''}/${file.size}`;

/**
 * A clear case: every file outside the target has the same episode on the target with exactly the same size
 * (just delete the copies; the plugin re-verifies the sizes before deleting).
 */
export function onlyCopies(group: Group, target: string): boolean {
	const kept = new Set(
		group.parts
			.filter((p) => p.root_id === target)
			.flatMap((p) => p.files.filter((f) => f.size).map(copy))
	);
	return (
		kept.size > 0 &&
		group.parts.every((p) => p.root_id === target || p.files.every((f) => !!f.size && kept.has(copy(f))))
	);
}


/** Proposed target: the storage with the most files, on a tie the one with more free space. */
export function suggestedTarget(group: Group, space: Record<string, number | null>): string {
	const counts = filesPerRoot(group);
	const most = Math.max(...counts.values());
	const tied = [...counts.keys()].filter((id) => counts.get(id) === most);
	if (tied.length < 2 || tied.some((id) => space[id] == null)) return group.target;
	return tied.reduce((best, id) => ((space[id] ?? 0) > (space[best] ?? 0) ? id : best));
}

/** How many files the title has on each storage. */
export function filesPerRoot(group: Group): Map<string, number> {
	const counts = new Map<string, number>();
	for (const part of group.parts) counts.set(part.root_id, (counts.get(part.root_id) ?? 0) + part.files.length);
	return counts;
}
