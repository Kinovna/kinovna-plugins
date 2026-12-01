<script lang="ts">
	/** Progress 0-1; `null` = unknown (a running bar). */
	let { value }: { value: number | null } = $props();
</script>

<div class="relative h-1.5 w-full overflow-hidden rounded-full bg-surface-3" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={value === null ? undefined : Math.round(value * 100)}>
	{#if value === null}
		<div class="absolute inset-y-0 w-1/3 animate-pulse rounded-full bg-accent"></div>
	{:else}
		<div class="h-full rounded-full bg-accent transition-[width] duration-500" style:width="{Math.round(value * 100)}%"></div>
	{/if}
</div>
