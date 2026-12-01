<script lang="ts">
	import type { Kinovna } from '@kinovna/plugin-ui';
	import { untrack } from 'svelte';
	import type { Config } from '../api';
	import { createPage } from '../context';
	import Requests from './Requests.svelte';

	/** Shared page context (bridge, API, translations) for all components. */
	let { kinovna, config }: { kinovna: Kinovna; config: Config } = $props();

	// the context is created once on connect (neither the bridge nor the user settings change)
	untrack(() => createPage(kinovna, config));
</script>

<Requests />
