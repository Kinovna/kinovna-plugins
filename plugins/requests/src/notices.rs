//! Request notifications: to whom (no I/O, so it can be tested) and with what text.
//!
//! Texts are in the server UI language (there can be several recipients, each different); user
//! names are filled in by the caller.

use kinovna_plugin_sdk::Notify;
use uuid::Uuid;

use crate::MANAGE;
use crate::store::{Kind, Request};

/// What happened (recipients and text depend on it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Created,
    Commented,
    Taken,
    Done,
    Rejected,
    Reopened,
    /// The title was added to the library (the request closed itself).
    Available,
}

/// Text language (the server's `general.ui_language`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Cs,
    Sk,
    En,
}

impl Lang {
    pub fn parse(code: Option<&str>) -> Self {
        match code.map(|c| c.split(['-', '_']).next().unwrap_or(c)) {
            Some("cs") => Self::Cs,
            Some("sk") => Self::Sk,
            _ => Self::En,
        }
    }
}

/// Plugin page with the request open.
pub fn link(id: u32) -> String {
    format!("/plugins/requests/requests?id={id}")
}

/// Who cares about the title: the author and whoever joined.
fn wanting(request: &Request) -> Vec<Uuid> {
    let mut users = vec![request.created_by];
    users.extend(&request.voters);
    users
}

/// Thread participants: the author, those who joined, the operator and whoever commented.
fn participants(request: &Request) -> Vec<Uuid> {
    let mut users = wanting(request);
    users.extend(request.assignee);
    users.extend(request.comments.iter().filter_map(|c| c.user_id));
    users.sort();
    users.dedup();
    users
}

/// Recipients: (users, permissions). Whoever did the action is excluded separately (`except`).
pub fn recipients(change: Change, request: &Request) -> (Vec<Uuid>, Option<String>) {
    match change {
        // operators see a new request
        Change::Created => (Vec::new(), Some(MANAGE.into())),
        // until someone processes it, operators also get comments
        Change::Commented => (
            participants(request),
            request.assignee.is_none().then(|| MANAGE.into()),
        ),
        Change::Taken | Change::Done | Change::Rejected | Change::Reopened => {
            (wanting(request), None)
        }
        Change::Available => {
            let mut users = wanting(request);
            users.extend(request.assignee);
            (users, None)
        }
    }
}

fn kind_word(lang: Lang, kind: Kind) -> &'static str {
    match (lang, kind) {
        (Lang::Cs, Kind::Movie) => "film",
        (Lang::Cs, Kind::Series) => "seriál",
        (Lang::Sk, Kind::Movie) => "film",
        (Lang::Sk, Kind::Series) => "seriál",
        (Lang::En, Kind::Movie) => "movie",
        (Lang::En, Kind::Series) => "series",
    }
}

/// Notification title and text. `actor` = name of whoever did the action; `text` = comment,
/// note or reason.
pub fn message(
    lang: Lang,
    change: Change,
    request: &Request,
    actor: &str,
    text: &str,
) -> (String, Option<String>) {
    let title = &request.title.title;
    let kind = kind_word(lang, request.title.kind);
    let text = text.trim();
    let with_text = |line: String| -> Option<String> {
        if text.is_empty() {
            Some(line)
        } else {
            Some(format!("{line}\n{text}"))
        }
    };
    use Change::*;
    use Lang::*;
    match (lang, change) {
        (Cs, Created) => (
            format!("Nový požadavek: {title}"),
            with_text(format!("{actor} žádá o {kind}.")),
        ),
        (Sk, Created) => (
            format!("Nová požiadavka: {title}"),
            with_text(format!("{actor} žiada o {kind}.")),
        ),
        (En, Created) => (
            format!("New request: {title}"),
            with_text(format!("{actor} requests the {kind}.")),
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
            format!("Požadavek se zpracovává: {title}"),
            Some(format!("Zpracovává ho {actor}.")),
        ),
        (Sk, Taken) => (
            format!("Požiadavka sa spracúva: {title}"),
            Some(format!("Spracúva ju {actor}.")),
        ),
        (En, Taken) => (
            format!("Request in progress: {title}"),
            Some(format!("{actor} is handling it.")),
        ),
        (Cs, Done) => (
            format!("Požadavek vyřízen: {title}"),
            with_text(format!("Vyřídil(a) {actor}.")),
        ),
        (Sk, Done) => (
            format!("Požiadavka vybavená: {title}"),
            with_text(format!("Vybavil(a) {actor}.")),
        ),
        (En, Done) => (
            format!("Request done: {title}"),
            with_text(format!("Done by {actor}.")),
        ),
        (Cs, Rejected) => (
            format!("Požadavek zamítnut: {title}"),
            with_text(format!("Zamítl(a) {actor}.")),
        ),
        (Sk, Rejected) => (
            format!("Požiadavka zamietnutá: {title}"),
            with_text(format!("Zamietol(a) {actor}.")),
        ),
        (En, Rejected) => (
            format!("Request rejected: {title}"),
            with_text(format!("Rejected by {actor}.")),
        ),
        (Cs, Reopened) => (
            format!("Požadavek znovu otevřen: {title}"),
            Some(format!("Otevřel(a) {actor}.")),
        ),
        (Sk, Reopened) => (
            format!("Požiadavka znovu otvorená: {title}"),
            Some(format!("Otvoril(a) {actor}.")),
        ),
        (En, Reopened) => (
            format!("Request reopened: {title}"),
            Some(format!("Reopened by {actor}.")),
        ),
        (Cs, Available) => (
            format!("{title} je v knihovně"),
            Some(format!("Požadovaný {kind} přibyl, můžete se dívat.")),
        ),
        (Sk, Available) => (
            format!("{title} je v knižnici"),
            Some(format!("Požadovaný {kind} pribudol, môžete pozerať.")),
        ),
        (En, Available) => (
            format!("{title} is in the library"),
            Some(format!("The requested {kind} has arrived, enjoy.")),
        ),
    }
}

