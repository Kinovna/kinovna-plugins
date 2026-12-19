<script lang="ts">
	import type { Status } from '../api';
	import type { Translate } from '../texts';

	let { status, t }: { status: Status; t: Translate } = $props();

	const tone: Record<Status, string> = {
		queued: 'bg-surface-3 text-muted',
		uploading: 'bg-info/15 text-info',
		translating: 'bg-accent/15 text-accent',
		done: 'bg-success/15 text-success',
		error: 'bg-danger/15 text-danger'
	};
</script>

<span class={['inline-flex shrink-0 items-center rounded-full px-2 py-0.5 text-xs font-semibold', tone[status]]}>
	{t(`status_${status}`)}
</span>
