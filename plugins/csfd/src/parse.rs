//! Parsing csfd.cz pages: search results, title overview, episode list and creator biography.
//!
//! Selectors follow the website structure (and the node-csfd-api library, MIT). Whatever is missing on the page stays
//! empty; a website change shows up as missing data, not a crash.

use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;

/// Selector from a constant (tests guard its validity).
fn sel(css: &str) -> Selector {
    Selector::parse(css).unwrap_or_else(|_| panic!("invalid selector {css}"))
}

/// Element text: whitespace and line breaks collapsed.
fn text(el: ElementRef<'_>) -> String {
    squash(&el.text().collect::<String>())
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn non_empty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

/// Numeric ID from a link `/film/4570-pelisky/prehled/` (for an episode the last one: `/film/1-x/2-y/`).
pub fn last_id(href: &str) -> Option<String> {
    href.split('/')
        .filter_map(|part| {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            let rest = &part[digits.len()..];
            (!digits.is_empty() && (rest.is_empty() || rest.starts_with('-'))).then_some(digits)
        })
        .next_back()
}

/// First four-digit year in the text.
fn year_in(s: &str) -> Option<u16> {
    let bytes = s.as_bytes();
    (0..bytes.len().saturating_sub(3)).find_map(|i| {
        let w = &s.get(i..i + 4)?;
        let boundary = |j: usize| bytes.get(j).is_none_or(|b| !b.is_ascii_digit());
        (w.bytes().all(|b| b.is_ascii_digit()) && (i == 0 || boundary(i - 1)) && boundary(i + 4))
            .then(|| w.parse().ok())
            .flatten()
            .filter(|y| (1870..=2100).contains(y))
    })
}

/// Image from the ČSFD CDN at the given width (`//image.pmgstatic.com/cache/resized/w140/files/...`).
fn image_url(src: &str, width: &str) -> Option<String> {
    let src = src.trim();
    if src.is_empty() || src.starts_with("data:") {
        return None;
    }
    let absolute = if let Some(rest) = src.strip_prefix("//") {
        format!("https://{rest}")
    } else if src.starts_with("http") {
        src.to_owned()
    } else {
        return None;
    };
    let path_start = absolute.find("/files/")?;
    let host_end = absolute[8..].find('/').map(|i| i + 8)?;
    let file = absolute[path_start..].split('?').next()?.to_owned();
    Some(format!(
        "{}/cache/resized/{width}{file}",
        &absolute[..host_end]
    ))
}

/// Search result.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub id: String,
    pub title: String,
    pub year: Option<u16>,
    /// Kind qualifier from the result (`TV film`, `seriál`, `epizoda`...), `None` for a movie without a qualifier.
    pub subtype: Option<String>,
    pub poster_url: Option<String>,
    /// `Česko, Komedie / Drama`
    pub summary: Option<String>,
    /// The other name the query matched (`(American Chimpanzee)` under „Americký šimpanz“), usually the original.
    pub other_name: Option<String>,
}

/// Search results: movies (`series == false`) or series.
pub fn search(html: &str, series: bool) -> Vec<Found> {
    let doc = Html::parse_document(html);
    let box_sel = sel(if series {
        ".main-series article"
    } else {
        ".main-movies article"
    });
    let name = sel(".film-title-name");
    let info = sel(".film-title-info .info");
    let img = sel(".article-img img");
    let origins = sel(".film-origins-genres .info");
    let other = sel(".search-name");
    doc.select(&box_sel)
        .filter_map(|article| {
            let link = article.select(&name).next()?;
            let id = last_id(link.value().attr("href")?)?;
            let infos: Vec<String> = article.select(&info).map(text).collect();
            let year = infos.first().and_then(|y| year_in(y));
            let subtype = infos
                .get(1)
                .map(|s| s.trim_matches(['(', ')']).trim().to_owned())
                .filter(|s| !s.is_empty());
            Some(Found {
                id,
                title: non_empty(text(link))?,
                year,
                subtype,
                poster_url: article
                    .select(&img)
                    .next()
                    .and_then(|i| i.value().attr("src"))
                    .and_then(|src| image_url(src, "w420")),
                summary: article
                    .select(&origins)
                    .next()
                    .map(text)
                    .and_then(non_empty),
                other_name: article
                    .select(&other)
                    .next()
                    .map(|n| {
                        let t = text(n);
                        let t = t.trim();
                        t.strip_prefix('(')
                            .and_then(|s| s.strip_suffix(')'))
                            .unwrap_or(t)
                            .trim()
                            .to_owned()
                    })
                    .and_then(non_empty),
            })
        })
        .collect()
}

