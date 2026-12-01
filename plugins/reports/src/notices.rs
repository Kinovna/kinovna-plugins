//! Plugin texts outside the page: report notifications (to whom and what, no I/O, so it can be tested)
//! and the "Report a problem" action on a title.
//!
//! Notifications are in the server UI language (there can be several recipients, each different), the action
//! in the user's language. User names are filled in by the caller.

use kinovna_plugin_sdk::Notify;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::MANAGE;
use crate::store::{Category, Report};

/// What happened (recipients and text depend on it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Created,
    Commented,
    Taken,
    Resolved,
    Dismissed,
    Reopened,
    /// A file was added to the item.
    FileAdded,
    /// The item disappeared from the library (the report closed itself).
    Removed,
}

/// Text language (the server's `general.ui_language` or the user's language).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    Cs,
    Sk,
    En,
}

impl Locale {
    pub fn parse(code: Option<&str>) -> Self {
        match code.map(|c| c.split(['-', '_']).next().unwrap_or(c)) {
            Some("cs") => Self::Cs,
            Some("sk") => Self::Sk,
            _ => Self::En,
        }
    }
}

/// Plugin page with the report open.
pub fn link(id: u32) -> String {
    format!("/plugins/reports/reports?id={id}")
}

/// Thread participants: the author, whoever confirmed the problem, the operator and whoever commented.
fn participants(report: &Report) -> Vec<Uuid> {
    let mut users = report.reporters();
    users.extend(report.assignee);
    users.extend(report.comments.iter().filter_map(|c| c.user_id));
    users.sort();
    users.dedup();
    users
}

/// Recipients: (users, permissions). Whoever did the action is excluded separately (`except`).
pub fn recipients(change: Change, report: &Report) -> (Vec<Uuid>, Option<String>) {
    match change {
        // operators see a new report
        Change::Created => (Vec::new(), Some(MANAGE.into())),
        // until someone handles it, operators also get comments
        Change::Commented => (
            participants(report),
            report.assignee.is_none().then(|| MANAGE.into()),
        ),
        Change::Taken | Change::Resolved | Change::Dismissed | Change::Reopened => {
            (report.reporters(), None)
        }
        Change::FileAdded | Change::Removed => {
            let mut users = report.reporters();
            users.extend(report.assignee);
            (users, None)
        }
    }
}

/// Problem kind name.
pub fn category_name(locale: Locale, category: Category) -> &'static str {
    use Category::*;
    use Locale::*;
    match (locale, category) {
        (Cs, Video) => "Obraz",
        (Cs, Audio) => "Zvuk",
        (Cs, Subtitles) => "Titulky",
        (Cs, Playback) => "Nejde přehrát",
        (Cs, Stream) => "Stream (sekání, výpadky, kvalita)",
        (Cs, Metadata) => "Název, popis nebo obrázky",
        (Cs, Other) => "Jiný problém",
        (Sk, Video) => "Obraz",
        (Sk, Audio) => "Zvuk",
        (Sk, Subtitles) => "Titulky",
        (Sk, Playback) => "Nedá sa prehrať",
        (Sk, Stream) => "Stream (sekanie, výpadky, kvalita)",
        (Sk, Metadata) => "Názov, popis alebo obrázky",
        (Sk, Other) => "Iný problém",
        (En, Video) => "Picture",
        (En, Audio) => "Sound",
        (En, Subtitles) => "Subtitles",
        (En, Playback) => "Will not play",
        (En, Stream) => "Stream (stutters, drops, quality)",
        (En, Metadata) => "Title, description or images",
        (En, Other) => "Other problem",
    }
}

