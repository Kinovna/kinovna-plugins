<script lang="ts">
	import { ChevronDown, ChevronsUp, ChevronUp, Minus } from '@lucide/svelte';
	import type { Severity } from '../api';
	import { usePage } from '../context';

	/** Bug severity tile (color and arrows). */
	let { severity, class: className = 'size-10' }: { severity: Severity; class?: string } = $props();
	const { t } = usePage();

	const LOOK = {
		critical: { icon: ChevronsUp, tone: 'bg-danger/15 text-danger' },
		high: { icon: ChevronUp, tone: 'bg-accent/15 text-accent' },
		normal: { icon: Minus, tone: 'bg-info/15 text-info' },
		low: { icon: ChevronDown, tone: 'bg-surface-2 text-muted' }
	} satisfies Record<Severity, unknown>;

	let look = $derived(LOOK[severity]);
</script>

<div class={['flex shrink-0 items-center justify-center rounded-xl', look.tone, className]} title={t(`severity_${severity}`)}>
	<look.icon size={20} />
</div>
