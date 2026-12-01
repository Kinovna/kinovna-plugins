<script lang="ts">
	import Button from '@kinovna/plugin-ui/Button.svelte';
	import { Send, Trash2 } from '@lucide/svelte';
	import type { Comment } from '../api';
	import { usePage } from '../context';

	/** Report thread: comments and status changes, a field for a new comment. */
	let {
		comments,
		users,
		busy,
		oncomment,
		ondelete
	}: {
		comments: Comment[];
		users: Record<string, string>;
		busy: boolean;
		/** Sending a comment; `true` = succeeded (the field is cleared). */
		oncomment: (text: string) => Promise<boolean>;
		ondelete: (commentId: number) => void;
	} = $props();

	const page = usePage();
	const { t, config } = page;

	let text = $state('');
	let name = (userId: string | null) => page.name(users, userId);

	async function send() {
		if (text.trim() && (await oncomment(text))) text = '';
	}
</script>

{#snippet deleteButton(c: Comment)}
	{#if (c.event === null || c.event === 'created') && (c.user_id === config.user_id || config.manager)}
		<button class="text-faint opacity-0 group-hover:opacity-100 focus:opacity-100 hover:text-danger" aria-label={t('deleteComment')} onclick={() => ondelete(c.id)}>
			<Trash2 size={14} />
		</button>
	{/if}
{/snippet}

<section class="flex flex-col gap-3">
	<h3 class="text-sm font-semibold">{t('comments')}</h3>
	<ol class="flex flex-col gap-2">
		{#each comments as c (c.id)}
			{#if c.event}
				<li class="flex flex-col gap-1">
					<p class="text-xs text-muted">{t(`event_${c.event}`, { name: name(c.user_id) })} · {page.date(c.at)}</p>
					{#if c.text}
						<div class="group flex items-start gap-2 rounded-xl bg-surface-2 px-3 py-2">
							<p class="min-w-0 flex-1 text-sm whitespace-pre-wrap">{c.text}</p>
							{@render deleteButton(c)}
						</div>
					{/if}
				</li>
			{:else}
				<li class="group flex items-start gap-2 rounded-xl bg-surface-2 px-3 py-2">
					<div class="min-w-0 flex-1">
						<p class="text-xs text-muted"><span class="font-semibold text-text">{name(c.user_id)}</span> · {page.date(c.at)}</p>
						<p class="mt-0.5 text-sm whitespace-pre-wrap">{c.text}</p>
					</div>
					{@render deleteButton(c)}
				</li>
			{/if}
		{/each}
	</ol>
	<div class="flex items-end gap-2">
		<textarea
			bind:value={text}
			maxlength={2000}
			rows={2}
			placeholder={t('commentPlaceholder')}
			aria-label={t('comment')}
			onkeydown={(e) => {
				if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) void send();
			}}
			class="min-w-0 flex-1 resize-y rounded-lg border border-line bg-surface-2 p-2.5 text-sm text-text placeholder:text-faint focus:border-accent focus:outline-none"
		></textarea>
		<Button variant="primary" disabled={busy || !text.trim()} onclick={send}><Send size={16} />{t('comment')}</Button>
	</div>
</section>
