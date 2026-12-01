<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { CornerDownRight, Pencil, Reply, Send, Trash2, X } from '@lucide/svelte';
	import type { Comment, Kind } from '../api';
	import { usePage } from '../context';
	import Attachments from './Attachments.svelte';
	import Composer from './Composer.svelte';
	import MessageText from './MessageText.svelte';

	/**
	 * Bug thread as a conversation: messages (replies with a quote, mentions, edits) and status changes,
	 * with a field for a new message at the bottom.
	 */
	let {
		comments,
		kind,
		users,
		busy,
		oncomment,
		onedit,
		ondelete
	}: {
		comments: Comment[];
		/** Entry kind (status and creation texts). */
		kind: Kind;
		users: Record<string, string>;
		busy: boolean;
		/** Sending a message; `true` = succeeded (the field is cleared). */
		oncomment: (text: string, replyTo: number | null, images: string[]) => Promise<boolean>;
		/** Saving an edited message; `true` = succeeded. */
		onedit: (commentId: number, text: string) => Promise<boolean>;
		ondelete: (commentId: number) => void;
	} = $props();

	const page = usePage();
	const { t, config } = page;

	let text = $state('');
	/** Images of the message being written (`data:` URLs). */
	let images = $state<string[]>([]);
	let replyTo = $state<Comment | null>(null);
	/** Message being edited and its draft text. */
	let editing = $state<{ id: number; text: string } | null>(null);

	let name = (userId: string | null) => page.name(users, userId);
	let byId = $derived(new Map(comments.map((c) => [c.id, c])));

	/** Event description: for a status change also the platform, new status and fix version. */
	function describe(c: Comment): string {
		if (c.event !== 'status' || !c.status) return t(`event_${c.event!}`, { name: name(c.user_id), what: t(`what_${kind}`) });
		const status = page.status(c.status, kind) + (c.version ? ` (${page.doneIn(c.version, kind)})` : '');
		return t('event_status', { name: name(c.user_id), platform: c.platform ? page.platform(c.platform) : t('everywhere'), status });
	}

	/** The author may edit a message and the author or a developer may delete it (not events, except the description). */
	const editable = (c: Comment) => (c.event === null || c.event === 'created') && c.user_id === config.user_id;
	const deletable = (c: Comment) => (c.event === null || c.event === 'created') && (c.user_id === config.user_id || config.manager);

	const snippet = (c: Comment) => (c.text.length > 120 ? `${c.text.slice(0, 120)}…` : c.text);

	async function send() {
		if ((!text.trim() && !images.length) || busy) return;
		if (await oncomment(text, replyTo?.id ?? null, $state.snapshot(images))) {
			text = '';
			images = [];
			replyTo = null;
		}
	}

	async function save() {
		if (editing && !busy && (await onedit(editing.id, editing.text))) editing = null;
	}

	function reply(c: Comment) {
		replyTo = c;
		document.getElementById('bug-composer')?.querySelector('textarea')?.focus();
	}

	function jump(id: number) {
		const el = document.getElementById(`comment-${id}`);
		el?.scrollIntoView({ behavior: 'smooth', block: 'center' });
		el?.animate([{ outlineColor: 'var(--color-accent)' }, { outlineColor: 'transparent' }], { duration: 1200 });
	}
</script>

