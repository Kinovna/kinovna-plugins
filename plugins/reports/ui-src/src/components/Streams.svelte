<script lang="ts">
	import { FileVideo } from '@lucide/svelte';
	import type { Stream } from '../api';
	import { usePage } from '../context';

	/** What the reporters played before reporting: version, file, position and when. */
	let { streams, users }: { streams: Stream[]; users: Record<string, string> } = $props();

	const page = usePage();
	const { t } = page;
</script>

{#if streams.length}
	<section class="flex flex-col gap-2">
		<h3 class="text-sm font-semibold">{t('streams')}</h3>
		<ul class="flex flex-col gap-1.5">
			{#each streams as s (s.user_id)}
				<li class="flex items-start gap-2.5 rounded-xl bg-surface-2 px-3 py-2">
					<FileVideo size={16} class="mt-0.5 shrink-0 text-accent" />
					<div class="min-w-0 flex-1 text-sm">
						<p class="truncate">
							<span class="font-semibold">{page.name(users, s.user_id)}</span>
							{#if s.label}<span class="ml-1.5 rounded bg-surface-3 px-1.5 py-0.5 text-xs font-semibold">{s.label}</span>{/if}
						</p>
						<p class="truncate text-xs text-muted" title={s.file_name ?? undefined}>{s.file_name ?? t('streamUnknownFile')}</p>
						<p class="text-xs text-faint">
							{#if s.position_ms !== null}{t('streamPosition', { time: page.position(s.position_ms) })} · {/if}{page.date(s.played_at)}
						</p>
					</div>
				</li>
			{/each}
		</ul>
	</section>
{/if}
