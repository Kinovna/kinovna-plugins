<script lang="ts">
	import type { Translate } from '../texts';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import Modal from '@kinovna/plugin-ui/Modal.svelte';

	/** Name entry (new folder, rename). */
	let {
		t,
		title,
		label,
		submitLabel,
		initial = '',
		open = $bindable(false),
		onsubmit
	}: {
		t: Translate;
		title: string;
		label: string;
		submitLabel: string;
		initial?: string;
		open?: boolean;
		onsubmit: (name: string) => Promise<void>;
	} = $props();

	let name = $state('');
	let busy = $state(false);
	let valid = $derived(name.trim() !== '' && !/[\\/]/.test(name) && name.trim() !== '.' && name.trim() !== '..');

	/** On open it prefills the name and selects it (without the extension for files). */
	function prepare(input: HTMLInputElement) {
		name = initial;
		input.focus();
		const dot = initial.lastIndexOf('.');
		input.setSelectionRange(0, dot > 0 ? dot : initial.length);
	}

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (!valid || busy) return;
		busy = true;
		try {
			await onsubmit(name.trim());
			open = false;
		} finally {
			busy = false;
		}
	}
</script>

<Modal {title} bind:open closeLabel={t('cancel')}>
	<form id="name-form" onsubmit={submit}>
		<label class="flex flex-col gap-1.5 text-sm">
			<span class="text-muted">{label}</span>
			<input
				{@attach prepare}
				bind:value={name}
				class="rounded-lg border border-line bg-bg px-3 py-2 text-text outline-none focus:border-accent"
				autocomplete="off"
			/>
		</label>
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('cancel')}</Button>
		<Button variant="primary" type="submit" form="name-form" disabled={!valid || busy}>{submitLabel}</Button>
	{/snippet}
</Modal>
