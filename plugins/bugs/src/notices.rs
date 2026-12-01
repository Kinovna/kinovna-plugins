//! Bug notifications: to whom and what (no I/O, so it can be tested). Texts are in the language
//! of the server UI (there can be several recipients); the caller fills in user names.

use kinovna_plugin_sdk::Notify;
use uuid::Uuid;

use crate::MANAGE;
use crate::store::{Bug, Kind, Platform, Status};

/// What happened (recipients and text depend on it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Created,
    Commented,
    /// `@name` mention in a comment (only the mentioned users receive it).
    Mentioned(Vec<Uuid>),
    Taken,
    /// New status on platforms.
    Status(Vec<Platform>, Status),
}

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

/// Plugin page with the bug open.
pub fn link(id: u32) -> String {
    format!("/plugins/bugs/bugs?id={id}")
}

/// Recipients: (users, permissions). The one who did the action and anyone who muted the thread are
/// excluded separately (`build`).
pub fn recipients(change: &Change, bug: &Bug) -> (Vec<Uuid>, Option<String>) {
    match change {
        // developers see a new bug
        Change::Created => (Vec::new(), Some(MANAGE.into())),
        // until someone handles it, developers also get comments
        Change::Commented => (
            bug.followers(),
            bug.assignee.is_none().then(|| MANAGE.into()),
        ),
        Change::Mentioned(users) => (users.clone(), None),
        Change::Taken | Change::Status(..) => (bug.followers(), None),
    }
}

/// Status name; for features and changes "done / won't be done" instead of "fixed / won't fix".
pub fn status_name(locale: Locale, kind: Kind, status: Status) -> &'static str {
    use Locale::*;
    use Status::*;
    let bug = kind == Kind::Bug;
    match (locale, status, bug) {
        (Cs, Open, _) => "otevřená",
        (Cs, InProgress, true) => "opravuje se",
        (Cs, InProgress, false) => "dělá se",
        (Cs, Fixed, true) => "opravená",
        (Cs, Fixed, false) => "hotová",
        (Cs, WontFix, true) => "neopraví se",
        (Cs, WontFix, false) => "nebude se dělat",
        (Sk, Open, _) => "otvorená",
        (Sk, InProgress, true) => "opravuje sa",
        (Sk, InProgress, false) => "robí sa",
        (Sk, Fixed, true) => "opravená",
        (Sk, Fixed, false) => "hotová",
        (Sk, WontFix, true) => "neopraví sa",
        (Sk, WontFix, false) => "nebude sa robiť",
        (En, Open, _) => "open",
        (En, InProgress, _) => "in progress",
        (En, Fixed, true) => "fixed",
        (En, Fixed, false) => "done",
        (En, WontFix, true) => "won't fix",
        (En, WontFix, false) => "won't do",
    }
}

/// Entry kind: (title "New …", sentence subject "reports …").
fn kind_words(locale: Locale, kind: Kind) -> (&'static str, &'static str) {
    use Kind::*;
    use Locale::*;
    match (locale, kind) {
        (Cs, Bug) => ("Nová chyba", "chybu"),
        (Cs, Feature) => ("Nová funkce", "novou funkci"),
        (Cs, Change) => ("Nová změna", "změnu"),
        (Sk, Bug) => ("Nová chyba", "chybu"),
        (Sk, Feature) => ("Nová funkcia", "novú funkciu"),
        (Sk, Change) => ("Nová zmena", "zmenu"),
        (En, Bug) => ("New bug", "a bug"),
        (En, Feature) => ("New feature request", "a new feature"),
        (En, Change) => ("New change request", "a change"),
    }
}

/// Notification title and text. `actor` = name of whoever did the action; `text` = comment,
/// description or reason.
pub fn message(
    locale: Locale,
    change: &Change,
    bug: &Bug,
    actor: &str,
    text: &str,
) -> (String, Option<String>) {
    let title = format!("#{} {}", bug.id, bug.title);
    let text = text.trim();
    let with_text = |line: String| -> Option<String> {
        if text.is_empty() {
            Some(line)
        } else {
            Some(format!("{line}\n{text}"))
        }
    };
    let platforms =
        |list: &[Platform]| list.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ");
    let all = platforms(&bug.platforms.iter().map(|p| p.platform).collect::<Vec<_>>());
    let (new, what) = kind_words(locale, bug.kind);
    use Locale::*;
    match (locale, change) {
        (Cs, Change::Created) => (
            format!("{new}: {title}"),
            with_text(format!("{actor} hlásí {what} ({all}).")),
        ),
        (Sk, Change::Created) => (
            format!("{new}: {title}"),
            with_text(format!("{actor} hlási {what} ({all}).")),
        ),
        (En, Change::Created) => (
            format!("{new}: {title}"),
            with_text(format!("{actor} reports {what} ({all}).")),
        ),
        (Cs, Change::Commented) => (
            format!("Nový komentář: {title}"),
            Some(format!("{actor}: {text}")),
        ),
        (Sk, Change::Commented) => (
            format!("Nový komentár: {title}"),
            Some(format!("{actor}: {text}")),
        ),
        (En, Change::Commented) => (
            format!("New comment: {title}"),
            Some(format!("{actor}: {text}")),
        ),
        (Cs, Change::Mentioned(_)) => (
            format!("Zmínka: {title}"),
            Some(format!("{actor} vás zmínil(a): {text}")),
        ),
        (Sk, Change::Mentioned(_)) => (
            format!("Zmienka: {title}"),
            Some(format!("{actor} vás spomenul(a): {text}")),
        ),
        (En, Change::Mentioned(_)) => (
            format!("Mention: {title}"),
            Some(format!("{actor} mentioned you: {text}")),
        ),
        (Cs, Change::Taken) => (format!("Řeší se: {title}"), Some(format!("Řeší {actor}."))),
        (Sk, Change::Taken) => (
            format!("Rieši sa: {title}"),
            Some(format!("Rieši {actor}.")),
        ),
        (En, Change::Taken) => (
            format!("Being worked on: {title}"),
            Some(format!("{actor} is on it.")),
        ),
        (Cs, Change::Status(list, status)) => (
            format!("Změna stavu: {title}"),
            with_text(format!(
                "{}: {} ({actor}).",
                platforms(list),
                status_name(locale, bug.kind, *status)
            )),
        ),
        (Sk, Change::Status(list, status)) => (
            format!("Zmena stavu: {title}"),
            with_text(format!(
                "{}: {} ({actor}).",
                platforms(list),
                status_name(locale, bug.kind, *status)
            )),
        ),
        (En, Change::Status(list, status)) => (
            format!("Status changed: {title}"),
            with_text(format!(
                "{}: {} ({actor}).",
                platforms(list),
                status_name(locale, bug.kind, *status)
            )),
        ),
    }
}

