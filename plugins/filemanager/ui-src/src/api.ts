// Calls to the plugin through the Kinovna bridge (types match `host.files.*` on the server).

import type { Kinovna } from '@kinovna/plugin-ui';

export interface StorageRoot {
	id: string;
	name: string;
	writable: boolean;
	/** Storage folder on the server (`/data/media`). */
	path: string;
}

export interface LibraryLink {
	item_id: string;
	file_id: string;
	title: string;
}

export interface FileEntry {
	name: string;
	/** Relative path in the root (`a/b`). */
	path: string;
	dir: boolean;
	size: number | null;
	modified: string | null;
	library: LibraryLink | null;
}

/** Result of a search in subfolders (limited by the number of hits, folders and time). */
export interface SearchResult {
	entries: FileEntry[];
	truncated: boolean;
}

/** Start of a file (base64), `truncated` = the file is larger than the limit. */
export interface FileContent {
	size: number;
	data_base64: string;
	truncated: boolean;
}

import type { MediaInfo } from '@kinovna/plugin-ui/media';
export type { ExternalTrackFile, MediaInfo, MediaStream } from '@kinovna/plugin-ui/media';

export interface FileTarget {
	root_id: string;
	path: string;
}

export interface Operation {
	id: number;
	kind: 'move' | 'copy' | 'extract';
	from: FileTarget;
	to: FileTarget;
	/** `queued` = waits for a free slot (only a few run at once). */
	state: 'queued' | 'running' | 'done' | 'failed';
	/** 0–1 (copy), `null` for a move. */
	progress: number | null;
	error: string | null;
}

/** Result of a bulk operation: done right away, background moves and errors. */
export interface ManyResult {
	done: string[];
	operations: number[];
	failed: { path: string; error: string }[];
}

/** Release-style name suggestion from metadata (the video and files next to it). */
export interface ReleasePlan {
	name: string;
	/** Title in the library, or recognized from the file name (`library` = false). */
	title: string;
	library: boolean;
	sidecars: { path: string; name: string }[];
}

/** Name templates for renaming by metadata. */
export interface Naming {
	movie: string;
	episode: string;
	separator: 'dot' | 'space';
	/** Without diacritics. */
	ascii: boolean;
}

/** Saved templates, presets and tokens for the help. */
export interface NamingSettings {
	naming: Naming;
	presets: { id: string; naming: Naming }[];
	tokens: string[];
}

/** File to upload: relative path (with subfolders for a folder) from the target folder. */
export interface UploadItem {
	file: File;
	path: string;
}

/** Plugin permission for changing files. */
export const WRITE = 'plugin.filemanager.write';

/** Kinovna permission to add titles (the add wizard). */
export const LIBRARY_ADD = 'library.add';
/** Removing versions from the library: deleting a file the library uses. */
export const LIBRARY_DELETE = 'library.delete';

/** Media editor plugin (video tracks): page permission and the editor URL with a file. */
export const MEDIA_EDIT = 'plugin.mediaedit.use';

export function mediaEditHref(root_id: string, path: string): string {
	return `/plugins/mediaedit/edit?${new URLSearchParams({ root: root_id, path })}`;
}

/** 7-Zip for extracting archives. */
export interface ExtractorStatus {
	/** Program found; `null` = archives cannot be extracted. */
	found: string | null;
	/** The plugin can download it itself (Linux). */
	can_install: boolean;
	download_page: string;
}

/** Archives that 7-Zip extracts (multi-part only from the first part). */
const ARCHIVE = /\.(zip|rar|7z|tar|tgz|tar\.gz|tar\.xz|tar\.bz2|001)$/i;
const LATER_PART = /\.part0*(?:[2-9]|[1-9]\d+)\.rar$/i;

export function isArchive(name: string): boolean {
	return ARCHIVE.test(name) && !LATER_PART.test(name);
}

