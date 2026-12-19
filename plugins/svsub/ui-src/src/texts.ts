// Texts of the Subtitle translations page (cs, sk, en; English by default). Job notes come translated from the plugin.

import { translator as translate } from '@kinovna/plugin-ui/i18n';

const en = {
	title: 'Subtitle translations',
	subtitle: 'AI translations through SubTranslate (svsub.net) with your own AI key. Start one with "Translate subtitles (AI)" on a movie, episode, season or series.',
	refresh: 'Refresh',
	loading: 'Loading…',
	empty: 'No translations here.',
	noToken: 'You have no SubTranslate token. Create one on svsub.net (API page), save your AI key there (Settings) and enter the token in My plugins → SubTranslate.',
	filterActive: 'In progress',
	filterDone: 'Done',
	filterError: 'Failed',
	filterAll: 'All',
	status_queued: 'Queued',
	status_uploading: 'Uploading',
	status_translating: 'Translating',
	status_done: 'Done',
	status_error: 'Failed',
	lines: '{done} / {total} lines',
	storedHint: 'Kept in Kinovna: use Search subtitles on the version',
	openTitle: 'Open title',
	retry: 'Retry',
	remove: 'Delete',
	removeTitle: 'Delete translation job?',
	removeText: 'The job disappears from the queue. Translated subtitles next to the video stay.',
	removeRemote: 'Delete the job on svsub.net too',
	removeRemoteHint: 'The original and the translation will be gone from your svsub.net account.',
	cancel: 'Cancel',
	retried: 'Queued again.',
	removed: 'Deleted.',
	owner: 'User: {name}'
};

type Texts = typeof en;

const cs: Texts = {
	title: 'Překlady titulků',
	subtitle: 'AI překlady přes SubTranslate (svsub.net) na tvém vlastním AI klíči. Spustíš je akcí „Přeložit titulky (AI)“ u filmu, epizody, sezóny nebo seriálu.',
	refresh: 'Obnovit',
	loading: 'Načítám…',
	empty: 'Žádné překlady.',
	noToken: 'Nemáš uložený SubTranslate token. Vytvoř si ho na svsub.net (stránka API), ulož tam svůj AI klíč (Nastavení) a token zadej v Moje pluginy → SubTranslate.',
	filterActive: 'Probíhá',
	filterDone: 'Hotové',
	filterError: 'Chyby',
	filterAll: 'Vše',
	status_queued: 'Ve frontě',
	status_uploading: 'Nahrávám',
	status_translating: 'Překládám',
	status_done: 'Hotovo',
	status_error: 'Chyba',
	lines: '{done} / {total} řádků',
	storedHint: 'Uloženo v Kinovně: použij Hledat titulky u verze',
	openTitle: 'Otevřít titul',
	retry: 'Zkusit znovu',
	remove: 'Smazat',
	removeTitle: 'Smazat úlohu překladu?',
	removeText: 'Úloha zmizí z fronty. Přeložené titulky vedle videa zůstanou.',
	removeRemote: 'Smazat úlohu i na svsub.net',
	removeRemoteHint: 'Originál i překlad zmizí z tvého účtu na svsub.net.',
	cancel: 'Zrušit',
	retried: 'Znovu zařazeno.',
	removed: 'Smazáno.',
	owner: 'Uživatel: {name}'
};

const sk: Texts = {
	title: 'Preklady titulkov',
	subtitle: 'AI preklady cez SubTranslate (svsub.net) na tvojom vlastnom AI kľúči. Spustíš ich akciou „Preložiť titulky (AI)“ pri filme, epizóde, sezóne alebo seriáli.',
	refresh: 'Obnoviť',
	loading: 'Načítavam…',
	empty: 'Žiadne preklady.',
	noToken: 'Nemáš uložený SubTranslate token. Vytvor si ho na svsub.net (stránka API), ulož tam svoj AI kľúč (Nastavenia) a token zadaj v Moje pluginy → SubTranslate.',
	filterActive: 'Prebieha',
	filterDone: 'Hotové',
	filterError: 'Chyby',
	filterAll: 'Všetko',
	status_queued: 'Vo fronte',
	status_uploading: 'Nahrávam',
	status_translating: 'Prekladám',
	status_done: 'Hotovo',
	status_error: 'Chyba',
	lines: '{done} / {total} riadkov',
	storedHint: 'Uložené v Kinovne: použi Hľadať titulky pri verzii',
	openTitle: 'Otvoriť titul',
	retry: 'Skúsiť znova',
	remove: 'Zmazať',
	removeTitle: 'Zmazať úlohu prekladu?',
	removeText: 'Úloha zmizne z frontu. Preložené titulky vedľa videa zostanú.',
	removeRemote: 'Zmazať úlohu aj na svsub.net',
	removeRemoteHint: 'Originál aj preklad zmiznú z tvojho účtu na svsub.net.',
	cancel: 'Zrušiť',
	retried: 'Znova zaradené.',
	removed: 'Zmazané.',
	owner: 'Používateľ: {name}'
};

export type TextKey = keyof Texts;

export function translator(lang: string) {
	return translate<Texts>({ en, cs, sk }, lang);
}

export type Translate = ReturnType<typeof translator>;
