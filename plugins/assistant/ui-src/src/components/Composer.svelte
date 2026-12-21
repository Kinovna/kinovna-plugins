<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { SendHorizontal, Square } from '@lucide/svelte';
	import type { Translate } from '../texts';

	/** Message box: Enter sends, Shift+Enter adds a line; while answering it offers Stop. */
	let {
		t,
		running,
		disabled,
		max,
		onsend,
		onstop
	}: {
		t: Translate;
		running: boolean;
		disabled: boolean;
		max: number;
		onsend: (text: string) => void;
		onstop: () => void;
	} = $props();

	let text = $state('');

	function submit() {
		const value = text.trim();
		if (!value || running || disabled) return;
		onsend(value);
		text = '';
	}

	function keydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
			event.preventDefault();
			submit();
		}
	}
</script>

<form
	class="flex items-end gap-2 rounded-2xl border border-line bg-surface p-2 focus-within:border-accent/60"
	onsubmit={(e) => {
		e.preventDefault();
		submit();
	}}
>
	<textarea
		bind:value={text}
		onkeydown={keydown}
		rows="1"
		maxlength={max}
		placeholder={t('placeholder')}
		{disabled}
		class="field-sizing-content max-h-60 min-h-[2.25rem] flex-1 resize-none bg-transparent px-2 py-1.5 text-sm outline-none placeholder:text-faint"
	></textarea>
	{#if running}
		<Button type="button" variant="secondary" onclick={onstop}><Square size={14} />{t('stop')}</Button>
	{:else}
		<Button type="submit" variant="primary" disabled={disabled || !text.trim()} aria-label={t('send')}>
			<SendHorizontal size={16} />
		</Button>
	{/if}
</form>
