<script lang="ts">
	import { Captions, CirclePlay, FileText, Monitor, TriangleAlert, Volume2, Wifi } from '@lucide/svelte';
	import type { Category } from '../api';
	import { usePage } from '../context';

	/** Tile with the problem kind icon (instead of a poster, which a page in a frame cannot load). */
	let { category, class: className = 'size-12' }: { category: Category; class?: string } = $props();
	const { t } = usePage();

	const ICONS = {
		video: Monitor,
		audio: Volume2,
		subtitles: Captions,
		playback: CirclePlay,
		stream: Wifi,
		metadata: FileText,
		other: TriangleAlert
	} satisfies Record<Category, unknown>;

	let Icon = $derived(ICONS[category]);
</script>

<div class={['flex shrink-0 items-center justify-center rounded-xl bg-surface-2 text-accent', className]} title={t(`category_${category}`)}>
	<Icon size={22} />
</div>
