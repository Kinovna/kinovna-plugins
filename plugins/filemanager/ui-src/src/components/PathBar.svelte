<script lang="ts">
	import { ChevronRight, Pencil } from '@lucide/svelte';
	import type { Translate } from '../texts';

	/**
	 * Path within a folder: breadcrumbs; clicking the pencil (or empty space) shows a field
	 * for entering a path by hand (in the storage, or a full server path including the file). Enter opens,
	 * Esc cancels.
	 */
	let {
		t,
		rootName,
		path,
		onopen
	}: { t: Translate; rootName: string; path: string; onopen: (path: string) => void } = $props();

	let editing = $state(false);
	let value = $state('');
	let crumbs = $derived(path ? path.split('/') : []);

	function edit() {
		value = path;
		editing = true;
	}

	/** The entered path as it is (in the storage, or full from the server including the file). */
	function submit(event: SubmitEvent) {
		event.preventDefault();
		editing = false;
		if (value.trim() && value.trim() !== path) onopen(value);
	}

	function focusAll(input: HTMLInputElement) {
		input.focus();
		input.select();
	}
</script>

{#if editing}
	<form class="flex min-w-0 flex-1" onsubmit={submit}>
		<input
			{@attach focusAll}
			bind:value
			onkeydown={(e) => e.key === 'Escape' && (editing = false)}
			onblur={() => (editing = false)}
			placeholder={t('pathPlaceholder')}
			aria-label={t('path')}
			class="w-full rounded-lg border border-accent bg-bg px-2.5 py-1 font-mono text-sm text-text outline-none"
		/>
	</form>
{:else}
	<nav class="group/path flex min-w-0 flex-1 items-center gap-1 text-sm">
		<button class="shrink-0 rounded px-1.5 py-0.5 font-medium hover:bg-surface-2" onclick={() => onopen('')}>{rootName}</button>
		{#each crumbs as crumb, i (i)}
			<ChevronRight size={14} class="shrink-0 text-faint" />
			<button class="min-w-0 truncate rounded px-1.5 py-0.5 hover:bg-surface-2" onclick={() => onopen(crumbs.slice(0, i + 1).join('/'))}>{crumb}</button>
		{/each}
		<!-- empty space after the path and the pencil switch to manual entry -->
		<button class="flex min-w-6 flex-1 items-center self-stretch rounded px-1 text-faint hover:text-text" onclick={edit} title={t('editPath')} aria-label={t('editPath')}>
			<Pencil size={13} class="opacity-0 transition-opacity group-hover/path:opacity-100" />
		</button>
	</nav>
{/if}