#[derive(Deserialize, Default)]
struct LdRating {
    #[serde(rename = "ratingValue")]
    value: Option<f64>,
    #[serde(rename = "ratingCount")]
    count: Option<u64>,
}

#[derive(Deserialize, Default)]
struct LdMovie {
    name: Option<String>,
    duration: Option<String>,
    #[serde(rename = "dateCreated")]
    date_created: Option<String>,
    #[serde(rename = "aggregateRating")]
    rating: Option<LdRating>,
    image: Option<String>,
}

#[derive(Deserialize, Default)]
struct LdPlace {
    name: Option<String>,
}

#[derive(Deserialize, Default)]
struct LdPerson {
    name: Option<String>,
    #[serde(rename = "birthDate")]
    birth: Option<String>,
    #[serde(rename = "deathDate")]
    death: Option<String>,
    #[serde(rename = "birthPlace")]
    place: Option<LdPlace>,
    image: Option<String>,
}

/// JSON-LD of the page (schema.org), the first block that can be read as `T`.
fn json_ld<T: for<'de> Deserialize<'de>>(doc: &Html) -> Option<T> {
    doc.select(&sel(r#"script[type="application/ld+json"]"#))
        .find_map(|s| serde_json::from_str(&s.text().collect::<String>()).ok())
}

/// `PT116M`, `PT1H56M` → minuty.
fn iso_minutes(d: &str) -> Option<u16> {
    let rest = d.strip_prefix("PT")?;
    let (mut total, mut num) = (0u32, String::new());
    for c in rest.chars() {
        match c {
            '0'..='9' => num.push(c),
            'H' => total += num.drain(..).as_str().parse::<u32>().ok()? * 60,
            'M' => total += num.drain(..).as_str().parse::<u32>().ok()?,
            'S' => num.clear(),
            _ => return None,
        }
    }
    u16::try_from(total).ok().filter(|m| *m > 0)
}

/// Title creators in a group (`Režie`, `Hrají`...).
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
}

/// Title overview.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Title {
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub runtime_minutes: Option<u16>,
    pub genres: Vec<String>,
    pub countries: Vec<String>,
    pub plot: Option<String>,
    pub poster_url: Option<String>,
    /// ČSFD rating 0-100 % and the number of ratings.
    pub rating_percent: Option<f32>,
    pub rating_votes: Option<u32>,
    /// Creator groups in page order: (`Režie`, people).
    pub creators: Vec<(String, Vec<Person>)>,
    /// The page has a list of seasons or episodes (a series).
    pub has_episodes: bool,
    /// Kind from the header (`seriál`, `pořad`, `série`, `TV film`...), `None` for a movie without a qualifier.
    pub subtype: Option<String>,
}

/// Plot description: the first full text, without the source signature ("(oficiální text distributora)").
fn plot(doc: &Html) -> Option<String> {
    let paragraph = sel(".body--plots .plot-full p, .body--plots .plot-preview p");
    let source = sel(".span-more-small");
    let p = doc.select(&paragraph).next()?;
    let mut out = String::new();
    for node in p.descendants() {
        if let Some(t) = node.value().as_text() {
            let inside_source = node
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|a| source.matches(&a));
            if !inside_source {
                out.push_str(t);
            }
        } else if let Some(el) = node.value().as_element()
            && el.name() == "br"
        {
            out.push('\n');
        }
    }
    let lines: Vec<String> = out.lines().map(squash).filter(|l| !l.is_empty()).collect();
    non_empty(lines.join("\n"))
}

