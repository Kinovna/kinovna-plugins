<script lang="ts">
	import type { Kinovna } from '@kinovna/plugin-ui';
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { PanelLeft, Settings, Sparkles } from '@lucide/svelte';
	import { onDestroy, onMount } from 'svelte';
	import type { Action, Api, Conversation, Status, Summary } from '../api';
	import { translator } from '../texts';
	import ChatView from './ChatView.svelte';
	import Composer from './Composer.svelte';
	import ConversationList from './ConversationList.svelte';

	let { kinovna, client, status }: { kinovna: Kinovna; client: Api; status: Status } = $props();

	const t = $derived(translator(kinovna.context.lang));
	/** How often a running answer is polled (page calls cannot stream). */
	const POLL_MS = 900;

	let list = $state<Summary[]>([]);
	let conversation = $state<Conversation | null>(null);
	let pending = $state<string | null>(null);
	let busy = $state(false);
	let sidebar = $state(false);
	let timer: ReturnType<typeof setTimeout> | undefined;

	let running = $derived(Boolean(conversation?.running) || pending !== null);
	let items = $derived(
		pending !== null ? [...(conversation?.items ?? []), { kind: 'user' as const, turn: -1, text: pending }] : (conversation?.items ?? [])
	);

	function fail(error: unknown) {
		kinovna.toast(error instanceof Error ? error.message : String(error), 'error');
	}

	async function refreshList() {
		try {
			list = await client.conversations();
		} catch (e) {
			fail(e);
		}
	}

	function schedule() {
		clearTimeout(timer);
		if (conversation?.running) timer = setTimeout(poll, POLL_MS);
	}

	async function poll() {
		if (!conversation) return;
		const id = conversation.id;
		try {
			const next = await client.conversation(id);
			if (conversation?.id !== id) return;
			const finished = conversation.running && !next.running;
			conversation = next;
			if (finished) refreshList();
		} catch (e) {
			fail(e);
		}
		schedule();
	}

	async function open(id: string) {
		sidebar = false;
		clearTimeout(timer);
		try {
			conversation = await client.conversation(id);
			schedule();
		} catch (e) {
			fail(e);
		}
	}

	function startNew() {
		sidebar = false;
		clearTimeout(timer);
		conversation = null;
	}

	async function send(text: string) {
		pending = text;
		try {
			const { id } = await client.send(conversation?.id ?? null, text);
			conversation = await client.conversation(id);
			if (!list.some((c) => c.id === id)) refreshList();
			schedule();
		} catch (e) {
			fail(e);
		} finally {
			pending = null;
		}
	}

	async function stop() {
		if (!conversation) return;
		try {
			await client.stop(conversation.id);
			await poll();
		} catch (e) {
			fail(e);
		}
	}

	async function remove(item: Summary) {
		const ok = await kinovna.confirm({
			title: t('removeTitle'),
			message: t('removeText', { title: item.title }),
			confirm: t('remove'),
			danger: true
		});
		if (!ok) return;
		try {
			await client.remove(item.id);
			if (conversation?.id === item.id) startNew();
			await refreshList();
		} catch (e) {
			fail(e);
		}
	}

	async function resolve(action: Action, confirm: boolean) {
		if (!conversation) return;
		busy = true;
		try {
			await client.resolve(conversation.id, action.id, confirm);
			conversation = await client.conversation(conversation.id);
			// a confirmed action runs in the background, then the assistant goes on by itself
			schedule();
		} catch (e) {
			fail(e);
		} finally {
			busy = false;
		}
	}

	onMount(refreshList);
	onDestroy(() => clearTimeout(timer));
</script>

<div class="flex h-full">
	<!-- conversations: a column on wide screens, a drawer on narrow ones -->
	<aside
		class={[
			'z-20 w-72 shrink-0 border-r border-line bg-surface p-3',
			'max-md:fixed max-md:inset-y-0 max-md:left-0 max-md:transition-transform',
			sidebar ? 'max-md:translate-x-0' : 'max-md:-translate-x-full'
		]}
	>
		<ConversationList items={list} current={conversation?.id ?? null} {t} onopen={open} onnew={startNew} onremove={remove} />
	</aside>
	{#if sidebar}
		<button type="button" class="fixed inset-0 z-10 bg-black/50 md:hidden" aria-label={t('history')} onclick={() => (sidebar = false)}></button>
	{/if}

	<main class="flex min-w-0 flex-1 flex-col">
		<header class="flex items-center gap-2 border-b border-line px-4 py-2.5">
			<button type="button" class="rounded-md p-1.5 text-muted hover:bg-surface-2 md:hidden" aria-label={t('history')} onclick={() => (sidebar = true)}>
				<PanelLeft size={18} />
			</button>
			<Sparkles size={18} class="text-accent" />
			<h2 class="min-w-0 flex-1 truncate font-semibold">{conversation?.title ?? t('title')}</h2>
			{#if status.configured}<span class="hidden text-xs text-faint sm:inline">{t('model', { model: status.model })}</span>{/if}
		</header>

		{#if !status.configured}
			<div class="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center">
				<Settings size={28} class="text-accent" />
				<p class="font-semibold">{t('notConfigured')}</p>
				<p class="max-w-md text-sm text-muted">{status.admin ? t('notConfiguredAdmin') : t('notConfiguredUser')}</p>
				{#if status.admin}
					<Button variant="primary" onclick={() => kinovna.navigate('/admin/plugins')}>{t('openSettings')}</Button>
				{/if}
			</div>
		{:else}
			<ChatView
				{items}
				actions={conversation?.actions ?? []}
				running={running || busy}
				operator={status.operator}
				{t}
				onnavigate={(href) => kinovna.navigate(href)}
				onresolve={resolve}
				onsuggest={send}
			/>
			<div class="mx-auto w-full max-w-3xl px-4 pb-4">
				<Composer {t} {running} disabled={busy} max={status.max_message} onsend={send} onstop={stop} />
				<p class="mt-1.5 text-center text-[11px] text-faint">{t('privacy')}</p>
			</div>
		{/if}
	</main>
</div>