/// The whole notification; `actor_id` does not get it.
pub fn build(
    lang: Lang,
    change: Change,
    request: &Request,
    actor_id: Option<Uuid>,
    actor: &str,
    text: &str,
    link: String,
) -> Notify {
    let (users, permission) = recipients(change, request);
    let (title, body) = message(lang, change, request, actor, text);
    Notify {
        users,
        permission,
        except: actor_id.into_iter().collect(),
        title,
        body,
        link: Some(link),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Actor, Store, Title};
    use time::OffsetDateTime;

    fn u(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn request() -> Request {
        let mut s = Store::default();
        let now = OffsetDateTime::UNIX_EPOCH;
        let title = Title {
            kind: Kind::Series,
            tmdb_id: 7,
            title: "Expanze".into(),
            original_title: None,
            year: None,
            poster: None,
            overview: None,
        };
        let jan = Actor {
            user_id: u(1),
            manager: false,
        };
        s.create(jan, title.clone(), "prosím", now).unwrap();
        s.create(
            Actor {
                user_id: u(2),
                manager: false,
            },
            title,
            "",
            now,
        )
        .unwrap();
        s.comment(
            Actor {
                user_id: u(3),
                manager: false,
            },
            1,
            "taky",
            now,
        )
        .unwrap();
        s.get(1).unwrap().clone()
    }

    #[test]
    fn who_gets_what() {
        let mut r = request();
        assert_eq!(
            recipients(Change::Created, &r),
            (vec![], Some(MANAGE.into()))
        );
        // without an operator, operators see the comments too
        assert_eq!(
            recipients(Change::Commented, &r),
            (vec![u(1), u(2), u(3)], Some(MANAGE.into()))
        );
        r.assignee = Some(u(9));
        assert_eq!(
            recipients(Change::Commented, &r),
            (vec![u(1), u(2), u(3), u(9)], None)
        );
        assert_eq!(recipients(Change::Done, &r), (vec![u(1), u(2)], None));
        assert_eq!(
            recipients(Change::Available, &r),
            (vec![u(1), u(2), u(9)], None)
        );
    }

    #[test]
    fn texts_and_actor_left_out() {
        let r = request();
        let n = build(
            Lang::Cs,
            Change::Rejected,
            &r,
            Some(u(9)),
            "Petr",
            "Není dostupné",
            link(1),
        );
        assert_eq!(n.title, "Požadavek zamítnut: Expanze");
        assert_eq!(n.body.as_deref(), Some("Zamítl(a) Petr.\nNení dostupné"));
        assert_eq!(n.except, vec![u(9)]);
        assert_eq!(n.link.as_deref(), Some("/plugins/requests/requests?id=1"));
        let (title, body) = message(Lang::Cs, Change::Available, &r, "", "");
        assert_eq!(title, "Expanze je v knihovně");
        assert_eq!(
            body.as_deref(),
            Some("Požadovaný seriál přibyl, můžete se dívat.")
        );
        let (title, _) = message(Lang::En, Change::Created, &r, "jan", "");
        assert_eq!(title, "New request: Expanze");
    }

    #[test]
    fn language_from_setting() {
        assert_eq!(Lang::parse(Some("cs")), Lang::Cs);
        assert_eq!(Lang::parse(Some("sk-SK")), Lang::Sk);
        assert_eq!(Lang::parse(Some("de")), Lang::En);
        assert_eq!(Lang::parse(None), Lang::En);
    }
}