/// Notification title and text. `actor` = name of whoever did the action; `text` = comment,
/// description or reason.
pub fn message(
    locale: Locale,
    change: Change,
    report: &Report,
    actor: &str,
    text: &str,
) -> (String, Option<String>) {
    let title = report.target.display();
    let category = category_name(locale, report.category);
    let text = text.trim();
    let with_text = |line: String| -> Option<String> {
        if text.is_empty() {
            Some(line)
        } else {
            Some(format!("{line}\n{text}"))
        }
    };
    use Change::*;
    use Locale::*;
    match (locale, change) {
        (Cs, Created) => (
            format!("Nahlášený problém: {title}"),
            with_text(format!("{actor} hlásí: {category}.")),
        ),
        (Sk, Created) => (
            format!("Nahlásený problém: {title}"),
            with_text(format!("{actor} hlási: {category}.")),
        ),
        (En, Created) => (
            format!("Problem reported: {title}"),
            with_text(format!("{actor} reports: {category}.")),
        ),
        (Cs, Commented) => (
            format!("Nový komentář: {title}"),
            Some(format!("{actor}: {text}")),
        ),
        (Sk, Commented) => (
            format!("Nový komentár: {title}"),
            Some(format!("{actor}: {text}")),
        ),
        (En, Commented) => (
            format!("New comment: {title}"),
            Some(format!("{actor}: {text}")),
        ),
        (Cs, Taken) => (
            format!("Problém se řeší: {title}"),
            Some(format!("{category} – řeší {actor}.")),
        ),
        (Sk, Taken) => (
            format!("Problém sa rieši: {title}"),
            Some(format!("{category} – rieši {actor}.")),
        ),
        (En, Taken) => (
            format!("Problem being fixed: {title}"),
            Some(format!("{category} – {actor} is on it.")),
        ),
        (Cs, Resolved) => (
            format!("Problém vyřešen: {title}"),
            with_text(format!("{category} – vyřešil(a) {actor}.")),
        ),
        (Sk, Resolved) => (
            format!("Problém vyriešený: {title}"),
            with_text(format!("{category} – vyriešil(a) {actor}.")),
        ),
        (En, Resolved) => (
            format!("Problem fixed: {title}"),
            with_text(format!("{category} – fixed by {actor}.")),
        ),
        (Cs, Dismissed) => (
            format!("Hlášení zamítnuto: {title}"),
            with_text(format!("{category} – zamítl(a) {actor}.")),
        ),
        (Sk, Dismissed) => (
            format!("Hlásenie zamietnuté: {title}"),
            with_text(format!("{category} – zamietol(a) {actor}.")),
        ),
        (En, Dismissed) => (
            format!("Report dismissed: {title}"),
            with_text(format!("{category} – dismissed by {actor}.")),
        ),
        (Cs, Reopened) => (
            format!("Hlášení znovu otevřeno: {title}"),
            Some(format!("{category} – otevřel(a) {actor}.")),
        ),
        (Sk, Reopened) => (
            format!("Hlásenie znovu otvorené: {title}"),
            Some(format!("{category} – otvoril(a) {actor}.")),
        ),
        (En, Reopened) => (
            format!("Report reopened: {title}"),
            Some(format!("{category} – reopened by {actor}.")),
        ),
        (Cs, FileAdded) => (
            format!("Nový soubor: {title}"),
            Some(format!(
                "Přibyla nová verze, zkuste, zda problém ({category}) trvá."
            )),
        ),
        (Sk, FileAdded) => (
            format!("Nový súbor: {title}"),
            Some(format!(
                "Pribudla nová verzia, skúste, či problém ({category}) pretrváva."
            )),
        ),
        (En, FileAdded) => (
            format!("New file: {title}"),
            Some(format!(
                "A new version was added, check whether the problem ({category}) persists."
            )),
        ),
        (Cs, Removed) => (
            format!("Hlášení uzavřeno: {title}"),
            Some("Titul už v knihovně není.".into()),
        ),
        (Sk, Removed) => (
            format!("Hlásenie uzavreté: {title}"),
            Some("Titul už v knižnici nie je.".into()),
        ),
        (En, Removed) => (
            format!("Report closed: {title}"),
            Some("The title is no longer in the library.".into()),
        ),
    }
}

/// The whole notification; `actor_id` does not get it.
pub fn build(
    locale: Locale,
    change: Change,
    report: &Report,
    actor_id: Option<Uuid>,
    actor: &str,
    text: &str,
    link: String,
) -> Notify {
    let (users, permission) = recipients(change, report);
    let (title, body) = message(locale, change, report, actor, text);
    Notify {
        users,
        permission,
        except: actor_id.into_iter().collect(),
        title,
        body,
        link: Some(link),
    }
}

/// Action texts on a title.
pub struct ActionTexts {
    pub label: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub description_hint: &'static str,
}

pub fn action_texts(locale: Locale) -> ActionTexts {
    match locale {
        Locale::Cs => ActionTexts {
            label: "Nahlásit problém",
            category: "Co nefunguje",
            description: "Popis",
            description_hint: "Kde a jak se problém projevuje (čas, jazyk stopy, zařízení…)",
        },
        Locale::Sk => ActionTexts {
            label: "Nahlásiť problém",
            category: "Čo nefunguje",
            description: "Popis",
            description_hint: "Kde a ako sa problém prejavuje (čas, jazyk stopy, zariadenie…)",
        },
        Locale::En => ActionTexts {
            label: "Report a problem",
            category: "What is wrong",
            description: "Description",
            description_hint: "Where and how the problem shows (time, track language, device…)",
        },
    }
}

