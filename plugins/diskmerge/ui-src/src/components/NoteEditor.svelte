<script lang="ts">
	import type { NoteBook } from '../notes.svelte';
	import type { Translate } from '../texts';
	import NoteDialog from './NoteDialog.svelte';

	/** Notebook dialog (opened by `book.edit`). */
	let { t, book }: { t: Translate; book: NoteBook } = $props();
</script>

{#if book.editing}
	{#key book.editing}
		<NoteDialog {t} note={book.editing} bind:open={book.editorOpen} onsave={(note) => book.save(note)} />
	{/key}
{/if}
