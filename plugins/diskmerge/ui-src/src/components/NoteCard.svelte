<script lang="ts">
	import { Film, Pencil, Trash2 } from '@lucide/svelte';
	import type { Note } from '../api';
	import type { Translate } from '../texts';

	/** One note: done, text, title and episode, editing and deleting. */
	let {
		t,
		lang,
		note,
		showTitle = true,
		onedit,
		ontoggle,
		ondelete
	}: {
		t: Translate;
		lang: string;
		note: Note;
		/** For notes in Compare the title is obvious, it is not shown. */
		showTitle?: boolean;
		onedit: () => void;
		ontoggle: () => void;
		ondelete: () => void;
	} = $props();

	const format = $derived(new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }));
	const edited = $derived(note.updated_at !== note.created_at);
</script>

<li class={['flex items-start gap-3 rounded-xl border border-line bg-surface px-3 py-2.5', note.done && 'opacity-60']}>
	<input type="checkbox" class="mt-1 accent-accent" checked={note.done} title={t('noteDone')} aria-label={t('noteDone')} onchange={ontoggle} />
	<div class="flex min-w-0 flex-1 flex-col gap-1">
		{#if showTitle && note.title}
			<p class="flex items-center gap-1.5 text-sm font-semibold text-text">
				<Film size={14} class="shrink-0 text-accent" />
				<span class="truncate">{note.title}</span>
				{#if note.episode}<span class="shrink-0 font-normal text-muted">· {note.episode}</span>{/if}
			</p>
		{:else if note.episode}
			<p class="text-xs text-muted">{note.episode}</p>
		{/if}
		<p class={['text-sm break-words whitespace-pre-wrap text-text', note.done && 'line-through']}>{note.text}</p>
		<p class="text-xs text-faint">
			{t('noteCreated', { date: format.format(new Date(note.created_at)) })}{#if edited}, {t('noteUpdated', { date: format.format(new Date(note.updated_at)) })}{/if}
		</p>
	</div>
	<div class="flex shrink-0 items-center gap-1">
		<button class="rounded p-1 text-faint hover:text-accent" title={t('editNote')} aria-label={t('editNote')} onclick={onedit}><Pencil size={14} /></button>
		<button class="rounded p-1 text-faint hover:text-danger" title={t('noteDelete')} aria-label={t('noteDelete')} onclick={ondelete}><Trash2 size={14} /></button>
	</div>
</li>
