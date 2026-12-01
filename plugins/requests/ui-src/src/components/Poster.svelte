<script lang="ts">
	import { Clapperboard } from '@lucide/svelte';
	import { usePage } from '../context';

	/** Poster from TMDB (via the plugin); an icon when there is no poster or on error. */
	let { path, alt, class: className = 'w-14' }: { path: string | null; alt: string; class?: string } = $props();

	const page = usePage();
	let url = $derived(path ? page.poster(path) : null);
</script>

{#snippet placeholder()}
	<div class="flex h-full w-full items-center justify-center text-faint"><Clapperboard size={20} /></div>
{/snippet}

<div class={['aspect-[2/3] shrink-0 overflow-hidden rounded-lg bg-surface-2', className]}>
	{#if url}
		{#await url}
			{@render placeholder()}
		{:then src}
			<img {src} {alt} class="h-full w-full object-cover" />
		{:catch}
			{@render placeholder()}
		{/await}
	{:else}
		{@render placeholder()}
	{/if}
</div>