pub fn title(html: &str) -> Option<Title> {
    let doc = Html::parse_document(html);
    let ld: LdMovie = json_ld(&doc).unwrap_or_default();
    let h1 = doc
        .select(&sel(".film-header-name h1"))
        .next()
        .map(text)
        .and_then(non_empty);
    let name = h1.or(ld.name.clone()).map(|n| squash(&n))?;

    // `Česko / Dánsko <bullet> <span>1999 <bullet></span> 116 min`: countries are the first text
    let origin = doc.select(&sel(".origin")).next();
    let origin_text = origin.map(text).unwrap_or_default();
    let countries: Vec<String> = origin
        .and_then(|o| {
            o.children()
                .find_map(|n| n.value().as_text().map(|t| t.to_string()))
        })
        .unwrap_or_default()
        .split('/')
        .map(squash)
        .filter(|c| !c.is_empty() && year_in(c).is_none() && !c.contains("min"))
        .collect();
    let has_episodes = doc.select(&sel(".film-episodes-list")).next().is_some();
    // `(pořad)` → `pořad`
    let subtype = doc
        .select(&sel(".film-header-name .type"))
        .next()
        .map(text)
        .map(|t| squash(t.trim_matches(|c: char| c == '(' || c == ')' || c.is_whitespace())))
        .and_then(non_empty);
    // series: episode length from "(Minutáž: 37–48 min)", not the sum of all episodes
    let runtime_minutes = if has_episodes {
        episode_minutes(&origin_text)
    } else {
        ld.duration
            .as_deref()
            .and_then(iso_minutes)
            .or_else(|| origin_minutes(&origin_text))
    };

    // original title = title in the country of origin (first country), otherwise none
    let names = sel(".film-names li");
    let flag = sel("img.flag");
    let original_title = countries.first().and_then(|country| {
        doc.select(&names).find_map(|li| {
            let alt = li.select(&flag).next()?.value().attr("alt")?;
            let own: String = li
                .children()
                .filter_map(|n| n.value().as_text().map(|t| t.to_string()))
                .collect();
            (alt == country).then(|| squash(&own)).and_then(non_empty)
        })
    });

    let rating = ld.rating.unwrap_or_default();
    Some(Title {
        original_title: original_title.filter(|o| o != &name),
        title: name,
        year: ld
            .date_created
            .as_deref()
            .and_then(year_in)
            .or_else(|| year_in(&origin_text)),
        runtime_minutes,
        genres: doc
            .select(&sel(".genres a"))
            .map(text)
            .filter(|g| !g.is_empty())
            .collect(),
        countries,
        plot: plot(&doc),
        poster_url: doc
            .select(&sel(".film-posters img"))
            .next()
            .filter(|i| !i.value().classes().any(|c| c == "empty-image"))
            .and_then(|i| i.value().attr("src"))
            .and_then(|src| image_url(src, "w1080"))
            .or_else(|| ld.image.as_deref().and_then(|src| image_url(src, "w1080"))),
        rating_percent: rating
            .value
            .filter(|v| (0.0..=100.0).contains(v))
            .map(|v| v as f32),
        rating_votes: rating.count.and_then(|c| u32::try_from(c).ok()),
        creators: creators(&doc),
        has_episodes,
        subtype,
    })
}

/// Episode length of a series: `(Minutáž: 37–48 min)` → average, `(Minutáž: 45 min)` → 45.
fn episode_minutes(s: &str) -> Option<u16> {
    let rest = &s[s.find("Minutáž:")? + "Minutáž:".len()..];
    let range = rest.split("min").next()?;
    let numbers: Vec<u32> = range
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect();
    let (first, last) = (*numbers.first()?, *numbers.last()?);
    u16::try_from((first + last).div_ceil(2))
        .ok()
        .filter(|m| *m > 0)
}

/// `116 min`, `2 h 5 min` from the origin line.
fn origin_minutes(s: &str) -> Option<u16> {
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut total = 0u32;
    for pair in words.windows(2) {
        let n = pair[0].trim_matches(|c: char| !c.is_ascii_digit());
        if let Ok(n) = n.parse::<u32>() {
            match pair[1] {
                "h" => total += n * 60,
                w if w.starts_with("min") => total += n,
                _ => {}
            }
        }
    }
    u16::try_from(total).ok().filter(|m| *m > 0)
}