{#snippet message(c: Comment)}
	{@const own = c.user_id === config.user_id}
	{@const parent = c.reply_to ? byId.get(c.reply_to) : undefined}
	<div id={`comment-${c.id}`} class={['group flex flex-col gap-1 rounded-xl px-3 py-2 outline-2 outline-transparent', own ? 'bg-accent/10' : 'bg-surface-2']}>
		{#if c.event === null}
			<div class="flex items-center gap-2 text-xs text-muted">
				<span class="font-semibold text-text">{name(c.user_id)}</span>
				<span>{page.date(c.at)}</span>
				{#if c.edited_at}<span class="text-faint" title={page.date(c.edited_at)}>{t('edited')}</span>{/if}
			</div>
		{/if}
		{#if c.reply_to}
			<button
				class="flex items-start gap-1.5 rounded-lg border-l-2 border-accent/60 bg-bg/40 px-2 py-1 text-left text-xs text-muted hover:text-text"
				onclick={() => c.reply_to && jump(c.reply_to)}
			>
				<CornerDownRight size={12} class="mt-0.5 shrink-0" />
				{#if parent}
					<span class="min-w-0"><span class="font-semibold">{name(parent.user_id)}:</span> {snippet(parent) || describe(parent)}</span>
				{:else}
					<span class="italic">{t('replyDeleted')}</span>
				{/if}
			</button>
		{/if}
		{#if editing?.id === c.id}
			<div class="flex flex-col gap-2">
				<Composer bind:value={editing.text} {users} label={t('editComment')} rows={3} autofocus onsubmit={save} />
				<div class="flex justify-end gap-2">
					<Button size="sm" variant="ghost" onclick={() => (editing = null)}>{t('cancel')}</Button>
					<Button size="sm" variant="primary" disabled={busy} onclick={save}>{t('save')}</Button>
				</div>
			</div>
		{:else}
			<div class="flex items-start gap-2">
				<div class="flex min-w-0 flex-1 flex-col gap-2">
					{#if c.text}<MessageText text={c.text} {users} />{/if}
					{#if c.images?.length}<Attachments ids={c.images} />{/if}
				</div>
				<div class="flex shrink-0 gap-1 opacity-0 group-hover:opacity-100 focus-within:opacity-100">
					{@render tool(Reply, t('reply'), () => reply(c))}
					{#if editable(c)}{@render tool(Pencil, t('editComment'), () => (editing = { id: c.id, text: c.text }))}{/if}
					{#if deletable(c)}{@render tool(Trash2, t('deleteComment'), () => ondelete(c.id), true)}{/if}
				</div>
			</div>
		{/if}
	</div>
{/snippet}

{#snippet tool(Icon: typeof Reply, title: string, onclick: () => void, danger = false)}
	<button class={['rounded p-1 text-faint', danger ? 'hover:text-danger' : 'hover:text-text']} aria-label={title} {title} {onclick}>
		<Icon size={14} />
	</button>
{/snippet}

<section class="flex flex-col gap-3">
	<h3 class="text-sm font-semibold">{t('comments')}</h3>
	<ol class="flex flex-col gap-2">
		{#each comments as c (c.id)}
			<li class="flex flex-col gap-1">
				{#if c.event}
					<p class="text-xs text-muted">{describe(c)} · {page.date(c.at)}</p>
					{#if c.text || c.images?.length || editing?.id === c.id}{@render message(c)}{/if}
				{:else}
					{@render message(c)}
				{/if}
			</li>
		{/each}
	</ol>

	<div id="bug-composer" class="flex flex-col gap-1.5">
		{#if replyTo}
			<div class="flex items-center gap-2 rounded-lg bg-surface-2 px-3 py-1.5 text-xs text-muted">
				<Reply size={13} class="shrink-0" />
				<span class="min-w-0 flex-1 truncate">{t('replyingTo', { name: name(replyTo.user_id) })}: {snippet(replyTo) || describe(replyTo)}</span>
				<button class="hover:text-text" aria-label={t('cancel')} onclick={() => (replyTo = null)}><X size={14} /></button>
			</div>
		{/if}
		<div class="flex items-end gap-2">
			<Composer bind:value={text} bind:images {users} label={t('comment')} placeholder={t('commentPlaceholder')} onsubmit={send} />
			<Button variant="primary" disabled={busy || (!text.trim() && !images.length)} onclick={send}><Send size={16} />{t('comment')}</Button>
		</div>
		<p class="text-xs text-faint">{t('composerHint')}</p>
	</div>
</section>
