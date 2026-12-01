// File preview: kind by extension, content decoding and media info formatting.

export type PreviewKind = 'text' | 'image' | 'media' | 'none';

const TEXT =
	/\.(txt|nfo|srt|ass|ssa|vtt|sub|idx|smi|log|md|json|xml|ya?ml|ini|conf|cfg|csv|tsv|m3u8?|toml|sh|ps1|bat|cmd|js|ts|css|html?|cue|edl|properties|env)$/i;
const IMAGES: Record<string, string> = {
	jpg: 'image/jpeg',
	jpeg: 'image/jpeg',
	png: 'image/png',
	gif: 'image/gif',
	webp: 'image/webp',
	bmp: 'image/bmp',
	avif: 'image/avif',
	svg: 'image/svg+xml',
	ico: 'image/x-icon'
};
/** Videos (also in the file list). */
export const VIDEO = /\.(mkv|mp4|m4v|avi|mov|ts|m2ts|mts|webm|wmv|mpe?g|vob|flv|ogv|3gp)$/i;
const AUDIO = /\.(mp3|flac|m4a|aac|ac3|eac3|dts|thd|wav|ogg|opus|wma|mka)$/i;

/** Load limits for the preview. */
export const TEXT_MAX_BYTES = 2 * 1024 * 1024;
export const IMAGE_MAX_BYTES = 20 * 1024 * 1024;

function extension(name: string): string {
	const i = name.lastIndexOf('.');
	return i < 0 ? '' : name.slice(i + 1).toLowerCase();
}

export function previewKind(name: string): PreviewKind {
	if (IMAGES[extension(name)]) return 'image';
	if (VIDEO.test(name) || AUDIO.test(name)) return 'media';
	if (TEXT.test(name)) return 'text';
	return 'none';
}

export function imageMime(name: string): string {
	return IMAGES[extension(name)] ?? 'application/octet-stream';
}

export function decodeBase64(data: string): Uint8Array {
	const binary = atob(data);
	const bytes = new Uint8Array(binary.length);
	for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
	return bytes;
}

/** File text: UTF-8, otherwise Windows-1250 (Czech and Slovak subtitles); `null` = binary file. */
export function decodeText(bytes: Uint8Array): { text: string; encoding: string } | null {
	if (bytes.subarray(0, 8192).includes(0)) return null;
	try {
		const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
		return { text: text.replace(/^﻿/, ''), encoding: 'UTF-8' };
	} catch {
		return { text: new TextDecoder('windows-1250').decode(bytes), encoding: 'Windows-1250' };
	}
}

export { formatSize } from '@kinovna/plugin-ui/format';

export { channelsLabel, formatBitrate, formatDuration, languageName } from '@kinovna/plugin-ui/media';
