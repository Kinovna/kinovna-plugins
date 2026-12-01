// Track languages: ISO 639-2 (stored in the MKV) and BCP 47 for the name in the user's language.

const CODES: [string, string][] = [
	['cze', 'cs'],
	['slo', 'sk'],
	['eng', 'en'],
	['ger', 'de'],
	['fre', 'fr'],
	['spa', 'es'],
	['ita', 'it'],
	['pol', 'pl'],
	['hun', 'hu'],
	['rus', 'ru'],
	['ukr', 'uk'],
	['jpn', 'ja'],
	['kor', 'ko'],
	['chi', 'zh'],
	['por', 'pt'],
	['dut', 'nl'],
	['swe', 'sv'],
	['dan', 'da'],
	['nor', 'no'],
	['fin', 'fi'],
	['tur', 'tr'],
	['gre', 'el'],
	['hrv', 'hr'],
	['srp', 'sr'],
	['slv', 'sl'],
	['rum', 'ro'],
	['bul', 'bg'],
	['heb', 'he'],
	['ara', 'ar'],
	['hin', 'hi'],
	['tha', 'th'],
	['vie', 'vi']
];

export interface Language {
	code: string;
	label: string;
}

/** List of languages for selection (names in the user's language, sorted); `und` = undetermined. */
export function languages(lang: string, undetermined: string): Language[] {
	const names = new Intl.DisplayNames([lang], { type: 'language' });
	const list = CODES.map(([code, tag]) => ({ code, label: `${names.of(tag) ?? code} (${code})` }));
	list.sort((a, b) => a.label.localeCompare(b.label, lang));
	return [{ code: 'und', label: undetermined }, ...list];
}