fn creators(doc: &Html) -> Vec<(String, Vec<Person>)> {
    let group = sel(".creators > div");
    let label = sel("h4");
    let link = sel(r#"a[href*="/tvurce/"]"#);
    doc.select(&group)
        .filter_map(|g| {
            let name = text(g.select(&label).next()?);
            let name = name.trim_end_matches(':').trim().to_owned();
            let people: Vec<Person> = g
                .select(&link)
                .filter_map(|a| {
                    Some(Person {
                        id: last_id(a.value().attr("href")?)?,
                        name: non_empty(text(a))?,
                    })
                })
                .collect();
            (!people.is_empty()).then_some((name, people))
        })
        .collect()
}

/// Episode from the episode list.
#[derive(Debug, Clone, PartialEq)]
pub struct Episode {
    pub season: u16,
    pub number: u16,
    pub title: String,
}

/// Episode list (`/epizody/`): episodes in order, season names (number → `Série 1`) and the link to
/// the next page.
#[derive(Debug, Default, PartialEq)]
pub struct Episodes {
    pub episodes: Vec<Episode>,
    pub seasons: Vec<(u16, String)>,
    pub next_page: Option<String>,
}

/// `(S01E02)` → (1, 2); `(E05)` (series without seasons) → (1, 5).
fn episode_code(s: &str) -> Option<(u16, u16)> {
    let code = s.trim().trim_matches(['(', ')']).trim();
    let (season, episode) = match code.strip_prefix('S') {
        Some(rest) => {
            let (s, e) = rest.split_once('E')?;
            (s.parse().ok()?, e.parse().ok()?)
        }
        None => (1, code.strip_prefix('E')?.parse().ok()?),
    };
    (episode > 0).then_some((season, episode))
}

pub fn episodes(html: &str) -> Episodes {
    let doc = Html::parse_document(html);
    let content = sel(".tab-content");
    let heading = sel(".film-title-inline");
    let name = sel(".film-title-name");
    let info = sel(".film-title-info .info");
    let mut out = Episodes::default();
    let Some(tab) = doc.select(&content).next() else {
        return out;
    };
    let mut pending_season: Option<String> = None;
    for h in tab.select(&heading) {
        let Some(link) = h.select(&name).next() else {
            continue;
        };
        let title = text(link);
        match h.select(&info).next().and_then(|i| episode_code(&text(i))) {
            Some((season, number)) => {
                if let Some(season_title) = pending_season.take()
                    && !out.seasons.iter().any(|(n, _)| *n == season)
                {
                    out.seasons.push((season, season_title));
                }
                out.episodes.push(Episode {
                    season,
                    number,
                    title,
                });
            }
            // season heading (`Série 1`) before its episodes
            None => pending_season = non_empty(title),
        }
    }
    out.next_page = doc
        .select(&sel(".updated-pagination a.page-next"))
        .next()
        .and_then(|a| a.value().attr("href"))
        .map(str::to_owned);
    out
}

/// Creator (biography page).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Creator {
    pub name: String,
    pub biography: Option<String>,
    pub birthday: Option<String>,
    pub deathday: Option<String>,
    pub place_of_birth: Option<String>,
    pub photo_url: Option<String>,
}

