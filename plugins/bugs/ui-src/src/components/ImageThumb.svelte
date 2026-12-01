<script lang="ts">
	import { X } from '@lucide/svelte';
	import { usePage } from '../context';

	/** Image preview: click to enlarge, with `onremove` it has a cross to remove it. */
	let { src, onopen, onremove }: { src: string; onopen?: () => void; onremove?: () => void } = $props();
	const { t } = usePage();
</script>

<div class="relative size-20 shrink-0 overflow-hidden rounded-lg border border-line bg-surface-3">
	<button type="button" class="size-full" aria-label={t('imageAlt')} disabled={!onopen} onclick={onopen}>
		<img {src} alt={t('imageAlt')} class="size-full object-cover" />
	</button>
	{#if onremove}
		<button
			type="button"
			class="absolute top-1 right-1 rounded-full bg-bg/80 p-0.5 text-text hover:text-danger"
			aria-label={t('removeImage')}
			title={t('removeImage')}
			onclick={onremove}
		>
			<X size={14} />
		</button>
	{/if}
</div>
