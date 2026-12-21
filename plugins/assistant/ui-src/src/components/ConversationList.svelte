<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { MessageSquare, Plus, Trash2 } from '@lucide/svelte';
	import type { Summary } from '../api';
	import type { Translate } from '../texts';

	let {
		items,
		current,
		t,
		onopen,
		onnew,
		onremove
	}: {
		items: Summary[];
		current: string | null;
		t: Translate;
		onopen: (id: string) => void;
		onnew: () => void;
		onremove: (item: Summary) => void;
	} = $props();
</script>

<nav class="flex h-full flex-col gap-3">
	<Button variant="primary" onclick={onnew}><Plus size={16} />{t('newChat')}</Button>
	<p class="px-1 text-xs font-semibold tracking-wide text-faint uppercase">{t('history')}</p>
	{#if items.length === 0}
		<p class="px-1 text-sm text-muted">{t('noHistory')}</p>
	{:else}
		<ul class="-mx-1 flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto">
			{#each items as item (item.id)}
				<li class="group flex items-center">
					<button
						type="button"
						class={[
							'flex min-w-0 flex-1 items-center gap-2 rounded-lg px-2 py-1.5 text-left text-sm transition-colors',
							item.id === current ? 'bg-surface-3 text-text' : 'text-muted hover:bg-surface-2 hover:text-text'
						]}
						onclick={() => onopen(item.id)}
					>
						<MessageSquare size={14} class="shrink-0" />
						<span class="truncate">{item.title}</span>
					</button>
					<button
						type="button"
						class="rounded-md p-1.5 text-faint opacity-0 transition-opacity group-hover:opacity-100 hover:text-danger focus:opacity-100"
						aria-label={t('remove')}
						title={t('remove')}
						onclick={() => onremove(item)}
					>
						<Trash2 size={14} />
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</nav>
