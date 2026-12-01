<script lang="ts">
	import type { Status } from '../api';
	import { usePage } from '../context';

	let { status }: { status: Status } = $props();
	const { t } = usePage();

	const tone: Record<Status, string> = {
		open: 'bg-info/15 text-info',
		in_progress: 'bg-accent/15 text-accent',
		resolved: 'bg-success/15 text-success',
		dismissed: 'bg-danger/15 text-danger'
	};
</script>

<span class={['inline-flex shrink-0 items-center rounded-full px-2 py-0.5 text-xs font-semibold', tone[status]]}>
	{t(`status_${status}`)}
</span>
