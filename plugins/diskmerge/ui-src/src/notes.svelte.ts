// Admin notes for both pages (Notes and Disk merge): list, saving and deleting.

import type { Kinovna } from '@kinovna/plugin-ui';
import type { MergeApi, Note, NoteInput } from './api';
import { errorText, type Translate } from './texts';

export class NoteBook {
	list = $state.raw<Note[]>([]);
	loaded = $state(false);
	/** Note in the open dialog (new or being edited). */
	editing = $state.raw<NoteInput | null>(null);
	editorOpen = $state(false);
	/** Unresolved notes by title. */
	openByItem = $derived.by(() => {
		const counts = new Map<string, number>();
		for (const n of this.list) if (n.item && !n.done) counts.set(n.item, (counts.get(n.item) ?? 0) + 1);
		return counts;
	});

	#kinovna: Kinovna;
	#api: MergeApi;
	#t: Translate;

	constructor(kinovna: Kinovna, api: MergeApi, t: Translate) {
		this.#kinovna = kinovna;
		this.#api = api;
		this.#t = t;
	}

	#fail(error: unknown) {
		this.#kinovna.toast(errorText(this.#t, error), 'error');
	}

	async load() {
		try {
			this.list = await this.#api.notes();
			this.loaded = true;
		} catch (e) {
			this.#fail(e);
		}
	}

	/** Saves the note; `true` = saved. */
	async save(note: NoteInput, toast = true): Promise<boolean> {
		try {
			this.list = await this.#api.saveNote(note);
			if (toast) this.#kinovna.toast(this.#t('noteSaved'), 'success');
			return true;
		} catch (e) {
			this.#fail(e);
			return false;
		}
	}

	/** Opens the dialog: a new note (optionally for a title and an episode) or editing an existing one. */
	edit(note: NoteInput) {
		this.editing = note;
		this.editorOpen = true;
	}

	/** Toggles "done" without a dialog. */
	toggle(note: Note) {
		return this.save({ id: note.id, text: note.text, done: !note.done }, false);
	}

	/** Deletes the note after confirmation. */
	async remove(note: Note) {
		const ok = await this.#kinovna.confirm({
			title: this.#t('noteDeleteTitle'),
			message: this.#t('noteDeleteMessage'),
			confirm: this.#t('noteDelete'),
			danger: true
		});
		if (!ok) return;
		try {
			this.list = await this.#api.deleteNote(note.id);
			this.#kinovna.toast(this.#t('noteDeleted'), 'success');
		} catch (e) {
			this.#fail(e);
		}
	}
}
