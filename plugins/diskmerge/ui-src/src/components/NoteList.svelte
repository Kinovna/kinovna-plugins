<script lang="ts">
	import type { Note } from '../api';
	import type { NoteBook } from '../notes.svelte';
	import type { Translate } from '../texts';
	import NoteCard from './NoteCard.svelte';

	/** Note list (done, editing in the notebook dialog, deleting). */
	let {
		t,
		lang,
		book,
		notes,
		showTitle = true
	}: {
		t: Translate;
		lang: string;
		book: NoteBook;
		notes: Note[];
		showTitle?: boolean;
	} = $props();
</script>

<ul class="flex flex-col gap-2">
	{#each notes as note (note.id)}
		<NoteCard
			{t}
			{lang}
			{note}
			{showTitle}
			onedit={() => book.edit({ id: note.id, title: note.title, episode: note.episode, text: note.text, done: note.done })}
			ontoggle={() => book.toggle(note)}
			ondelete={() => book.remove(note)}
		/>
	{/each}
</ul>
