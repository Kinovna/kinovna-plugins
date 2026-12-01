<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Field from '@kinovna/plugin-ui/Field.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';
	import { untrack } from 'svelte';
	import type { NoteInput } from '../api';
	import type { Translate } from '../texts';

	/** Writing a new note (for a title and an episode) or editing the text and status of an existing one. */
	let {
		t,
		note,
		open = $bindable(false),
		onsave
	}: {
		t: Translate;
		/** Initial content; with `id` = editing. */
		note: NoteInput;
		open?: boolean;
		/** Saves the note; `true` = saved (the dialog closes). */
		onsave: (note: NoteInput) => Promise<boolean>;
	} = $props();

	// the dialog is created for one note (opened via {#key}), the initial values only need to be taken once
	let text = $state(untrack(() => note.text));
	let done = $state(untrack(() => note.done ?? false));
	let busy = $state(false);

	const heading = $derived(
		note.title ? t('noteFor', { title: [note.title, note.episode].filter(Boolean).join(' · ') }) : note.id ? t('editNote') : t('newNote')
	);

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (!text.trim() || busy) return;
		busy = true;
		try {
			if (await onsave({ ...note, text, done })) open = false;
		} finally {
			busy = false;
		}
	}

	function focus(node: HTMLTextAreaElement) {
		node.focus();
	}
</script>

<Modal title={heading} bind:open closeLabel={t('cancel')}>
	<form id="note" class="flex flex-col gap-3" onsubmit={submit}>
		<Field label={t('noteText')}>
			<textarea
				class="min-h-40 rounded-lg border border-line bg-surface-2 px-3 py-2 text-sm text-text outline-none focus:border-accent"
				placeholder={t('notePlaceholder')}
				bind:value={text}
				onkeydown={(e) => {
					if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) e.currentTarget.form?.requestSubmit();
				}}
				{@attach focus}
			></textarea>
		</Field>
		{#if note.id}
			<label class="flex items-center gap-2 text-sm text-muted">
				<input type="checkbox" class="accent-accent" bind:checked={done} />{t('noteDone')}
			</label>
		{/if}
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('cancel')}</Button>
		<Button type="submit" form="note" variant="primary" disabled={busy || !text.trim()}>{t('noteSave')}</Button>
	{/snippet}
</Modal>
