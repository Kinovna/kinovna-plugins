<script lang="ts">
	import { ImagePlus } from '@lucide/svelte';
	import { usePage } from '../context';
	import { IMAGES_MAX, shrink } from '../images';
	import { field } from '../styles';
	import ImageThumb from './ImageThumb.svelte';

	/**
	 * Message input with mention suggestions: after `@` it offers users (arrows, Enter/Tab
	 * selects, Esc closes). Ctrl/Cmd+Enter sends. With `images` images can be attached: paste from the
	 * clipboard, drag in or pick; they are shrunk before sending.
	 */
	let {
		value = $bindable(''),
		images = $bindable(),
		users,
		placeholder,
		label,
		rows = 2,
		autofocus = false,
		onsubmit
	}: {
		value?: string;
		/** Attached images (`data:` URLs); without it the field does not take images. */
		images?: string[];
		users: Record<string, string>;
		placeholder?: string;
		label: string;
		rows?: number;
		autofocus?: boolean;
		onsubmit: () => void;
	} = $props();

	const page = usePage();
	const { t } = page;

	let dragging = $state(false);
	let picker = $state<HTMLInputElement>();

	/** Adds images (shrunk); reports what is not an image, is too large or over the limit. */
	async function attach(files: Blob[]) {
		if (!images || !files.length) return;
		const free = IMAGES_MAX - images.length;
		const added = (await Promise.all(files.slice(0, free).map((f) => shrink(f).catch(() => null)))).filter((d) => d !== null);
		images.push(...added);
		if (added.length < files.length) page.kinovna.toast(t('imageSkipped'), 'error');
	}

	function paste(e: ClipboardEvent) {
		const files = [...(e.clipboardData?.items ?? [])]
			.filter((item) => item.kind === 'file' && item.type.startsWith('image/'))
			.map((item) => item.getAsFile())
			.filter((f) => f !== null);
		if (!images || !files.length) return;
		// text from the clipboard is pasted normally, an image instead of it
		e.preventDefault();
		void attach(files);
	}

	function drop(e: DragEvent) {
		dragging = false;
		if (!images) return;
		e.preventDefault();
		void attach([...(e.dataTransfer?.files ?? [])]);
	}

	/** Mention being typed before the cursor: where it starts and what is written so far. */
	let mention = $state<{ start: number; query: string } | null>(null);
	let active = $state(0);
	let input = $state<HTMLTextAreaElement>();

	let names = $derived([...new Set(Object.values(users))].sort((a, b) => a.localeCompare(b)));
	let suggestions = $derived(
		mention ? names.filter((n) => n.toLowerCase().startsWith(mention!.query.toLowerCase())).slice(0, 6) : []
	);

	/** Finds the mention being typed before the cursor (`@` at the start or after a space). */
	function track() {
		if (!input) return;
		const before = value.slice(0, input.selectionStart);
		const match = /(^|\s)@([\p{L}\p{N}._-]*)$/u.exec(before);
		mention = match ? { start: before.length - match[2].length - 1, query: match[2] } : null;
		active = 0;
	}

	function pick(name: string) {
		if (!mention || !input) return;
		const end = mention.start + 1 + mention.query.length;
		const inserted = `@${name} `;
		value = value.slice(0, mention.start) + inserted + value.slice(end);
		const caret = mention.start + inserted.length;
		mention = null;
		// cursor after the inserted mention, once the value is propagated to the field
		queueMicrotask(() => {
			input?.focus();
			input?.setSelectionRange(caret, caret);
		});
	}

	function keydown(e: KeyboardEvent) {
		if (suggestions.length) {
			if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
				e.preventDefault();
				const step = e.key === 'ArrowDown' ? 1 : -1;
				active = (active + step + suggestions.length) % suggestions.length;
				return;
			}
			if (e.key === 'Enter' || e.key === 'Tab') {
				e.preventDefault();
				pick(suggestions[active]);
				return;
			}
			if (e.key === 'Escape') {
				// closes only the menu, not the dialog
				e.preventDefault();
				e.stopPropagation();
				mention = null;
				return;
			}
		}
		if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
			e.preventDefault();
			onsubmit();
		}
	}
</script>

<div
	class={['relative flex min-w-0 flex-1 flex-col gap-2 rounded-lg', dragging && 'outline-2 outline-accent']}
	role="group"
	ondragover={(e) => {
		if (!images || !e.dataTransfer?.types.includes('Files')) return;
		e.preventDefault();
		dragging = true;
	}}
	ondragleave={() => (dragging = false)}
	ondrop={drop}
>
	{#if images?.length}
		<div class="flex flex-wrap gap-2">
			{#each images as src, i (i)}
				<ImageThumb {src} onremove={() => images?.splice(i, 1)} />
			{/each}
		</div>
	{/if}
	<!-- svelte-ignore a11y_autofocus -->
	<textarea
		bind:this={input}
		bind:value
		{rows}
		{placeholder}
		{autofocus}
		maxlength={4000}
		aria-label={label}
		aria-autocomplete="list"
		oninput={track}
		onclick={track}
		onkeydown={keydown}
		onblur={() => (mention = null)}
		onpaste={paste}
		class={[field, 'resize-y', images && 'pr-10']}
	></textarea>
	{#if images}
		<button
			type="button"
			class="absolute right-2 bottom-2 rounded-lg p-1.5 text-muted hover:bg-surface-3 hover:text-text disabled:opacity-40"
			aria-label={t('attachImage')}
			title={t('attachImage')}
			disabled={images.length >= IMAGES_MAX}
			onclick={() => picker?.click()}
		>
			<ImagePlus size={18} />
		</button>
		<input
			bind:this={picker}
			type="file"
			accept="image/png,image/jpeg,image/webp,image/gif"
			multiple
			hidden
			onchange={(e) => {
				void attach([...(e.currentTarget.files ?? [])]);
				e.currentTarget.value = '';
			}}
		/>
	{/if}
	{#if suggestions.length}
		<ul class="absolute bottom-full left-0 z-10 mb-1 min-w-48 overflow-hidden rounded-xl border border-line bg-surface shadow-lg" role="listbox" aria-label={t('mentionHint')}>
			{#each suggestions as name, i (name)}
				<li role="option" aria-selected={i === active}>
					<button
						type="button"
						class={['block w-full px-3 py-1.5 text-left text-sm', i === active ? 'bg-accent/15 text-accent' : 'hover:bg-surface-2']}
						onmousedown={(e) => {
							// selection before the field loses focus
							e.preventDefault();
							pick(name);
						}}
					>
						@{name}
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</div>
