<script lang="ts">
	import type { Title } from '../api';
	import { usePage } from '../context';

	/** Kind, year and original title below the title name. */
	let { title }: { title: Title } = $props();
	const { t } = usePage();
</script>

<p class="truncate text-xs text-muted">
	{t(title.kind === 'movie' ? 'movie' : 'series')}{#if title.year}&nbsp;· {title.year}{/if}{#if title.original_title}&nbsp;· {title.original_title}{/if}
</p>
