<script lang="ts">
	import { connect } from '@kinovna/plugin-ui';
	import { api } from './api';
	import Assistant from './components/Assistant.svelte';

	// The UI runs only inside Kinovna: data and sign-in go through the bridge
	const ready = connect().then(async (kinovna) => {
		const client = api(kinovna);
		return { kinovna, client, status: await client.status() };
	});
</script>

{#await ready then { kinovna, client, status }}
	<Assistant {kinovna} {client} {status} />
{/await}
