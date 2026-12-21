<script lang="ts">
	import {
		Activity,
		BookOpen,
		ChevronRight,
		CircleAlert,
		Clapperboard,
		ListChecks,
		LoaderCircle,
		Puzzle,
		ScrollText,
		Settings,
		Timer,
		Wand
	} from '@lucide/svelte';
	import type { Component } from 'svelte';
	import type { TextKey, Translate } from '../texts';

	/** One lookup of the assistant: what it called, collapsed; the result on click. */
	let {
		name,
		input,
		output,
		isError,
		t
	}: { name: string; input: Record<string, unknown>; output: string | null; isError: boolean; t: Translate } = $props();

	const ICONS: Record<string, Component<{ size?: number; class?: string }>> = {
		search_docs: BookOpen,
		my_activity: Clapperboard,
		get_logs: ScrollText,
		server_status: Activity,
		tasks: Timer,
		jobs: ListChecks,
		plugins: Puzzle,
		settings: Settings,
		propose_action: Wand
	};

	let open = $state(false);
	let Icon = $derived(ICONS[name] ?? Puzzle);
	let label = $derived(name in ICONS ? t(`tool_${name}` as TextKey) : name);
	/** The most telling input value as a hint (query, filter, part). */
	let hint = $derived(
		Object.values(input ?? {})
			.filter((v) => typeof v === 'string' || typeof v === 'number')
			.join(' · ')
	);
</script>

<div class="text-xs">
	<button
		type="button"
		class="flex max-w-full items-center gap-1.5 rounded-md px-1.5 py-1 text-muted transition-colors hover:bg-surface-2 hover:text-text"
		onclick={() => (open = !open)}
		aria-expanded={open}
	>
		<ChevronRight size={13} class={['shrink-0 transition-transform', open && 'rotate-90']} />
		{#if output === null}
			<LoaderCircle size={13} class="shrink-0 animate-spin text-accent" />
		{:else if isError}
			<CircleAlert size={13} class="shrink-0 text-danger" />
		{:else}
			<Icon size={13} class="shrink-0 text-accent" />
		{/if}
		<span class="shrink-0">{output === null ? t('toolRunning') : label}</span>
		{#if hint}<span class="truncate text-faint">{hint}</span>{/if}
	</button>
	{#if open}
		<div class="mt-1 ml-5 flex flex-col gap-2 rounded-lg border border-line bg-bg p-2.5">
			<div>
				<p class="mb-1 font-semibold text-faint uppercase">{t('toolInput')}</p>
				<pre class="overflow-x-auto whitespace-pre-wrap break-all text-muted">{JSON.stringify(input, null, 2)}</pre>
			</div>
			{#if output !== null}
				<div>
					<p class="mb-1 font-semibold text-faint uppercase">{t('toolOutput')}</p>
					<pre class={['max-h-72 overflow-auto whitespace-pre-wrap break-all', isError ? 'text-danger' : 'text-muted']}>{output}</pre>
				</div>
			{/if}
		</div>
	{/if}
</div>