/// Action form (JSON schema): problem kind and an optional description.
pub fn action_schema(locale: Locale) -> Value {
    let texts = action_texts(locale);
    let codes: Vec<&str> = Category::ALL.iter().map(|c| c.code()).collect();
    let labels: Vec<&str> = Category::ALL
        .iter()
        .map(|c| category_name(locale, *c))
        .collect();
    json!({
        "type": "object",
        "properties": {
            "category": {
                "type": "string",
                "title": texts.category,
                "enum": codes,
                "x-enum-labels": labels,
                "default": Category::default().code(),
            },
            "text": {
                "type": "string",
                "title": texts.description,
                "description": texts.description_hint,
                "maxLength": crate::store::COMMENT_MAX,
                "x-multiline": true,
            },
        },
        "required": ["category"],
    })
}

/// Message after reporting (`joined` = someone already reported the same problem).
pub fn reported(locale: Locale, id: u32, joined: bool) -> String {
    match (locale, joined) {
        (Locale::Cs, false) => {
            format!("Díky, problém je nahlášený (#{id}). Průběh uvidíte v Hlášeních.")
        }
        (Locale::Cs, true) => {
            format!("Tento problém už někdo nahlásil (#{id}), přidali jsme vás k hlášení.")
        }
        (Locale::Sk, false) => {
            format!("Vďaka, problém je nahlásený (#{id}). Priebeh uvidíte v Hláseniach.")
        }
        (Locale::Sk, true) => {
            format!("Tento problém už niekto nahlásil (#{id}), pridali sme vás k hláseniu.")
        }
        (Locale::En, false) => {
            format!("Thanks, the problem was reported (#{id}). Follow it under Reports.")
        }
        (Locale::En, true) => {
            format!("Someone already reported this problem (#{id}), you were added to the report.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::store::tests::{episode, now, user};

    fn u(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn report() -> Report {
        let mut s = Store::default();
        s.create(user(1, false), episode(5), Category::Audio, "nesedí", now())
            .unwrap();
        s.create(user(2, false), episode(5), Category::Audio, "", now())
            .unwrap();
        s.comment(user(3, false), 1, "u mě ok", now()).unwrap();
        s.get(1).unwrap().clone()
    }

    #[test]
    fn who_gets_what() {
        let mut r = report();
        assert_eq!(
            recipients(Change::Created, &r),
            (vec![], Some(MANAGE.into()))
        );
        assert_eq!(
            recipients(Change::Commented, &r),
            (vec![u(1), u(2), u(3)], Some(MANAGE.into()))
        );
        r.assignee = Some(u(9));
        assert_eq!(
            recipients(Change::Commented, &r),
            (vec![u(1), u(2), u(3), u(9)], None)
        );
        assert_eq!(recipients(Change::Resolved, &r), (vec![u(1), u(2)], None));
        assert_eq!(
            recipients(Change::FileAdded, &r),
            (vec![u(1), u(2), u(9)], None)
        );
    }

    #[test]
    fn texts_and_actor_left_out() {
        let r = report();
        let n = build(
            Locale::Cs,
            Change::Dismissed,
            &r,
            Some(u(9)),
            "Petr",
            "Soubor je v pořádku",
            link(1),
        );
        assert_eq!(n.title, "Hlášení zamítnuto: Expanze S01E02 – Pilot");
        assert_eq!(
            n.body.as_deref(),
            Some("Zvuk – zamítl(a) Petr.\nSoubor je v pořádku")
        );
        assert_eq!(n.except, vec![u(9)]);
        assert_eq!(n.link.as_deref(), Some("/plugins/reports/reports?id=1"));
        let (title, body) = message(Locale::En, Change::Created, &r, "jan", "");
        assert_eq!(title, "Problem reported: Expanze S01E02 – Pilot");
        assert_eq!(body.as_deref(), Some("jan reports: Sound."));
    }

    #[test]
    fn action_form_lists_all_categories() {
        let schema = action_schema(Locale::Cs);
        let category = &schema["properties"]["category"];
        assert_eq!(
            category["enum"].as_array().unwrap().len(),
            Category::ALL.len()
        );
        assert_eq!(category["x-enum-labels"][2], "Titulky");
        assert_eq!(category["default"], "other");
    }

    #[test]
    fn locale_from_setting() {
        assert_eq!(Locale::parse(Some("cs")), Locale::Cs);
        assert_eq!(Locale::parse(Some("sk-SK")), Locale::Sk);
        assert_eq!(Locale::parse(Some("de")), Locale::En);
        assert_eq!(Locale::parse(None), Locale::En);
    }
}
