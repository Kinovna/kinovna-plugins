<script lang="ts">
	import type { Kinovna } from '@kinovna/plugin-ui';
	import { FileQuestion, LoaderCircle, Lock, Save } from '@lucide/svelte';
	import type { FileEntry, FilesApi, MediaInfo } from '../api';
	import {
		IMAGE_MAX_BYTES,
		TEXT_MAX_BYTES,
		decodeBase64,
		decodeText,
		formatSize,
		imageMime,
		previewKind
	} from '../preview';
	import type { Translate } from '../texts';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import MediaDetails from '@kinovna/plugin-ui/MediaDetails.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';

	/** File preview: text (editor, saving in writable storage), image, media analysis. */
	let {
		kinovna,
		api,
		t,
		rootId,
		entry,
		editable,
		open = $bindable(false),
		onsaved
	}: {
		kinovna: Kinovna;
		api: FilesApi;
		t: Translate;
		rootId: string;
		entry: FileEntry;
		/** The user may change files and the storage is writable. */
		editable: boolean;
		open?: boolean;
		onsaved: () => void;
	} = $props();

	let lang = $derived(kinovna.context.lang);
	let kind = $derived(previewKind(entry.name));

	let loading = $state(true);
	let error = $state<string | null>(null);
	let image = $state<string | null>(null);
	let media = $state.raw<MediaInfo | null>(null);
	let text = $state('');
	let original = $state('');
	let encoding = $state('UTF-8');
	let truncated = $state(false);
	let binary = $state(false);
	let saving = $state(false);

	let dirty = $derived(text !== original);
	/** Why the text cannot be saved (`null` = it can). */
	let lockReason = $derived(
		!editable
			? t('readOnlyFile')
			: entry.library
				? t('libraryReadOnly')
				: truncated
					? t('truncated', { size: formatSize(TEXT_MAX_BYTES, lang), total: formatSize(entry.size, lang) })
					: null
	);
	let lineCount = $derived(text ? text.split('\n').length : 0);

	/** Loads the content on open (the component is created for each file separately). */
	function load(_node: HTMLElement) {
		void (async () => {
			try {
				if (kind === 'media') {
					media = await api.media(rootId, entry.path);
				} else if (kind === 'image') {
					if ((entry.size ?? 0) > IMAGE_MAX_BYTES) {
						error = t('imageTooLarge', { size: formatSize(IMAGE_MAX_BYTES, lang) });
					} else {
						const content = await api.read(rootId, entry.path, IMAGE_MAX_BYTES);
						image = `data:${imageMime(entry.name)};base64,${content.data_base64}`;
					}
				} else if (kind === 'text') {
					const content = await api.read(rootId, entry.path, TEXT_MAX_BYTES);
					const decoded = decodeText(decodeBase64(content.data_base64));
					if (decoded) {
						text = original = decoded.text;
						encoding = decoded.encoding;
						truncated = content.truncated;
					} else {
						binary = true;
					}
				}
			} catch (e) {
				error = e instanceof Error ? e.message : String(e);
			} finally {
				loading = false;
			}
		})();
	}

	async function save() {
		saving = true;
		try {
			await api.write(rootId, entry.path, text);
			original = text;
			encoding = 'UTF-8';
			kinovna.toast(t('saved', { name: entry.name }), 'success');
			onsaved();
		} catch (e) {
			kinovna.toast(e instanceof Error ? e.message : String(e), 'error');
		} finally {
			saving = false;
		}
	}

	async function close() {
		if (dirty) {
			const discard = await kinovna.confirm({
				title: t('unsavedTitle'),
				message: t('unsavedMessage', { name: entry.name }),
				confirm: t('discard'),
				danger: true
			});
			if (!discard) return;
		}
		open = false;
	}

	/** Ctrl+S in the editor saves. */
	function shortcuts(event: KeyboardEvent) {
		if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
			event.preventDefault();
			if (dirty && !lockReason && !saving) void save();
		}
	}
</script>

{#snippet message(textMessage: string)}
	<div class="flex h-full flex-col items-center justify-center gap-3 py-16 text-center text-muted">
		<FileQuestion size={36} class="text-faint" />
		<p>{textMessage}</p>
	</div>
{/snippet}

<Modal title={entry.name} closeLabel={t('close')} size="xl" bind:open onrequestclose={close}>
	<div class="h-full" {@attach load}>
		{#if loading}
			<div class="flex h-full items-center justify-center gap-2 py-16 text-sm text-muted">
				<LoaderCircle size={18} class="animate-spin text-accent" />{kind === 'media' ? t('analyzing') : t('loading')}
			</div>
		{:else if error}
			{@render message(error)}
		{:else if kind === 'media' && media}
			<MediaDetails info={media} size={entry.size} {lang} />
		{:else if kind === 'image' && image}
			<div class="flex h-full items-center justify-center rounded-xl bg-[repeating-conic-gradient(var(--color-surface-2)_0_25%,transparent_0_50%)] bg-[length:20px_20px] p-2">
				<img src={image} alt={entry.name} class="max-h-full max-w-full object-contain" />
			</div>
		{:else if kind === 'text' && !binary}
			<div class="flex h-full flex-col gap-2">
				{#if lockReason || encoding !== 'UTF-8'}
					<p class="flex items-center gap-2 rounded-lg bg-surface-2 px-3 py-2 text-xs text-muted">
						{#if lockReason}<Lock size={14} class="shrink-0" />{lockReason}{:else}{t('encodingNote', { encoding })}{/if}
					</p>
				{/if}
				<textarea
					bind:value={text}
					readonly={Boolean(lockReason)}
					spellcheck="false"
					onkeydown={shortcuts}
					aria-label={entry.name}
					class="min-h-0 w-full flex-1 resize-none rounded-xl border border-line bg-bg p-3 font-mono text-[13px] leading-relaxed text-text outline-none focus:border-accent"
				></textarea>
			</div>
		{:else}
			{@render message(binary ? t('binaryFile') : t('noPreview'))}
		{/if}
	</div>

	{#snippet actions()}
		{#if kind === 'text' && !binary && !loading && !error}
			<span class="mr-auto text-xs text-faint">{t('lines', { count: String(lineCount) })} · {encoding}</span>
		{/if}
		<Button variant="ghost" onclick={close}>{t('close')}</Button>
		{#if kind === 'text' && !binary && !lockReason && !loading && !error}
			<Button variant="primary" disabled={!dirty || saving} onclick={save}><Save size={16} />{t('save')}</Button>
		{/if}
	{/snippet}
</Modal>
