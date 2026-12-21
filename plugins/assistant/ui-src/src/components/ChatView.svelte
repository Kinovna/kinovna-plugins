<script lang="ts">
	import { CircleAlert, Info, Sparkles } from '@lucide/svelte';
	import { tick } from 'svelte';
	import type { Action, Item } from '../api';
	import type { TextKey, Translate } from '../texts';
	import ActionCard from './ActionCard.svelte';
	import Markdown from './Markdown.svelte';
	import ToolStep from './ToolStep.svelte';

	/** The conversation: messages, the assistant's lookups, proposed actions; or a greeting. */
	let {
		items,
		actions,
		running,
		operator,
		t,
		onnavigate,
		onresolve,
		onsuggest
	}: {
		items: Item[];
		actions: Action[];
		running: boolean;
		operator: boolean;
		t: Translate;
		onnavigate: (href: string) => void;
		onresolve: (action: Action, confirm: boolean) => void;
		onsuggest: (text: string) => void;
	} = $props();

	const SUGGEST_OPERATOR: TextKey[] = ['suggest_health', 'suggest_failed', 'suggest_plugins', 'suggest_storage'];
	const SUGGEST_USER: TextKey[] = ['suggest_watching', 'suggest_tv', 'suggest_versions'];

	/** Actions shown after the item of the turn that proposed them. */
	function actionsAfter(index: number): Action[] {
		const turn = items[index].turn;
		const next = items[index + 1]?.turn;
		if (next === turn) return [];
		return actions.filter((a) => a.turn === turn);
	}

	/** Follows new content while the user is near the bottom (reruns when items or running change). */
	function follow(el: HTMLDivElement) {
		void items.length;
		const live = running;
		const near = el.scrollHeight - el.scrollTop - el.clientHeight < 160;
		if (near || live) tick().then(() => el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' }));
	}
</script>

<div {@attach follow} class="min-h-0 flex-1 overflow-y-auto">
	<div class="mx-auto flex max-w-3xl flex-col gap-4 px-4 py-6">
		{#if items.length === 0}
			<div class="flex flex-col items-center gap-4 py-10 text-center">
				<div class="rounded-2xl bg-accent/10 p-3 text-accent"><Sparkles size={28} /></div>
				<h1 class="text-xl font-semibold">{t('hello')}</h1>
				<p class="max-w-lg text-sm text-muted">{operator ? t('helloOperator') : t('helloUser')}</p>
				<div class="mt-2 flex max-w-xl flex-wrap justify-center gap-2">
					{#each operator ? SUGGEST_OPERATOR : SUGGEST_USER as key (key)}
						<button
							type="button"
							class="rounded-full border border-line bg-surface px-3 py-1.5 text-sm text-muted transition-colors hover:border-accent/50 hover:text-text"
							onclick={() => onsuggest(t(key))}
						>
							{t(key)}
						</button>
					{/each}
				</div>
			</div>
		{/if}

		{#each items as item, index (index)}
			{#if item.kind === 'user'}
				<div class="flex justify-end">
					<p class="max-w-[85%] rounded-2xl rounded-br-md bg-surface-3 px-4 py-2.5 text-sm whitespace-pre-wrap">{item.text}</p>
				</div>
			{:else if item.kind === 'assistant'}
				<div class="text-sm leading-relaxed"><Markdown text={item.text} {onnavigate} /></div>
			{:else if item.kind === 'tool'}
				<ToolStep name={item.name} input={item.input} output={item.output} isError={item.is_error} {t} />
			{:else if item.kind === 'note'}
				<p class="flex items-center gap-1.5 text-xs text-faint"><Info size={13} />{item.text}</p>
			{:else}
				<p class="flex items-start gap-2 rounded-xl border border-danger/30 bg-danger/10 px-3 py-2 text-sm text-danger">
					<CircleAlert size={16} class="mt-0.5 shrink-0" />
					<span>{t('errorPrefix')} {item.text}</span>
				</p>
			{/if}
			{#each actionsAfter(index) as action (action.id)}
				<ActionCard {action} {t} disabled={running} onresolve={(confirm) => onresolve(action, confirm)} />
			{/each}
		{/each}

		{#if running && items.at(-1)?.kind !== 'tool'}
			<p class="flex items-center gap-2 text-sm text-muted">
				<span class="flex gap-1">
					<span class="size-1.5 animate-bounce rounded-full bg-accent [animation-delay:-0.3s]"></span>
					<span class="size-1.5 animate-bounce rounded-full bg-accent [animation-delay:-0.15s]"></span>
					<span class="size-1.5 animate-bounce rounded-full bg-accent"></span>
				</span>
				{t('thinking')}
			</p>
		{/if}
	</div>
</div>
