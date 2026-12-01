// Look of the entry kinds (icon and color), shared by the badge, form and filter.

import { Bug, Sparkles, Wrench } from '@lucide/svelte';
import type { Kind } from './api';

export const KIND_LOOK = {
	bug: { icon: Bug, tone: 'bg-danger/15 text-danger' },
	feature: { icon: Sparkles, tone: 'bg-accent/15 text-accent' },
	change: { icon: Wrench, tone: 'bg-info/15 text-info' }
} satisfies Record<Kind, unknown>;
