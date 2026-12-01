<script lang="ts">
	import type { MediaInfo } from '@kinovna/plugin-ui/media';
	import MediaDetails from '@kinovna/plugin-ui/MediaDetails.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { LoaderCircle } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import type { Translate } from '../texts';

	/** Media analysis of one file (loaded only after opening). */
	let {
		t,
		lang,
		path,
		size,
		open = $bindable(false),
		load
	}: {
		t: Translate;
		lang: string;
		path: string;
		size: number | null;
		open?: boolean;
		load: () => Promise<MediaInfo>;
	} = $props();

	let info = $state.raw<MediaInfo | null>(null);
	let error = $state<string | null>(null);

	function analyze(_node: HTMLElement) {
		untrack(() => {
			load().then(
				(result) => (info = result),
				(e: unknown) => (error = e instanceof Error ? e.message : String(e))
			);
		});
	}
</script>

<Modal title={path.slice(path.lastIndexOf('/') + 1)} size="xl" bind:open closeLabel={t('cancel')}>
	<div {@attach analyze}>
		{#if error}
			<p class="text-sm text-danger">{error}</p>
		{:else if !info}
			<p class="flex items-center gap-2 text-sm text-muted"><LoaderCircle size={14} class="animate-spin text-accent" />{t('analyzing')}</p>
		{:else}
			<MediaDetails {info} {size} {lang} />
		{/if}
	</div>
</Modal>
