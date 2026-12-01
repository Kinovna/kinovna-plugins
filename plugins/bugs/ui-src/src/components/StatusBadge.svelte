<script lang="ts">
	import type { Kind, Status } from '../api';
	import { usePage } from '../context';

	/** Status badge; with `label` (platform name) it shows that and the status is in the tooltip. */
	let { status, kind, label, hint }: { status: Status; kind: Kind; label?: string; hint?: string } = $props();
	const page = usePage();

	const tone: Record<Status, string> = {
		open: 'bg-info/15 text-info',
		in_progress: 'bg-accent/15 text-accent',
		fixed: 'bg-success/15 text-success',
		wont_fix: 'bg-surface-3 text-muted line-through decoration-1'
	};
</script>

<span
	class={['inline-flex shrink-0 items-center rounded-full px-2 py-0.5 text-xs font-semibold', tone[status]]}
	title={label ? [page.status(status, kind), hint].filter(Boolean).join(' · ') : hint}
>
	{label ?? page.status(status, kind)}
</span>
