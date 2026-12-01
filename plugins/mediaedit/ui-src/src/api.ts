// Plugin calls through the Kinovna bridge (types match the responses of the `mediaedit` plugin).

import type { Kinovna } from '@kinovna/plugin-ui';

export interface ToolsStatus {
	installed: boolean;
	version: string | null;
	source: 'system' | 'plugin' | null;
	missing: string[];
	/** The plugin can download and install MKVToolNix itself. */
	can_install: boolean;
	download_page: string;
}

export type TrackKind = 'video' | 'audio' | 'subtitles' | 'buttons' | string;

export interface Track {
	id: number;
	kind: TrackKind;
	codec: string;
	codec_id: string | null;
	/** ISO 639-2 (`cze`, `eng`, `und`). */
	language: string;
	name: string;
	default: boolean;
	forced: boolean;
	uid: number | null;
	details: string | null;
}

export interface Identity {
	container: string;
	matroska: boolean;
	tracks: Track[];
	attachments: number;
	chapters: boolean;
}

/** File next to the video that can be added as a track. */
export interface Sidecar {
	path: string;
	name: string;
	kind: 'subtitles' | 'audio';
	language: string;
	forced: boolean;
}

export interface Opened {
	name: string;
	path: string;
	size: number | null;
	writable: boolean;
	/** Title name, if the file belongs to the library. */
	library: string | null;
	identity: Identity | null;
	error: string | null;
	sidecars: Sidecar[];
	busy: boolean;
}

export interface TrackEdit {
	id: number;
	keep: boolean;
	name: string;
	language: string;
	default: boolean;
	forced: boolean;
}

export interface AddTrack {
	path: string;
	name: string;
	language: string;
	default: boolean;
	forced: boolean;
}

/** Position in the track order: a file track, or an added track (index in `add`). */
export type Slot = { track: number } | { add: number };

export interface Job {
	id: number;
	kind: 'apply' | 'extract' | 'install';
	root_id: string | null;
	path: string;
	state: 'running' | 'done' | 'failed' | 'cancelled';
	progress: number | null;
	message: string | null;
	error: string | null;
}

/** Plugin permission for file changes. */
export const EDIT = 'plugin.mediaedit.edit';

export function mediaApi(kinovna: Kinovna) {
	return {
		tools: () => kinovna.call<ToolsStatus>('tools'),
		installTools: () => kinovna.call<{ job: number }>('install_tools'),
		open: (root_id: string, path: string) => kinovna.call<Opened>('open', { root_id, path }),
		/** `job` = null: nothing to change. */
		apply: (request: { root_id: string; path: string; tracks: TrackEdit[]; add: AddTrack[]; order: Slot[]; keep_backup: boolean }) =>
			kinovna.call<{ job: number | null }>('apply', request),
		extract: (root_id: string, path: string, id: number) => kinovna.call<{ job: number }>('extract', { root_id, path, id }),
		jobs: () => kinovna.call<Job[]>('jobs'),
		cancel: (id: number) => kinovna.call<{ cancelled: boolean }>('cancel', { id })
	};
}

export type MediaApi = ReturnType<typeof mediaApi>;

export function parentOf(path: string): string {
	const i = path.lastIndexOf('/');
	return i < 0 ? '' : path.slice(0, i);
}

export function baseName(path: string): string {
	return path.slice(path.lastIndexOf('/') + 1);
}
