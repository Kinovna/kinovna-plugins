//! Texts the plugin sends itself (actions, messages, notifications) in cs, sk and en.
//! The page has its own translations (`ui-src/src/texts.ts`) for the same note codes.

use crate::store::Note;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    Cs,
    Sk,
    En,
}

impl Locale {
    pub fn parse(lang: Option<&str>) -> Self {
        match lang.map(|l| l.get(..2).unwrap_or(l).to_ascii_lowercase()) {
            Some(l) if l == "cs" || l == "cz" => Self::Cs,
            Some(l) if l == "sk" => Self::Sk,
            _ => Self::En,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Cs => 0,
            Self::Sk => 1,
            Self::En => 2,
        }
    }

    /// Text by locale: `[cs, sk, en]`.
    pub fn pick(self, texts: [&'static str; 3]) -> &'static str {
        texts[self.index()]
    }
}

/// Replaces `{0}`, `{1}`… with arguments.
pub fn fill(text: &str, args: &[&str]) -> String {
    let mut out = text.to_owned();
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), a);
    }
    out
}

/// Job note for the user (the same codes as on the page).
pub fn note(l: Locale, note: &Note) -> String {
    let d = note.detail.as_deref().unwrap_or("");
    let text = match note.code.as_str() {
        "no_token" => l.pick([
            "Chybí token SubTranslate – ulož ho v Moje pluginy → SubTranslate.",
            "Chýba token SubTranslate – ulož ho v Moje pluginy → SubTranslate.",
            "SubTranslate token is missing – save it in My plugins → SubTranslate.",
        ]),
        "token_invalid" => l.pick([
            "Token SubTranslate je neplatný ({0}) – obnov ho v Moje pluginy.",
            "Token SubTranslate je neplatný ({0}) – obnov ho v Moje pluginy.",
            "The SubTranslate token is invalid ({0}) – renew it in My plugins.",
        ]),
        "no_key" => l.pick([
            "Na svsub.net nemáš uložený API klíč pro {0} (Nastavení).",
            "Na svsub.net nemáš uložený API kľúč pre {0} (Nastavenia).",
            "You have no API key for {0} saved on svsub.net (Settings).",
        ]),
        "rate_limited" => l.pick([
            "Rate limit SubTranslate, pokračuji v {0}.",
            "Rate limit SubTranslate, pokračujem o {0}.",
            "SubTranslate rate limit, continuing at {0}.",
        ]),
        "transient" => l.pick([
            "Dočasná chyba, zkusím znovu ({0}).",
            "Dočasná chyba, skúsim znova ({0}).",
            "Temporary error, retrying ({0}).",
        ]),
        "source_missing" => l.pick([
            "Zdrojový soubor titulků už neexistuje.",
            "Zdrojový súbor titulkov už neexistuje.",
            "The source subtitle file no longer exists.",
        ]),
        "output_exists" => l.pick([
            "Překlad už existuje ({0}), nepřepisuji.",
            "Preklad už existuje ({0}), neprepisujem.",
            "The translation already exists ({0}), not overwriting.",
        ]),
        "output_appeared" => l.pick([
            "Výstup {0} mezitím vznikl, nepřepisuji. Úloha je na SubTranslate hotová.",
            "Výstup {0} medzitým vznikol, neprepisujem. Úloha je na SubTranslate hotová.",
            "The output {0} appeared in the meantime, not overwriting. The job is done on SubTranslate.",
        ]),
        "too_large" => l.pick([
            "Soubor má {0}, SubTranslate teď přijme max {1}.",
            "Súbor má {0}, SubTranslate teraz prijme max {1}.",
            "The file has {0}, SubTranslate accepts at most {1} right now.",
        ]),
        "empty" => l.pick([
            "Soubor neobsahuje nic k překladu.",
            "Súbor neobsahuje nič na preklad.",
            "The file contains nothing to translate.",
        ]),
        "restarted" => l.pick([
            "SubTranslate restartoval server, spouštím znovu ({0}).",
            "SubTranslate reštartoval server, spúšťam znova ({0}).",
            "SubTranslate restarted its server, starting again ({0}).",
        ]),
        "slow" => l.pick([
            "Překlad trvá déle než obvykle, čekám dál.",
            "Preklad trvá dlhšie ako obvykle, čakám ďalej.",
            "The translation takes longer than usual, still waiting.",
        ]),
        "timeout" => l.pick([
            "Překlad se nedokončil ani po 6 hodinách.",
            "Preklad sa nedokončil ani po 6 hodinách.",
            "The translation did not finish even after 6 hours.",
        ]),
        "remote_missing" => l.pick([
            "Úloha na SubTranslate už neexistuje.",
            "Úloha na SubTranslate už neexistuje.",
            "The job no longer exists on SubTranslate.",
        ]),
        "partial" => l.pick([
            "Přeloženo {0} řádků, zbytek zůstal v originále.",
            "Preložených {0} riadkov, zvyšok zostal v origináli.",
            "Translated {0} lines, the rest stayed in the original.",
        ]),
        "stored" => l.pick([
            "Vedle videa nejde zapisovat ({0}) – titulky najdeš v Hledat titulky u verze.",
            "Vedľa videa nejde zapisovať ({0}) – titulky nájdeš v Hľadať titulky pri verzii.",
            "Cannot write next to the video ({0}) – find the subtitles in Search subtitles of the version.",
        ]),
        "file_error" => l.pick([
            "Chyba souboru: {0}",
            "Chyba súboru: {0}",
            "File error: {0}",
        ]),
        "converted" => l.pick([
            "Vstup převeden z {0}.",
            "Vstup prevedený z {0}.",
            "Input converted from {0}.",
        ]),
        "remote_error" | "api" => "{0}",
        _ => return d.to_owned(),
    };
    let args: Vec<&str> = d.split('|').collect();
    fill(text, &args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_note_arguments() {
        let n = Note::new("too_large", Some("600 KB|439 KB".to_owned()));
        assert_eq!(
            note(Locale::Cs, &n),
            "Soubor má 600 KB, SubTranslate teď přijme max 439 KB."
        );
        assert_eq!(Locale::parse(Some("sk-SK")), Locale::Sk);
        assert_eq!(Locale::parse(None), Locale::En);
    }
}
