<script lang="ts">
	import type { Kind } from '../api';
	import { usePage } from '../context';
	import { KIND_LOOK } from '../kinds';

	/** Entry kind badge (bug, new feature, change) with an icon. */
	let { kind }: { kind: Kind } = $props();
	const { t } = usePage();

	let look = $derived(KIND_LOOK[kind]);
</script>

<span class={['inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-xs font-semibold', look.tone]}>
	<look.icon size={12} />{t(`kind_${kind}`)}
</span>
