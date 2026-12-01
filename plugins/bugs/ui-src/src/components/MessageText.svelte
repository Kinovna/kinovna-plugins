<script lang="ts">
	/** Message text with highlighted mentions (`@name` of an existing user). */
	let { text, users }: { text: string; users: Record<string, string> } = $props();

	let known = $derived(new Set(Object.values(users).map((n) => n.toLowerCase())));
	// odd positions after the split are mentions (the captured group)
	let parts = $derived(text.split(/(@[\p{L}\p{N}._-]*[\p{L}\p{N}_])/u));
</script>

<!-- on one line: template indentation would show up in `whitespace-pre-wrap` -->
<p class="text-sm break-words whitespace-pre-wrap">{#each parts as part, i (i)}{#if i % 2 === 1 && known.has(part.slice(1).toLowerCase())}<span class="rounded bg-accent/15 px-1 font-semibold text-accent">{part}</span>{:else}{part}{/if}{/each}</p>
