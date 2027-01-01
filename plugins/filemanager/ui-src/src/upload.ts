// Files to upload from a picker (files and a folder) and from a drop (including whole folders with subfolders).

import type { UploadItem } from './api';

/** From `<input type="file">`: when a folder is picked, the file carries the path `folder/sub/file`. */
export function fromInput(files: FileList | null): UploadItem[] {
	return [...(files ?? [])].map((file) => ({ file, path: file.webkitRelativePath || file.name }));
}

function readEntries(reader: FileSystemDirectoryReader): Promise<FileSystemEntry[]> {
	return new Promise((resolve, reject) => reader.readEntries(resolve, reject));
}

/** All files of an entry (a folder is walked in depth). */
async function walk(entry: FileSystemEntry, prefix: string, out: UploadItem[]) {
	const path = prefix ? `${prefix}/${entry.name}` : entry.name;
	if (entry.isFile) {
		const file = await new Promise<File>((resolve, reject) => (entry as FileSystemFileEntry).file(resolve, reject));
		out.push({ file, path });
	} else if (entry.isDirectory) {
		const reader = (entry as FileSystemDirectoryEntry).createReader();
		// the browser returns entries in batches until it returns an empty one
		for (let batch = await readEntries(reader); batch.length > 0; batch = await readEntries(reader)) {
			for (const child of batch) await walk(child, path, out);
		}
	}
}

/** From a drop: files and folders. */
export async function fromDrop(data: DataTransfer | null): Promise<UploadItem[]> {
	if (!data) return [];
	// entries must be taken right away, the browser empties them after the first `await`
	const entries = [...data.items].map((item) => item.webkitGetAsEntry()).filter((e): e is FileSystemEntry => e !== null);
	if (entries.length === 0) return fromInput(data.files);
	const out: UploadItem[] = [];
	for (const entry of entries) await walk(entry, '', out);
	return out;
}

/** Items by their top-level folder (or file) name. */
export function groupByTop(items: UploadItem[]): Map<string, UploadItem[]> {
	const groups = new Map<string, UploadItem[]>();
	for (const item of items) {
		const name = item.path.split('/', 1)[0];
		const group = groups.get(name);
		if (group) group.push(item);
		else groups.set(name, [item]);
	}
	return groups;
}

/** Drops the picked parent folder from the paths, so its children become top-level. */
export function stripTop(items: UploadItem[]): UploadItem[] {
	return items.map(({ file, path }) => ({ file, path: path.slice(path.indexOf('/') + 1) }));
}

/** Are files being dragged (not text or a link)? */
export function hasFiles(event: DragEvent): boolean {
	return event.dataTransfer?.types.includes('Files') ?? false;
}