/// `YYYY-MM-DD` from JSON-LD, otherwise nothing.
fn iso_date(s: Option<String>) -> Option<String> {
    s.filter(|d| d.len() >= 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-')
        .map(|d| d[..10].to_owned())
}

pub fn creator(html: &str) -> Option<Creator> {
    let doc = Html::parse_document(html);
    let ld: LdPerson = json_ld(&doc).unwrap_or_default();
    let name = ld
        .name
        .clone()
        .map(|n| squash(&n))
        .and_then(non_empty)
        .or_else(|| {
            doc.select(&sel(".creator-profile h1"))
                .next()
                .map(text)
                .and_then(non_empty)
        })?;
    let paragraphs = sel(".tab-content .article-content p");
    let more = sel(".span-more-small");
    let biography = doc
        .select(&sel(".tab-content .article-content"))
        .next()
        .map(|content| {
            content
                .select(&paragraphs)
                .map(|p| {
                    let own: String = p
                        .descendants()
                        .filter_map(|n| {
                            let t = n.value().as_text()?;
                            let in_more = n
                                .ancestors()
                                .filter_map(ElementRef::wrap)
                                .any(|a| more.matches(&a));
                            (!in_more).then(|| t.to_string())
                        })
                        .collect();
                    squash(&own)
                })
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .and_then(non_empty);
    Some(Creator {
        name,
        biography,
        birthday: iso_date(ld.birth),
        deathday: iso_date(ld.death),
        place_of_birth: ld.place.and_then(|p| p.name).map(|p| squash(&p)),
        photo_url: ld.image.as_deref().and_then(|src| image_url(src, "w420")),
    })
}

/// Anti-bot protection page (Anubis) instead of content.
pub fn is_challenge(html: &str) -> bool {
    html.contains("id=\"anubis_challenge\"") || html.contains("/.within.website/x/cmd/anubis/")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = r#"<html><body>
<div class="box main-movies"><div id="snippet--containerFilms">
<article class="article article-poster-50">
	<figure class="article-img"><a href="/film/4570-pelisky/prehled/" title="Pelíšky">
		<img src="//image.pmgstatic.com/cache/resized/w60h85/files/images/film/posters/165/059/165059101_56d52a.jpg" alt="Pelíšky"></a></figure>
	<div class="article-content"><header class="article-header">
<h3 class="film-title-nooverflow"><i class="icon icon-rounded-square red"></i><a href="/film/4570-pelisky/prehled/" class="film-title-name">Pelíšky</a> <span class="film-title-info"><span class="info">(1999)</span></span></h3></header>
<p class="film-origins-genres"><span class="info"><span class="info-country">Česko</span>, Komedie / Drama</span></p></div>
</article>
<article class="article article-poster-50">
	<figure class="article-img"><a href="/film/283890-film-o-filmu-pelisky/prehled/">
		<img src="data:image/gif;base64,R0lGOD" class="empty-image"></a></figure>
	<div class="article-content"><header class="article-header">
<h3><a href="/film/283890-film-o-filmu-pelisky/prehled/" class="film-title-name">Film o filmu: Pelíšky</a> <span class="film-title-info"><span class="info">(1999)</span> <span class="info">(TV film)</span></span></h3>			<p class="search-name">(Cosy Dens: Making of)</p>
</header></div>
</article></div></div>
<div class="box main-series"><div id="snippet--containerSeries">
<article class="article"><div class="article-content"><header class="article-header">
<h3><a href="/film/305322-most/prehled/" class="film-title-name">Most</a> <span class="film-title-info"><span class="info">(2011)</span> <span class="info">(seriál)</span></span></h3></header></div></article>
</div></div></body></html>"#;

    const FILM: &str = r#"<html><head>
<script type="application/ld+json">{"@context":"https://schema.org/","@type":"Movie","duration":"PT116M","name":"Pelíšky","dateCreated":"1999","aggregateRating":{"@type":"AggregateRating","worstRating":0,"bestRating":100,"ratingValue":91.15697981125913,"ratingCount":119423},"image":"https://image.pmgstatic.com/cache/resized/w420/files/images/film/posters/165/059/165059101_56d52a.jpg"}</script>
</head><body>
<div class="film-header-name"><h1>
	Pelíšky
</h1>
<ul class="film-names">
<li><img src="x.svg" class="flag" title="angličtina" alt="angličtina"/> Cosy Dens <span class="normal more-name-link"><a class="more">více</a></span></li>
<li class="more-names hidden"><img src="y.svg" class="flag" alt="Slovensko"/> Pelíšky</li>
</ul></div>
<div class="film-posters"><a href="/film/4570-pelisky/galerie/plakaty/"><img src="//image.pmgstatic.com/cache/resized/w140/files/images/film/posters/165/059/165059101_56d52a.jpg"></a></div>
<div class="genres"><a href="/zanry/9-komedie/">Komedie</a> <span class="bullet"></span> <a href="/zanry/2-drama/">Drama</a></div>
<div class="origin">Česko <span class="bullet"></span> <span>1999 <span class="bullet"></span> </span>116 min</div>
<div class="body--plots"><div class="plot-full hidden"><p>
	<strong>Příběhy jedné historické generace.</strong><br />
Děj je zasazen do konce šedesátých let.
<em class="span-more-small">(oficiální text distributora)</em>
</p></div></div>
<div class="creators" id="creators">
<div><h4>Režie:</h4><a href="/tvurce/3195-jan-hrebejk/prehled/">Jan Hřebejk</a></div>
<div><h4>Hrají:</h4><a href="/tvurce/949-miroslav-donutil/prehled/">Miroslav Donutil</a>, <a href="/tvurce/996-jiri-kodet/prehled/">Jiří Kodet</a><span class="more-member-1 hidden">, <a href="/tvurce/29630-michael-beran/prehled/">Michael Beran</a></span></div>
</div>
</body></html>"#;

    const SERIES: &str = r#"<html><body>
<div class="film-header-name"><h1>Most</h1><ul class="film-names">
<li><img class="flag" alt="Švédsko"/> Bron/Broen</li><li><img class="flag" alt="angličtina"/> The Bridge</li></ul></div>
<div class="origin">Švédsko / Dánsko <span class="bullet"></span> <span>(2011–2018) <span class="bullet"></span> </span>36 h 53 min (Minutáž: 57–60 min) </div>
<div class="film-episodes-list"><ul><li><h3 class="film-title-inline"><a href="/film/305322-most/423359-serie-1/prehled/" class="film-title-name">Série 1</a></h3></li></ul></div>
</body></html>"#;

    const EPISODES: &str = r#"<html><body><div class="tab-content movie-profile--tab-episodes">
<div class="update-box-sub-header"><h3 class="film-title-inline"><a href="/film/305322-most/423359-serie-1/prehled/" class="film-title-name">Série 1</a></h3></div>
<table><tr><td><h3 class="film-title-inline"><a href="/film/305322-most/423360-epizoda-1/prehled/" class="film-title-name">Epizoda 1</a><span class="film-title-info"> <span class="info">(S01E01)</span></span></h3></td></tr>
<tr><td><h3 class="film-title-inline"><a href="/film/305322-most/423361-epizoda-2/prehled/" class="film-title-name">Epizoda 2</a><span class="film-title-info"> <span class="info">(S01E02)</span></span></h3></td></tr></table>
<div class="update-box-sub-header"><h3 class="film-title-inline"><a href="/film/305322-most/423370-serie-2/prehled/" class="film-title-name">Série 2</a></h3></div>
<table><tr><td><h3 class="film-title-inline"><a href="/film/305322-most/423371-x/prehled/" class="film-title-name">Epizoda 1</a><span class="film-title-info"> <span class="info">(S02E01)</span></span></h3></td></tr></table>
<div class="updated-pagination updated-pagination-footer"><div class="pagination"><span class="current">1</span>
<a href="/film/305322-most/epizody/?page=2" class="page-next"><span>další</span></a></div></div>
</div></body></html>"#;

    const CREATOR: &str = r##"<html><body><div class="creator-main">
<script type="application/ld+json">{"@context":"https://schema.org/","@type":"Person","name":"Jan Hřebejk","birthDate":"1967-06-27","birthPlace":{"@type":"Place","name":"Praha, Československo"},"image":"https://image.pmgstatic.com/files/images/creator/photos/164/281/164281466_32989c.png"}</script>
<div class="creator-profile"><h1>Jan Hřebejk</h1></div>
<div class="tab-content creator-tab-biographies"><div class="tab-content"><article><div class="article-content article-content-justify">
<p>Narodil se v Praze.</p><p>Zlom v jeho kariéře znamenal rok 1993. <span class="span-more-small">(<a href="#">více</a>)</span></p>
</div></article></div></div></div></body></html>"##;

    #[test]
    fn ids_from_links() {
        assert_eq!(
            last_id("/film/4570-pelisky/prehled/").as_deref(),
            Some("4570")
        );
        assert_eq!(
            last_id("/film/305322-most/423360-epizoda-1/prehled/").as_deref(),
            Some("423360")
        );
        assert_eq!(last_id("/tvurce/3195/prehled/").as_deref(), Some("3195"));
        assert_eq!(last_id("/zanry/x/"), None);
    }

    #[test]
    fn search_results_by_kind() {
        let films = search(SEARCH, false);
        assert_eq!(films.len(), 2);
        assert_eq!(films[0].id, "4570");
        assert_eq!(films[0].title, "Pelíšky");
        assert_eq!(films[0].year, Some(1999));
        assert_eq!(films[0].subtype, None);
        assert_eq!(
            films[0].poster_url.as_deref(),
            Some(
                "https://image.pmgstatic.com/cache/resized/w420/files/images/film/posters/165/059/165059101_56d52a.jpg"
            )
        );
        assert_eq!(films[0].summary.as_deref(), Some("Česko, Komedie / Drama"));
        assert_eq!(films[1].subtype.as_deref(), Some("TV film"));
        assert_eq!(films[1].poster_url, None);
        assert_eq!(films[0].other_name, None);
        assert_eq!(films[1].other_name.as_deref(), Some("Cosy Dens: Making of"));
        let series = search(SEARCH, true);
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].id, "305322");
        assert_eq!(series[0].subtype.as_deref(), Some("seriál"));
    }

    #[test]
    fn film_overview() {
        let t = title(FILM).unwrap();
        assert_eq!(t.title, "Pelíšky");
        assert_eq!(t.original_title, None, "Czech film: original = Czech title");
        assert_eq!(t.year, Some(1999));
        assert_eq!(t.runtime_minutes, Some(116));
        assert_eq!(t.genres, vec!["Komedie", "Drama"]);
        assert_eq!(t.countries, vec!["Česko"]);
        assert_eq!(
            t.plot.as_deref(),
            Some("Příběhy jedné historické generace.\nDěj je zasazen do konce šedesátých let.")
        );
        assert_eq!(
            t.poster_url.as_deref(),
            Some(
                "https://image.pmgstatic.com/cache/resized/w1080/files/images/film/posters/165/059/165059101_56d52a.jpg"
            )
        );
        assert_eq!(t.rating_percent.map(|r| r.round()), Some(91.0));
        assert_eq!(t.rating_votes, Some(119_423));
        assert_eq!(t.creators[0].0, "Režie");
        assert_eq!(t.creators[1].1.len(), 3, "hidden cast members too");
        assert_eq!(t.creators[1].1[2].id, "29630");
        assert!(!t.has_episodes);
    }

    #[test]
    fn series_overview() {
        let t = title(SERIES).unwrap();
        assert_eq!(t.original_title.as_deref(), Some("Bron/Broen"));
        assert_eq!(t.countries, vec!["Švédsko", "Dánsko"]);
        assert_eq!(t.year, Some(2011));
        assert_eq!(t.runtime_minutes, Some(59), "episode length, not the total");
        assert!(t.has_episodes);
    }

    #[test]
    fn show_without_episode_list() {
        let html = r#"<html><body><header class="film-header"><div class="film-header-name">
            <h1>  Zrádci podcast </h1> <span class="type">(pořad)</span></div></header></body></html>"#;
        let t = title(html).unwrap();
        assert_eq!(t.title, "Zrádci podcast");
        assert_eq!(t.subtype.as_deref(), Some("pořad"));
        assert!(!t.has_episodes);
    }

    #[test]
    fn episode_list() {
        let e = episodes(EPISODES);
        assert_eq!(e.episodes.len(), 3);
        assert_eq!(
            e.episodes[2],
            Episode {
                season: 2,
                number: 1,
                title: "Epizoda 1".into()
            }
        );
        assert_eq!(
            e.seasons,
            vec![(1, "Série 1".to_owned()), (2, "Série 2".to_owned())]
        );
        assert_eq!(
            e.next_page.as_deref(),
            Some("/film/305322-most/epizody/?page=2")
        );
        assert_eq!(episode_code("(E05)"), Some((1, 5)));
        assert_eq!(episode_code("(S12E101)"), Some((12, 101)));
        assert_eq!(episode_code("2011"), None);
    }

    #[test]
    fn creator_page() {
        let c = creator(CREATOR).unwrap();
        assert_eq!(c.name, "Jan Hřebejk");
        assert_eq!(c.birthday.as_deref(), Some("1967-06-27"));
        assert_eq!(c.place_of_birth.as_deref(), Some("Praha, Československo"));
        assert_eq!(
            c.biography.as_deref(),
            Some("Narodil se v Praze.\n\nZlom v jeho kariéře znamenal rok 1993.")
        );
        assert_eq!(
            c.photo_url.as_deref(),
            Some(
                "https://image.pmgstatic.com/cache/resized/w420/files/images/creator/photos/164/281/164281466_32989c.png"
            )
        );
    }

    #[test]
    fn helpers() {
        assert_eq!(iso_minutes("PT1H56M"), Some(116));
        assert_eq!(origin_minutes("Česko 1999 2 h 5 min"), Some(125));
        assert_eq!(
            episode_minutes("Česko 2019 5 h 58 min (Minutáž: 37–48 min)"),
            Some(43)
        );
        assert_eq!(episode_minutes("Česko 2019 (Minutáž: 45 min)"), Some(45));
        assert_eq!(episode_minutes("Česko 2019 5 h 58 min"), None);
        assert_eq!(year_in("(2011–2018)"), Some(2011));
        assert_eq!(year_in("12345"), None);
        assert!(is_challenge(
            r#"<script id="anubis_challenge" type="application/json">"#
        ));
    }
}
