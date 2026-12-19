<script lang="ts">
	import { connect } from '@kinovna/plugin-ui';
	import { api } from './api';
	import Jobs from './components/Jobs.svelte';

	// The UI runs only inside Kinovna: data and sign-in go through the bridge
	const ready = connect().then(async (kinovna) => {
		const client = api(kinovna);
		return { kinovna, client, config: await client.config() };
	});
</script>

{#await ready then { kinovna, client, config }}
	<Jobs {kinovna} {client} {config} />
{/await}
