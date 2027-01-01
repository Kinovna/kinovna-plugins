# Kinovna plugins

Official plugin catalog for [Kinovna](https://github.com/Kinovna/kinovna). Packages are attached
to [releases](https://github.com/Kinovna/kinovna-plugins/releases), the catalog is [`index.json`](index.json).

## Use it in Kinovna

The catalog is preset on new servers. To add it, go to **Settings → Plugins → Plugin catalogs**:

```json
{ "Kinovna": "https://raw.githubusercontent.com/Kinovna/kinovna-plugins/main/index.json" }
```

Then install plugins in **Administration → Plugins → Catalog**. The scheduled task
**Update plugins** installs new versions automatically (can be switched off in Settings or per
plugin). A version that asks for new permissions is never installed automatically.

## Plugins

| Plugin | ID | Version | Platforms | Description |
|---|---|---|---|---|
| [Assistant](https://github.com/Kinovna/kinovna-plugins) | `assistant` | 0.4.0 | linux/x86_64, windows/x86_64 | AI assistant that knows Kinovna inside out: ask how anything works, where a setting is or why something does not play. For administrators it reads the server logs, overview, tasks, jobs, plugins and settings – always with the asking user's own permissions – finds the cause and fixes it: anything you could do in the apps (titles and their matches, metadata, files, libraries, users, settings, tasks, plugins), through the server API and always only after you confirm; one action deletes at most 10 things, episodes and versions included. Works with Claude (Anthropic API), DeepSeek, Google Gemini or any OpenAI-compatible server (OpenAI, Ollama, LM Studio). Secrets are removed from everything sent to the AI. |
| Bugs & requests | `bugs` | 1.4.1 | linux/x86_64, windows/x86_64 | Tracker for Kinovna itself: bugs, new features and change requests with priority, version and the platforms they affect (server, web, desktop, Android, Android TV, iOS, tvOS, Tizen, webOS), votes and a conversation with mentions and images. Developers take items and track their status separately on each platform, including the version with the fix. |
| [ČSFD](https://www.csfd.cz) | `csfd` | 1.2.0 | linux/x86_64, windows/x86_64 | ČSFD for movies and series: every title links to its page on csfd.cz (IDs from Wikidata), and ČSFD is a metadata source for titles that TMDB and IMDb do not know: search, found files and adding a title, with Czech plots, posters, ratings, cast and episodes. |
| Disk merge | `diskmerge` | 1.8.0 | linux/x86_64, windows/x86_64 | Finds series and movies whose files are spread over several storage roots (e.g. some episodes on MEDIA0, others on MEDIA3) and merges each into one folder on one root with a click – one by one or in a batch. Nothing is overwritten: files whose name already exists in the target stay in place and are listed. Library paths follow the moved files automatically. Metadata of all copies can be compared side by side in a table. Admin notes (e.g. what to mux later) can be attached to titles from the comparison or kept on their own Notes page. |
| File manager | `filemanager` | 1.16.1 | linux/x86_64, windows/x86_64 | Browse storage roots, preview files (text editor, images, media tracks and languages), create folders, rename, move, copy and delete files (also many at once), upload files and folders, download files, extract ZIP, RAR and 7z archives (7-Zip), rename video files by metadata with name templates (release style, Plex/Jellyfin, Sonarr or custom) (library title, or the file name outside the library). Changes only in roots marked as writable; moving a library file updates the title version, deleting it removes the version from the title. |
| [Histra.net](https://histra.net) | `histra` | 1.8.8 | linux/x86_64, windows/x86_64 | Track what you watch on histra.net: playback progress, watched titles, watchlist and lists in both directions. Also adds Histra IDs to your library. |
| [IMDb](https://www.imdb.com) | `imdb` | 1.1.0 | linux/x86_64, windows/x86_64 | IMDb as a metadata source for movies and series: search and match titles that TMDB does not know, with Czech, Slovak and English titles, ratings, seasons and episodes from the official IMDb datasets (non-commercial use). With a free OMDb API key it also adds plots, posters and age ratings. |
| [Jellyfin](https://jellyfin.org) | `jellyfin` | 1.3.0 | linux/x86_64, windows/x86_64 | One-way 1:1 copy of a Jellyfin server: movies and series exactly as Jellyfin has them (seasons, episode numbers, names, overviews, images, audio and subtitle tracks). Each user decides in My plugins whether to pull their own Jellyfin favorites, watched titles and playback positions over to Kinovna. |
| Jellyfin API | `jellyfin-api` | 1.2.1 | linux/x86_64, windows/x86_64 | Lets Jellyfin apps (Infuse, Swiftfin, Findroid, Kodi with Jellyfin add-on…) connect to Kinovna: browse movies and series, play files directly and keep watch progress in sync. Users sign in with their Kinovna name and password. No transcoding. |
| [Media editor](https://mkvtoolnix.download) | `mediaedit` | 1.4.0 | linux/x86_64, windows/x86_64 | Edit tracks of MKV files: rename tracks, change languages and default/forced flags (instantly, without rewriting the file), add subtitles and audio, remove and reorder tracks, extract subtitles; other plugins can have subtitle and audio tracks in unwanted languages removed through the plugin bus. Uses MKVToolNix, which the plugin can download and install by itself. |
| Reports | `reports` | 1.1.0 | linux/x86_64, windows/x86_64 | Users report problems with movies, series and episodes in the library (picture, sound, subtitles, playback, stream, metadata) right from the title page, together with the file (version) and playback position they were streaming; others can confirm them and discuss them in comments. Operators take reports, then close them as resolved or dismissed. |
| Requests | `requests` | 1.1.0 | linux/x86_64, windows/x86_64 | Users request movies and series that are not in the library (searched on TMDB), join others' requests and discuss them in comments. Operators take requests, then close them as done or rejected. |
| [SubTranslate](https://svsub.net) | `svsub` | 1.0.6 | linux/x86_64, windows/x86_64 | AI translation of subtitles through SubTranslate (svsub.net) with your own AI key (Gemini, OpenAI, Anthropic, DeepSeek): translate the subtitles of a movie, an episode, a season or a whole series from the title page. Translations run in the background, are saved next to the video (Movie.cs.srt) and attached to the title; progress, retries and the queue are on the Subtitle translations page. |
| [Trakt](https://trakt.tv) | `trakt` | 1.2.1 | linux/x86_64, windows/x86_64 | Track what you watch on Trakt: scrobbling, watched titles, playback positions, watchlist, favorites and lists (direction per area), and Trakt IDs for your library. |
