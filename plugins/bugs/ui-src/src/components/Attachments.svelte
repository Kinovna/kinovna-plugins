<script lang="ts">
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { ImageOff } from '@lucide/svelte';
	import { usePage } from '../context';
	import ImageThumb from './ImageThumb.svelte';

	/** Message images: thumbnails (loaded only when displayed), click for the full image. */
	let { ids }: { ids: string[] } = $props();

	const page = usePage();
	const { t } = page;

	/** Enlarged image. */
	let shown = $state<string | null>(null);
</script>

<div class="flex flex-wrap gap-2">
	{#each ids as id (id)}
		{#await page.image(id)}
			<div class="size-20 animate-pulse rounded-lg bg-surface-3"></div>
		{:then src}
			<ImageThumb {src} onopen={() => (shown = src)} />
		{:catch}
			<div class="flex size-20 items-center justify-center rounded-lg bg-surface-3 text-faint" title={t('imageError')}><ImageOff size={20} /></div>
		{/await}
	{/each}
</div>

{#if shown}
	<Modal title={t('imageAlt')} open closeLabel={t('close')} size="xl" onrequestclose={() => (shown = null)}>
		<img src={shown} alt={t('imageAlt')} class="mx-auto max-h-[75vh] max-w-full rounded-lg object-contain" />
	</Modal>
{/if}
