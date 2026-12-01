<script lang="ts">
	import type { Kinovna } from '@kinovna/plugin-ui';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Chip from '@kinovna/plugin-ui/Chip.svelte';
	import { NotebookPen, Plus, Search } from '@lucide/svelte';
	import { untrack } from 'svelte';
	import { mergeApi, type Note } from '../api';
	import { NoteBook } from '../notes.svelte';
	import { translator } from '../texts';
	import NoteEditor from './NoteEditor.svelte';
	import NoteList from './NoteList.svelte';

	/** Notes page: admin to-dos for later (e.g. what to mux), for a title or free-form. */
	let { kinovna }: { kinovna: Kinovna } = $props();

	const lang = untrack(() => kinovna.context.lang);
	const t = translator(lang);
	const book = untrack(() => new NoteBook(kinovna, mergeApi(kinovna), t));
	void book.load();

	type Filter = 'open' | 'done' | 'all';
	const FILTERS: { id: Filter; label: 'notesOpen' | 'notesDone' | 'notesAll'; test: (n: Note) => boolean }[] = [
		{ id: 'open', label: 'notesOpen', test: (n) => !n.done },
		{ id: 'done', label: 'notesDone', test: (n) => n.done },
		{ id: 'all', label: 'notesAll', test: () => true }
	];

	let filter = $state<Filter>('open');
	let search = $state('');

	const needle = $derived(search.trim().toLowerCase());
	const shown = $derived(
		book.list.filter(
			(n) =>
				FILTERS.find((f) => f.id === filter)!.test(n) &&
				(!needle || [n.title, n.episode, n.text].some((v) => v?.toLowerCase().includes(needle)))
		)
	);
</script>

<div class="flex h-full flex-col overflow-y-auto">
	<div class="mx-auto flex w-full max-w-4xl flex-col gap-4 p-4">
		<header class="flex flex-wrap items-start gap-3">
			<div class="min-w-0 flex-1">
				<h1 class="flex items-center gap-2 text-xl font-semibold text-text"><NotebookPen size={20} class="text-accent" />{t('notesTitle')}</h1>
				<p class="mt-1 max-w-3xl text-sm text-muted">{t('notesDescription')}</p>
			</div>
			<Button variant="primary" onclick={() => book.edit({ text: '' })}><Plus size={16} />{t('newNote')}</Button>
		</header>

		<div class="flex flex-wrap items-center gap-2">
			<nav class="flex flex-wrap gap-1.5">
				{#each FILTERS as f (f.id)}
					{@const count = book.list.filter(f.test).length}
					<Chip outline active={filter === f.id} onclick={() => (filter = f.id)}>
						{t(f.label)}{#if count}<span class="opacity-70">{count}</span>{/if}
					</Chip>
				{/each}
			</nav>
			<div class="relative ml-auto">
				<Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint" />
				<input
					type="search"
					bind:value={search}
					placeholder={t('notesFilter')}
					aria-label={t('notesFilter')}
					class="w-56 rounded-lg border border-line bg-bg py-1.5 pr-2 pl-8 text-sm text-text outline-none focus:border-accent"
				/>
			</div>
		</div>

		{#if book.loaded}
			{#if shown.length}
				<NoteList {t} {lang} {book} notes={shown} />
			{:else}
				<p class="rounded-xl border border-line bg-surface px-3 py-8 text-center text-sm text-faint">{book.list.length ? t('emptyFiltered') : t('notesEmpty')}</p>
			{/if}
		{/if}
	</div>
</div>

<NoteEditor {t} {book} />