export function filesApi(kinovna: Kinovna) {
	return {
		roots: () => kinovna.call<StorageRoot[]>('roots'),
		list: (root_id: string, path: string) => kinovna.call<FileEntry[]>('list', { root_id, path }),
		stat: (root_id: string, path: string) => kinovna.call<FileEntry>('stat', { root_id, path }),
		mkdir: (root_id: string, path: string) => kinovna.call<FileEntry>('mkdir', { root_id, path }),
		/** Within a root immediately (`entry`), between roots in the background (`operation`). */
		move: (from: FileTarget, to: FileTarget) =>
			kinovna.call<{ entry?: FileEntry; operation?: number }>('move', { from, to }),
		/** Deleting selected items (folders with their contents). */
		removeMany: (root_id: string, paths: string[]) => kinovna.call<ManyResult>('delete_many', { root_id, paths }),
		/** Moving selected items into a folder (between roots in the background). */
		moveMany: (root_id: string, paths: string[], to: FileTarget) => kinovna.call<ManyResult>('move_many', { root_id, paths, to }),
		/** Copying selected items into a folder (always in the background); an existing name gets `suffix`. */
		copyMany: (root_id: string, paths: string[], to: FileTarget, suffix: string) =>
			kinovna.call<ManyResult>('copy_many', { root_id, paths, to, suffix }),
		/** Upload into folder `dir`: runs in Kinovna, results are reported via `kinovna.onUpload`. */
		upload: (root_id: string, dir: string, items: UploadItem[]) =>
			kinovna.upload(
				'upload',
				items.map(({ file, path }) => ({ file, params: { root_id, path: joinPath(dir, path) } }))
			),
		/** Signed link to download a file (the browser saves it). */
		downloadLink: (root_id: string, path: string) => kinovna.call<{ url: string }>('download', { root_id, path }),
		remove: (root_id: string, path: string, recursive: boolean) => kinovna.call<null>('delete', { root_id, path, recursive }),
		search: (root_id: string, path: string, query: string) => kinovna.call<SearchResult>('search', { root_id, path, query }),
		operations: () => kinovna.call<Operation[]>('operations'),
		extractor: () => kinovna.call<ExtractorStatus>('extractor'),
		installExtractor: () => kinovna.call<ExtractorStatus>('install_extractor'),
		/** Background extraction: into a new folder named after the archive, or directly next to it. */
		extractMany: (root_id: string, paths: string[], into_folder: boolean, password: string) =>
			kinovna.call<ManyResult>('extract_many', { root_id, paths, into_folder, password }),
		read: (root_id: string, path: string, max_bytes: number) => kinovna.call<FileContent>('read', { root_id, path, max_bytes }),
		/** Saves text (in UTF-8) to a file in writable storage. */
		write: (root_id: string, path: string, text: string) => kinovna.call<FileEntry>('write', { root_id, path, text }),
		media: (root_id: string, path: string) => kinovna.call<MediaInfo>('media', { root_id, path }),
		/** Name suggestion from the title's metadata and the file's tracks. */
		releaseName: (root_id: string, path: string) => kinovna.call<ReleasePlan>('release_name', { root_id, path }),
		/** Renaming a video (and the subtitles and audio next to it) to the given name. */
		releaseRename: (root_id: string, path: string, name: string) => kinovna.call<ManyResult>('release_rename', { root_id, path, name }),
		naming: () => kinovna.call<NamingSettings>('naming'),
		/** Sample movie and episode by the (unsaved) templates. */
		namingPreview: (naming: Naming) => kinovna.call<string[]>('naming_preview', { naming }),
		saveNaming: (naming: Naming) => kinovna.call<NamingSettings>('save_naming', { naming })
	};
}

export type FilesApi = ReturnType<typeof filesApi>;

/** `\\a\\b\\`, `/a/b/` i `a/b` → `a/b`. */
export function normalizePath(raw: string): string {
	return raw
		.trim()
		.replaceAll('\\', '/')
		.split('/')
		.filter((part) => part && part !== '.')
		.join('/');
}

/**
 * Full server path (`/data/media/Movies/x.mkv`, `D:\\Media\\x.mkv`) as a storage
 * and a path in it (the longest matching storage folder); otherwise `null`.
 */
export function rootOfPath(raw: string, roots: StorageRoot[]): { root: StorageRoot; path: string } | null {
	const unix = raw.trim().replaceAll('\\', '/');
	const fold = (s: string) => (/^[a-z]:\//i.test(s) ? s.toLowerCase() : s);
	let best: { root: StorageRoot; path: string; length: number } | null = null;
	for (const root of roots) {
		const base = root.path.replaceAll('\\', '/').replace(/\/+$/, '');
		if (!base) continue;
		const inside = fold(unix) === fold(base) || fold(unix).startsWith(`${fold(base)}/`);
		if (inside && (!best || base.length > best.length)) {
			best = { root, path: normalizePath(unix.slice(base.length)), length: base.length };
		}
	}
	return best && { root: best.root, path: best.path };
}

/** Parent folder (`a/b/c` → `a/b`, `a` → ``). */
export function parentOf(path: string): string {
	const i = path.lastIndexOf('/');
	return i < 0 ? '' : path.slice(0, i);
}

export function joinPath(dir: string, name: string): string {
	return dir ? `${dir}/${name}` : name;
}

/** File name from a path. */
export function baseName(path: string): string {
	return path.slice(path.lastIndexOf('/') + 1);
}
