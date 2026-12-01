// Images in messages: shrunk in the browser before sending (the plugin stores them as `data:` URLs).

/** Most images in one message (like `IMAGES_MAX` in the plugin). */
export const IMAGES_MAX = 6;
/** Longer side of the shrunk image. */
const SIDE_MAX = 1920;
/** Longest `data:` URL the plugin accepts (`DATA_MAX`). */
const DATA_MAX = 2_800_000;

const readAsDataUrl = (blob: Blob) =>
	new Promise<string>((resolve, reject) => {
		const reader = new FileReader();
		reader.onload = () => resolve(String(reader.result));
		reader.onerror = () => reject(reader.error);
		reader.readAsDataURL(blob);
	});

/**
 * Image as a `data:` URL. A small image in a supported format stays as it is (sharp
 * screenshots); a larger one is shrunk to at most 1920 px and converted to WebP, with lower quality
 * if over the limit. `null` = the file is not an image or does not fit.
 */
export async function shrink(file: Blob): Promise<string | null> {
	if (!file.type.startsWith('image/')) return null;
	const bitmap = await createImageBitmap(file).catch(() => null);
	if (!bitmap) return null;
	const kept = ['image/png', 'image/jpeg', 'image/webp', 'image/gif'].includes(file.type);
	if (kept && file.size < 700_000 && Math.max(bitmap.width, bitmap.height) <= SIDE_MAX) {
		bitmap.close();
		return readAsDataUrl(file);
	}
	const scale = Math.min(1, SIDE_MAX / Math.max(bitmap.width, bitmap.height));
	const canvas = document.createElement('canvas');
	canvas.width = Math.round(bitmap.width * scale);
	canvas.height = Math.round(bitmap.height * scale);
	canvas.getContext('2d')!.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
	bitmap.close();
	for (const quality of [0.85, 0.7, 0.5]) {
		const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/webp', quality));
		if (!blob) return null;
		const data = await readAsDataUrl(blob);
		if (data.length <= DATA_MAX) return data;
	}
	return null;
}