/// The whole notification; skipped for `actor_id`, muted users (mentions still arrive) and `except`
/// (e.g. mentioned users who got a special notification).
pub fn build(
    locale: Locale,
    change: &Change,
    bug: &Bug,
    actor_id: Uuid,
    actor: &str,
    text: &str,
    except: &[Uuid],
) -> Notify {
    let (users, permission) = recipients(change, bug);
    let (title, body) = message(locale, change, bug, actor, text);
    let mut skip = vec![actor_id];
    skip.extend(except);
    if !matches!(change, Change::Mentioned(_)) {
        skip.extend(&bug.muted);
    }
    Notify {
        users,
        permission,
        except: skip,
        title,
        body,
        link: Some(link(bug.id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Platform::*;
    use crate::store::tests::{fields, now, user};
    use crate::store::{Message, Store};

    fn u(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn bug() -> Bug {
        let mut s = Store::default();
        let id = s
            .create(
                user(1, false),
                &fields(&[Web, Tizen]),
                Message::text("padá"),
                now(),
            )
            .unwrap();
        s.affect(user(2, false), id, true).unwrap();
        s.comment(user(3, false), id, Message::text("u mě ok"), now())
            .unwrap();
        s.get(id).unwrap().clone()
    }

    #[test]
    fn who_gets_what() {
        let mut b = bug();
        assert_eq!(
            recipients(&Change::Created, &b),
            (vec![], Some(MANAGE.into()))
        );
        assert_eq!(
            recipients(&Change::Commented, &b),
            (vec![u(1), u(2), u(3)], Some(MANAGE.into()))
        );
        b.assignee = Some(u(9));
        assert_eq!(
            recipients(&Change::Commented, &b),
            (vec![u(1), u(2), u(3), u(9)], None)
        );
        assert_eq!(
            recipients(&Change::Status(vec![Web], Status::Fixed), &b),
            (vec![u(1), u(2), u(3), u(9)], None)
        );
        // muted user gets no comments (not even via permission), but gets mentions
        b.muted.push(u(2));
        let n = build(Locale::En, &Change::Commented, &b, u(3), "x", "y", &[u(1)]);
        assert_eq!(n.users, vec![u(1), u(3), u(9)]);
        assert_eq!(n.except, vec![u(3), u(1), u(2)]);
        let n = build(
            Locale::En,
            &Change::Mentioned(vec![u(2)]),
            &b,
            u(3),
            "x",
            "y",
            &[],
        );
        assert_eq!((n.users, n.except), (vec![u(2)], vec![u(3)]));
    }

    #[test]
    fn texts() {
        let b = bug();
        let n = build(
            Locale::Cs,
            &Change::Status(vec![Web, Tizen], Status::WontFix),
            &b,
            u(9),
            "Petr",
            "starý engine",
            &[],
        );
        assert_eq!(n.title, "Změna stavu: #1 Přehrávač spadne po přetočení");
        assert_eq!(
            n.body.as_deref(),
            Some("Web, Tizen: neopraví se (Petr).\nstarý engine")
        );
        assert_eq!(n.except, vec![u(9)]);
        assert_eq!(n.link.as_deref(), Some("/plugins/bugs/bugs?id=1"));
        let (title, body) = message(Locale::En, &Change::Created, &b, "eva", "");
        assert_eq!(title, "New bug: #1 Přehrávač spadne po přetočení");
        assert_eq!(body.as_deref(), Some("eva reports a bug (Web, Tizen)."));
        let mut feature = b.clone();
        feature.kind = Kind::Feature;
        let (title, body) = message(Locale::Cs, &Change::Created, &feature, "Eva", "");
        assert_eq!(title, "Nová funkce: #1 Přehrávač spadne po přetočení");
        assert_eq!(
            body.as_deref(),
            Some("Eva hlásí novou funkci (Web, Tizen).")
        );
        let (_, body) = message(
            Locale::Cs,
            &Change::Status(vec![Web], Status::Fixed),
            &feature,
            "Petr",
            "",
        );
        assert_eq!(body.as_deref(), Some("Web: hotová (Petr)."));
    }

    #[test]
    fn locale_from_setting() {
        assert_eq!(Locale::parse(Some("sk-SK")), Locale::Sk);
        assert_eq!(Locale::parse(Some("de")), Locale::En);
    }
}
